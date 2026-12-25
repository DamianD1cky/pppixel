use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use mlua::{Function, Lua, MultiValue, Result as LuaResult, Table, Value};
use pppixel_core::{
    safe_resolve_in_project, AnimFrameEvent, EngineError, EngineResult, ErrorStage, InputFrame,
    MultiLayerTileMap, SimWorld, UiIntent,
};

use crate::bindings::{
    anim_event_to_lua, collect_scripts_dir, input_frame_to_lua, normalize_module_name, CmdContext,
    WorldView,
};
use crate::host::{
    CommandBuffer, ScriptErrorInfo, ScriptHost, ScriptReloadReport, ScriptStepMetrics,
    DEFAULT_WATCHDOG_LIMIT_MS,
};

const HOOK_NAMES: [&str; 6] = [
    "on_init",
    "on_fixed_step",
    "on_anim_event",
    "on_hit",
    "on_interact",
    "on_ui_intent",
];

fn monotonic_us() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    let start = EPOCH.get_or_init(Instant::now);
    start.elapsed().as_micros() as u64
}

struct ActiveVm {
    lua: Lua,
    deadline_us: Arc<AtomicU64>,
    hooks_table: Option<mlua::RegistryKey>,
}

/// Stateless sandboxed Luau script host with 8ms Watchdog, `scripts/` `require`, and Keep-Last-Good reload.
pub struct LuauScriptHost {
    active: Option<ActiveVm>,
    last_good: Option<(String, BTreeMap<String, String>)>,
    last_error: Option<ScriptErrorInfo>,
    watchdog_limit_ms: u64,
}

impl Default for LuauScriptHost {
    fn default() -> Self {
        Self::new(DEFAULT_WATCHDOG_LIMIT_MS)
    }
}

impl LuauScriptHost {
    pub fn new(watchdog_limit_ms: u64) -> Self {
        Self {
            active: None,
            last_good: None,
            last_error: None,
            watchdog_limit_ms: watchdog_limit_ms.max(1),
        }
    }

    pub fn is_loaded(&self) -> bool {
        self.active.is_some()
    }

    fn arm_watchdog(deadline_us: &AtomicU64, limit_ms: u64) -> u64 {
        let now = monotonic_us();
        let limit_us = limit_ms.saturating_mul(1000).max(1000);
        deadline_us.store(now.saturating_add(limit_us), Ordering::Relaxed);
        now
    }

    fn disarm_watchdog(deadline_us: &AtomicU64) {
        deadline_us.store(0, Ordering::Relaxed);
    }

    fn build_vm(
        entry_module: &str,
        modules: &BTreeMap<String, String>,
        watchdog_limit_ms: u64,
    ) -> Result<(ActiveVm, Vec<String>), ScriptErrorInfo> {
        let entry_key = normalize_module_name(entry_module).map_err(|msg| ScriptErrorInfo {
            code: "E_SCRIPT_PATH".to_string(),
            stage: "script".to_string(),
            message: msg,
            module: Some(entry_module.to_string()),
        })?;
        let entry_src = modules
            .get(&entry_key)
            .or_else(|| modules.get(entry_module))
            .cloned()
            .ok_or_else(|| ScriptErrorInfo {
                code: "E_SCRIPT_NOT_FOUND".to_string(),
                stage: "script".to_string(),
                message: format!("entry module '{entry_module}' (normalized '{entry_key}') not found"),
                module: Some(entry_module.to_string()),
            })?;

        let lua = Lua::new();
        let deadline_us = Arc::new(AtomicU64::new(0));
        let dl_clone = Arc::clone(&deadline_us);
        lua.set_interrupt(move |_| {
            let dl = dl_clone.load(Ordering::Relaxed);
            if dl != 0 && monotonic_us() > dl {
                return Err(mlua::Error::RuntimeError(
                    "script watchdog timeout exceeded".to_string(),
                ));
            }
            Ok(mlua::VmState::Continue)
        });

        // Install deterministic sandboxed `require` restricted strictly to `scripts/` module keys.
        let norm_modules: Rc<BTreeMap<String, String>> = Rc::new(
            modules
                .iter()
                .filter_map(|(k, v)| normalize_module_name(k).ok().map(|nk| (nk, v.clone())))
                .collect(),
        );
        let cache: Rc<RefCell<BTreeMap<String, mlua::RegistryKey>>> =
            Rc::new(RefCell::new(BTreeMap::new()));
        let loading: Rc<RefCell<BTreeSet<String>>> = Rc::new(RefCell::new(BTreeSet::new()));
        let loaded_order: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(vec![entry_key.clone()]));

        let mods_req = Rc::clone(&norm_modules);
        let cache_req = Rc::clone(&cache);
        let loading_req = Rc::clone(&loading);
        let loaded_req = Rc::clone(&loaded_order);
        let require_fn = lua
            .create_function(move |lua, raw_name: String| {
                let norm = normalize_module_name(&raw_name).map_err(|msg| {
                    mlua::Error::RuntimeError(format!("sandbox require rejected '{raw_name}': {msg}"))
                })?;
                if let Some(key) = cache_req.borrow().get(&norm) {
                    return lua.registry_value::<Value>(key);
                }
                if !loading_req.borrow_mut().insert(norm.clone()) {
                    return Err(mlua::Error::RuntimeError(format!(
                        "circular require detected for '{norm}'"
                    )));
                }
                let Some(src) = mods_req.get(&norm) else {
                    loading_req.borrow_mut().remove(&norm);
                    return Err(mlua::Error::RuntimeError(format!(
                        "module '{norm}' not found in project scripts/"
                    )));
                };
                let chunk_res: LuaResult<Value> =
                    lua.load(src.as_str()).set_name(format!("@{norm}.luau")).eval();
                loading_req.borrow_mut().remove(&norm);
                let val = chunk_res?;
                let stored = if matches!(val, Value::Nil) {
                    Value::Boolean(true)
                } else {
                    val
                };
                let reg_key = lua.create_registry_value(&stored)?;
                cache_req.borrow_mut().insert(norm.clone(), reg_key);
                loaded_req.borrow_mut().push(norm);
                Ok(stored)
            })
            .map_err(|err| ScriptErrorInfo {
                code: "E_SCRIPT_SANDBOX".to_string(),
                stage: "script".to_string(),
                message: format!("failed to install sandbox require: {err}"),
                module: Some(entry_key.clone()),
            })?;

        lua.globals()
            .set("require", require_fn)
            .map_err(|err| ScriptErrorInfo {
                code: "E_SCRIPT_SANDBOX".to_string(),
                stage: "script".to_string(),
                message: format!("failed to register require global: {err}"),
                module: Some(entry_key.clone()),
            })?;

        // Strip non-deterministic clock/time/RNG globals before freezing the Luau sandbox so
        // scripts rely strictly on deterministic engine state (`world:sim_frame()`, blackboard).
        if let Ok(os_tbl) = lua.globals().get::<Table>("os") {
            for key in ["clock", "time", "date", "difftime", "execute", "exit", "getenv"] {
                let _ = os_tbl.set(key, Value::Nil);
            }
        }
        if let Ok(math_tbl) = lua.globals().get::<Table>("math") {
            let _ = math_tbl.set("random", Value::Nil);
            let _ = math_tbl.set("randomseed", Value::Nil);
        }

        // Enable Luau strict sandbox mode (freezes globals/stdlib, blocks io/os.execute/loadlib).
        lua.sandbox(true).map_err(|err| ScriptErrorInfo {
            code: "E_SCRIPT_SANDBOX".to_string(),
            stage: "script".to_string(),
            message: format!("failed to enable Luau sandbox: {err}"),
            module: Some(entry_key.clone()),
        })?;

        // Give compilation & initial module load a generous setup budget (min 64ms) while still bounded.
        let init_limit_ms = watchdog_limit_ms.max(64);
        Self::arm_watchdog(&deadline_us, init_limit_ms);
        let eval_res: LuaResult<Value> = lua
            .load(entry_src.as_str())
            .set_name(format!("@{entry_key}.luau"))
            .eval();
        Self::disarm_watchdog(&deadline_us);

        let ret_val = eval_res.map_err(|err| ScriptErrorInfo {
            code: "E_SCRIPT_COMPILE".to_string(),
            stage: "script".to_string(),
            message: err.to_string(),
            module: Some(entry_key.clone()),
        })?;

        let hooks_table = match ret_val {
            Value::Table(tbl) => {
                for name in HOOK_NAMES {
                    let v: Value = tbl.get(name).unwrap_or(Value::Nil);
                    if !matches!(v, Value::Nil | Value::Function(_)) {
                        return Err(ScriptErrorInfo {
                            code: "E_SCRIPT_SIGNATURE".to_string(),
                            stage: "script".to_string(),
                            message: format!("hook '{name}' in returned table must be a function"),
                            module: Some(entry_key.clone()),
                        });
                    }
                }
                let reg = lua.create_registry_value(tbl).map_err(|err| ScriptErrorInfo {
                    code: "E_SCRIPT_COMPILE".to_string(),
                    stage: "script".to_string(),
                    message: err.to_string(),
                    module: Some(entry_key.clone()),
                })?;
                Some(reg)
            }
            Value::Nil => {
                let globals = lua.globals();
                for name in HOOK_NAMES {
                    let v: Value = globals.get(name).unwrap_or(Value::Nil);
                    if !matches!(v, Value::Nil | Value::Function(_)) {
                        return Err(ScriptErrorInfo {
                            code: "E_SCRIPT_SIGNATURE".to_string(),
                            stage: "script".to_string(),
                            message: format!("global hook '{name}' must be a function"),
                            module: Some(entry_key.clone()),
                        });
                    }
                }
                None
            }
            other => {
                return Err(ScriptErrorInfo {
                    code: "E_SCRIPT_SIGNATURE".to_string(),
                    stage: "script".to_string(),
                    message: format!(
                        "entry script must return a hook table or nil, got {}",
                        other.type_name()
                    ),
                    module: Some(entry_key.clone()),
                });
            }
        };

        let loaded = loaded_order.borrow().clone();
        Ok((
            ActiveVm {
                lua,
                deadline_us,
                hooks_table,
            },
            loaded,
        ))
    }

    fn resolve_hook(active: &ActiveVm, hook_name: &str) -> LuaResult<Option<Function>> {
        if let Some(key) = &active.hooks_table {
            let tbl: Table = active.lua.registry_value(key)?;
            let v: Value = tbl.get(hook_name)?;
            if let Value::Function(f) = v {
                return Ok(Some(f));
            }
        }
        let v: Value = active.lua.globals().get(hook_name)?;
        if let Value::Function(f) = v {
            return Ok(Some(f));
        }
        Ok(None)
    }

    fn run_hook<F>(
        &mut self,
        hook_name: &str,
        sim: &SimWorld,
        tilemap: &MultiLayerTileMap,
        cmds: &mut CommandBuffer,
        build_args: F,
    ) -> EngineResult<ScriptStepMetrics>
    where
        F: FnOnce(&Lua, Value, Value) -> LuaResult<MultiValue>,
    {
        let limit_ms = self.watchdog_limit_ms;
        let limit_us = limit_ms.saturating_mul(1000);
        let (call_res, elapsed_us) = {
            let Some(active) = self.active.as_ref() else {
                return Ok(ScriptStepMetrics {
                    step_us: 0,
                    watchdog_limit_us: limit_us,
                    watchdog_headroom_us: limit_us,
                });
            };
            let func = match Self::resolve_hook(active, hook_name) {
                Ok(Some(f)) => f,
                Ok(None) => {
                    return Ok(ScriptStepMetrics {
                        step_us: 0,
                        watchdog_limit_us: limit_us,
                        watchdog_headroom_us: limit_us,
                    });
                }
                Err(err) => {
                    let msg = err.to_string();
                    self.record_runtime_err(hook_name, &msg);
                    return Err(EngineError::Validation {
                        stage: ErrorStage::Script,
                        message: format!("failed to resolve hook '{hook_name}': {msg}"),
                    });
                }
            };
            let start_us = Self::arm_watchdog(&active.deadline_us, limit_ms);
            let res = active.lua.scope(|scope| {
                let world_ud = scope.create_userdata(WorldView { sim, tilemap })?;
                let ctx_ud = scope.create_userdata(CmdContext { cmds, sim })?;
                let args =
                    build_args(&active.lua, Value::UserData(world_ud), Value::UserData(ctx_ud))?;
                func.call::<()>(args)
            });
            Self::disarm_watchdog(&active.deadline_us);
            (res, monotonic_us().saturating_sub(start_us))
        };

        if let Err(err) = call_res {
            let msg = err.to_string();
            tracing::error!(hook = hook_name, error = %msg, "Luau script hook failed");
            self.record_runtime_err(hook_name, &msg);
            return Err(EngineError::Validation {
                stage: ErrorStage::Script,
                message: format!("Luau hook '{hook_name}' error: {msg}"),
            });
        }

        Ok(ScriptStepMetrics {
            step_us: elapsed_us,
            watchdog_limit_us: limit_us,
            watchdog_headroom_us: limit_us.saturating_sub(elapsed_us),
        })
    }

    fn record_runtime_err(&mut self, hook_name: &str, msg: &str) {
        let code = if msg.contains("watchdog") {
            "E_SCRIPT_WATCHDOG"
        } else {
            "E_SCRIPT_RUNTIME"
        };
        self.last_error = Some(ScriptErrorInfo {
            code: code.to_string(),
            stage: "script".to_string(),
            message: msg.to_string(),
            module: Some(hook_name.to_string()),
        });
    }
}

impl ScriptHost for LuauScriptHost {
    fn reload_from_project(
        &mut self,
        project_root: &Path,
        entry_rel_path: &str,
    ) -> ScriptReloadReport {
        let started = Instant::now();
        let scripts_root = project_root.join("scripts");
        let mut modules = BTreeMap::new();

        // Validate entry path resolves cleanly inside project_root/scripts/.
        let rel_path = Path::new(entry_rel_path);
        let resolved_entry = match safe_resolve_in_project(project_root, rel_path) {
            Ok(p) => p,
            Err(err) => {
                let info = ScriptErrorInfo {
                    code: err.error_code().to_string(),
                    stage: "script".to_string(),
                    message: err.to_string(),
                    module: Some(entry_rel_path.to_string()),
                };
                self.last_error = Some(info.clone());
                return ScriptReloadReport {
                    ok: false,
                    kept_last_good: self.active.is_some(),
                    entry: entry_rel_path.to_string(),
                    loaded_modules: Vec::new(),
                    reload_ms: started.elapsed().as_secs_f32() * 1000.0,
                    error: Some(info),
                };
            }
        };

        let canonical_scripts = scripts_root
            .canonicalize()
            .unwrap_or_else(|_| scripts_root.clone());
        if !resolved_entry.starts_with(&canonical_scripts) {
            let info = ScriptErrorInfo {
                code: "E_PATH_TRAVERSAL".to_string(),
                stage: "script".to_string(),
                message: format!(
                    "script entry '{entry_rel_path}' must reside inside project scripts/ directory"
                ),
                module: Some(entry_rel_path.to_string()),
            };
            self.last_error = Some(info.clone());
            return ScriptReloadReport {
                ok: false,
                kept_last_good: self.active.is_some(),
                entry: entry_rel_path.to_string(),
                loaded_modules: Vec::new(),
                reload_ms: started.elapsed().as_secs_f32() * 1000.0,
                error: Some(info),
            };
        }

        if let Err(err) = collect_scripts_dir(&canonical_scripts, &canonical_scripts, &mut modules) {
            let info = ScriptErrorInfo {
                code: err.error_code().to_string(),
                stage: "script".to_string(),
                message: err.to_string(),
                module: Some(entry_rel_path.to_string()),
            };
            self.last_error = Some(info.clone());
            return ScriptReloadReport {
                ok: false,
                kept_last_good: self.active.is_some(),
                entry: entry_rel_path.to_string(),
                loaded_modules: Vec::new(),
                reload_ms: started.elapsed().as_secs_f32() * 1000.0,
                error: Some(info),
            };
        }

        let entry_norm = resolved_entry
            .strip_prefix(&canonical_scripts)
            .ok()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|| entry_rel_path.to_string());
        let mut report = self.reload_from_sources(&entry_norm, &modules);
        report.reload_ms = started.elapsed().as_secs_f32() * 1000.0;
        report
    }

    fn reload_from_sources(
        &mut self,
        entry_module: &str,
        modules: &BTreeMap<String, String>,
    ) -> ScriptReloadReport {
        let started = Instant::now();
        match Self::build_vm(entry_module, modules, self.watchdog_limit_ms) {
            Ok((vm, loaded)) => {
                self.active = Some(vm);
                self.last_good = Some((entry_module.to_string(), modules.clone()));
                self.last_error = None;
                let reload_ms = started.elapsed().as_secs_f32() * 1000.0;
                tracing::info!(
                    entry = entry_module,
                    modules = loaded.len(),
                    reload_ms,
                    "Luau script VM reloaded"
                );
                ScriptReloadReport {
                    ok: true,
                    kept_last_good: false,
                    entry: entry_module.to_string(),
                    loaded_modules: loaded,
                    reload_ms,
                    error: None,
                }
            }
            Err(err) => {
                let kept = self.active.is_some();
                self.last_error = Some(err.clone());
                let reload_ms = started.elapsed().as_secs_f32() * 1000.0;
                tracing::warn!(
                    entry = entry_module,
                    kept_last_good = kept,
                    code = %err.code,
                    error = %err.message,
                    "Luau reload failed; keeping last good VM"
                );
                ScriptReloadReport {
                    ok: false,
                    kept_last_good: kept,
                    entry: entry_module.to_string(),
                    loaded_modules: Vec::new(),
                    reload_ms,
                    error: Some(err),
                }
            }
        }
    }

    fn reset_vm(&mut self) -> EngineResult<()> {
        let Some((entry, modules)) = self.last_good.clone() else {
            return Ok(());
        };
        let (vm, _) = Self::build_vm(&entry, &modules, self.watchdog_limit_ms).map_err(|err| {
            EngineError::Validation {
                stage: ErrorStage::Script,
                message: format!("reset_vm rebuild failed: {}", err.message),
            }
        })?;
        self.active = Some(vm);
        Ok(())
    }

    fn call_on_init(
        &mut self,
        sim: &SimWorld,
        tilemap: &MultiLayerTileMap,
        cmds: &mut CommandBuffer,
    ) -> EngineResult<ScriptStepMetrics> {
        self.run_hook("on_init", sim, tilemap, cmds, |_lua, world, ctx| {
            Ok(MultiValue::from_vec(vec![world, ctx]))
        })
    }

    fn call_on_fixed_step(
        &mut self,
        sim: &SimWorld,
        tilemap: &MultiLayerTileMap,
        input: &InputFrame,
        dt_sec: f32,
        cmds: &mut CommandBuffer,
    ) -> EngineResult<ScriptStepMetrics> {
        self.run_hook("on_fixed_step", sim, tilemap, cmds, |lua, world, ctx| {
            let inp_tbl = input_frame_to_lua(lua, input)?;
            Ok(MultiValue::from_vec(vec![
                world,
                ctx,
                Value::Table(inp_tbl),
                Value::Number(dt_sec as f64),
            ]))
        })
    }

    fn call_on_anim_event(
        &mut self,
        sim: &SimWorld,
        tilemap: &MultiLayerTileMap,
        stable_id: u32,
        event: &AnimFrameEvent,
        cmds: &mut CommandBuffer,
    ) -> EngineResult<ScriptStepMetrics> {
        self.run_hook("on_anim_event", sim, tilemap, cmds, |lua, world, ctx| {
            let ev_tbl = anim_event_to_lua(lua, event)?;
            Ok(MultiValue::from_vec(vec![
                world,
                ctx,
                Value::Number(stable_id as f64),
                Value::Table(ev_tbl),
            ]))
        })
    }

    fn call_on_hit(
        &mut self,
        sim: &SimWorld,
        tilemap: &MultiLayerTileMap,
        attacker_id: u32,
        target_id: u32,
        damage_tag: &str,
        cmds: &mut CommandBuffer,
    ) -> EngineResult<ScriptStepMetrics> {
        self.run_hook("on_hit", sim, tilemap, cmds, |lua, world, ctx| {
            let tag = lua.create_string(damage_tag)?;
            Ok(MultiValue::from_vec(vec![
                world,
                ctx,
                Value::Number(attacker_id as f64),
                Value::Number(target_id as f64),
                Value::String(tag),
            ]))
        })
    }

    fn call_on_interact(
        &mut self,
        sim: &SimWorld,
        tilemap: &MultiLayerTileMap,
        actor_id: u32,
        target_id: u32,
        cmds: &mut CommandBuffer,
    ) -> EngineResult<ScriptStepMetrics> {
        self.run_hook("on_interact", sim, tilemap, cmds, |_lua, world, ctx| {
            Ok(MultiValue::from_vec(vec![
                world,
                ctx,
                Value::Number(actor_id as f64),
                Value::Number(target_id as f64),
            ]))
        })
    }

    fn call_on_ui_intent(
        &mut self,
        sim: &SimWorld,
        tilemap: &MultiLayerTileMap,
        intent: &UiIntent,
        cmds: &mut CommandBuffer,
    ) -> EngineResult<ScriptStepMetrics> {
        self.run_hook("on_ui_intent", sim, tilemap, cmds, |lua, world, ctx| {
            let tbl = lua.create_table()?;
            tbl.set("kind", intent.kind.as_str())?;
            tbl.set("payload", intent.payload.as_str())?;
            Ok(MultiValue::from_vec(vec![world, ctx, Value::Table(tbl)]))
        })
    }

    fn last_error(&self) -> Option<&ScriptErrorInfo> {
        self.last_error.as_ref()
    }

    fn watchdog_limit_ms(&self) -> u64 {
        self.watchdog_limit_ms
    }
}

