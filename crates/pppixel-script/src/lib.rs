use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use mlua::{Function, Lua, LuaSerdeExt, RegistryKey, Table, Value, VmState};
use pppixel_core::{sha256_hex, ScriptCommand, UiRenderCommand, World, FIXED_PHYSICS_DT};
use serde::{Deserialize, Serialize};

/// Built-in deterministic playable `--!strict` Luau script used when a scene has no external `.luau` file.
pub const DEFAULT_PLAYABLE_SCRIPT: &str = r#"--!strict
local M = {}
local steps: number = 0

function M.on_init(ctx)
    steps = 0
    ctx.log("PPPixel Luau runtime initialized")
end

function M.on_fixed_update(ctx, dt: number)
    steps = steps + 1
    local focus_id = ctx.world.focus_id
    local mx: number = ctx.input.move_x
    local mz: number = ctx.input.move_z
    local speed: number = 5.4
    if focus_id ~= nil then
        local len: number = math.sqrt(mx * mx + mz * mz)
        if len > 0.0001 then
            local nx: number = mx / len
            local nz: number = mz / len
            ctx.cmd.move_collide(focus_id, nx * speed * dt, nz * speed * dt)
            local yaw_deg: number = math.deg(math.atan2(nx, nz))
            ctx.cmd.set_entity_yaw(focus_id, yaw_deg)
        end
        local ent = ctx.world.entity(focus_id)
        if ent ~= nil then
            ctx.cmd.set_camera_target(ent.x, ent.z)
        end
    end

    -- Pixel HUD rendered by Pass 4 (locked to Style DNA palette ramps)
    ctx.ui.panel(6, 6, 136, 26, 2, 3, true)
    ctx.ui.text(12, 11, "PPPIXEL LUAU", 4, 1)
    local pulse: number = 0.5 + 0.5 * math.sin(ctx.sim_time * 2.0)
    ctx.ui.bar(12, 22, 124, 5, pulse, 5, 2)
end

function M.on_destroy(ctx)
    ctx.log("PPPixel Luau runtime destroyed")
end

return M
"#;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScriptConfig {
    pub seed: u64,
    /// Maximum Luau VM interrupt ticks permitted per hook invocation before Watchdog trips.
    pub max_interrupts_per_call: u64,
    /// Maximum log entries buffered per step.
    pub max_logs_per_call: usize,
}

impl Default for ScriptConfig {
    fn default() -> Self {
        Self {
            seed: 0x5050_5049_5845_4C33,
            max_interrupts_per_call: 50_000,
            max_logs_per_call: 64,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScriptInput {
    pub keys_down: BTreeSet<String>,
    pub keys_just_pressed: BTreeSet<String>,
    pub move_x: f32,
    pub move_z: f32,
    pub mouse_x: f32,
    pub mouse_y: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScriptStepOutput {
    pub frame: u64,
    pub sim_time: f64,
    pub commands: Vec<ScriptCommand>,
    pub ui_commands: Vec<UiRenderCommand>,
    pub logs: Vec<String>,
}

/// SplitMix64 deterministic PRNG injected into Luau (`ctx.rng` and overridden `math.random`).
#[derive(Debug, Clone)]
pub struct DeterministicRng {
    state: u64,
}

impl DeterministicRng {
    pub fn new(seed: u64) -> Self {
        Self {
            state: seed ^ 0x9E37_79B9_7F4A_7C15,
        }
    }

    pub fn reseed(&mut self, seed: u64) {
        self.state = seed ^ 0x9E37_79B9_7F4A_7C15;
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn next_f64(&mut self) -> f64 {
        const SCALE: f64 = 1.0 / ((1u64 << 53) as f64);
        ((self.next_u64() >> 11) as f64) * SCALE
    }

    pub fn range_f64(&mut self, lo: f64, hi: f64) -> f64 {
        if hi <= lo {
            return lo;
        }
        lo + (hi - lo) * self.next_f64()
    }

    pub fn int_range(&mut self, lo: i64, hi: i64) -> i64 {
        if hi <= lo {
            return lo;
        }
        let span = (hi as i128 - lo as i128 + 1) as u128;
        let v = (self.next_u64() as u128) % span;
        (lo as i128 + v as i128) as i64
    }
}

#[derive(Debug, Clone)]
struct SharedClockAndRng {
    rng: DeterministicRng,
    sim_time: f64,
    frame: u64,
}

#[derive(Default)]
struct CallBuffers {
    commands: Vec<ScriptCommand>,
    ui_commands: Vec<UiRenderCommand>,
    logs: Vec<String>,
    max_logs: usize,
}

#[derive(Debug, Clone)]
pub enum ScriptError {
    WatchdogExceeded { limit: u64 },
    CompileOrRuntime(String),
}

impl std::fmt::Display for ScriptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WatchdogExceeded { limit } => {
                write!(f, "Script watchdog triggered: exceeded {limit} VM interrupt budget")
            }
            Self::CompileOrRuntime(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for ScriptError {}

fn map_mlua_err(err: mlua::Error, limit: u64) -> ScriptError {
    let text = err.to_string();
    if text.contains("PPPIXEL_WATCHDOG_EXCEEDED") {
        ScriptError::WatchdogExceeded { limit }
    } else {
        ScriptError::CompileOrRuntime(text)
    }
}

pub struct LuauRuntime {
    lua: Lua,
    config: ScriptConfig,
    shared: Arc<Mutex<SharedClockAndRng>>,
    interrupt_counter: Arc<AtomicU64>,
    on_init_key: Option<RegistryKey>,
    on_fixed_update_key: Option<RegistryKey>,
    on_destroy_key: Option<RegistryKey>,
    initialized: bool,
}

impl LuauRuntime {
    pub fn new(config: ScriptConfig) -> Result<Self, ScriptError> {
        let lua = Lua::new();
        let shared = Arc::new(Mutex::new(SharedClockAndRng {
            rng: DeterministicRng::new(config.seed),
            sim_time: 0.0,
            frame: 0,
        }));
        let interrupt_counter = Arc::new(AtomicU64::new(0));

        install_sandbox_and_determinism(&lua, Arc::clone(&shared))
            .map_err(|e| ScriptError::CompileOrRuntime(e.to_string()))?;

        let counter_ref = Arc::clone(&interrupt_counter);
        let limit = config.max_interrupts_per_call.max(1);
        lua.set_interrupt(move |_lua| {
            let ticks = counter_ref.fetch_add(1, Ordering::Relaxed) + 1;
            if ticks > limit {
                Err(mlua::Error::RuntimeError(
                    "PPPIXEL_WATCHDOG_EXCEEDED".to_string(),
                ))
            } else {
                Ok(VmState::Continue)
            }
        });

        lua.sandbox(true)
            .map_err(|e| ScriptError::CompileOrRuntime(e.to_string()))?;

        Ok(Self {
            lua,
            config,
            shared,
            interrupt_counter,
            on_init_key: None,
            on_fixed_update_key: None,
            on_destroy_key: None,
            initialized: false,
        })
    }

    pub fn from_source(source: &str, config: ScriptConfig) -> Result<Self, ScriptError> {
        let mut runtime = Self::new(config)?;
        runtime.load_source(source, "main.luau")?;
        Ok(runtime)
    }

    pub fn seed(&self) -> u64 {
        self.config.seed
    }

    pub fn frame(&self) -> u64 {
        self.shared.lock().map(|g| g.frame).unwrap_or(0)
    }

    pub fn sim_time(&self) -> f64 {
        self.shared.lock().map(|g| g.sim_time).unwrap_or(0.0)
    }

    pub fn reset_determinism(&mut self, seed: u64) {
        self.config.seed = seed;
        if let Ok(mut guard) = self.shared.lock() {
            guard.rng.reseed(seed);
            guard.sim_time = 0.0;
            guard.frame = 0;
        }
        self.initialized = false;
    }

    fn clear_hooks(&mut self) {
        if let Some(key) = self.on_init_key.take() {
            let _ = self.lua.remove_registry_value(key);
        }
        if let Some(key) = self.on_fixed_update_key.take() {
            let _ = self.lua.remove_registry_value(key);
        }
        if let Some(key) = self.on_destroy_key.take() {
            let _ = self.lua.remove_registry_value(key);
        }
        self.initialized = false;
    }

    /// Compiles and loads a Luau source string in `<1ms` for cold start or hot reload.
    pub fn load_source(&mut self, source: &str, chunk_name: &str) -> Result<(), ScriptError> {
        self.clear_hooks();
        self.interrupt_counter.store(0, Ordering::Relaxed);

        let limit = self.config.max_interrupts_per_call.max(1);
        let env = self
            .lua
            .create_table()
            .map_err(|e| map_mlua_err(e, limit))?;
        let mt = self
            .lua
            .create_table()
            .map_err(|e| map_mlua_err(e, limit))?;
        mt.set("__index", self.lua.globals())
            .map_err(|e| map_mlua_err(e, limit))?;
        let _ = env.set_metatable(Some(mt));

        let returned: Value = self
            .lua
            .load(source)
            .set_name(chunk_name)
            .set_environment(env.clone())
            .eval()
            .map_err(|e| map_mlua_err(e, limit))?;

        let mut init_fn: Option<Function> = None;
        let mut update_fn: Option<Function> = None;
        let mut destroy_fn: Option<Function> = None;

        if let Value::Table(module_tbl) = returned {
            init_fn = module_tbl.get::<Option<Function>>("on_init").ok().flatten();
            update_fn = module_tbl
                .get::<Option<Function>>("on_fixed_update")
                .ok()
                .flatten();
            destroy_fn = module_tbl
                .get::<Option<Function>>("on_destroy")
                .ok()
                .flatten();
        }
        if init_fn.is_none() {
            init_fn = env.get::<Option<Function>>("on_init").ok().flatten();
        }
        if update_fn.is_none() {
            update_fn = env
                .get::<Option<Function>>("on_fixed_update")
                .ok()
                .flatten();
        }
        if destroy_fn.is_none() {
            destroy_fn = env.get::<Option<Function>>("on_destroy").ok().flatten();
        }

        if let Some(f) = init_fn {
            self.on_init_key = Some(
                self.lua
                    .create_registry_value(f)
                    .map_err(|e| map_mlua_err(e, limit))?,
            );
        }
        if let Some(f) = update_fn {
            self.on_fixed_update_key = Some(
                self.lua
                    .create_registry_value(f)
                    .map_err(|e| map_mlua_err(e, limit))?,
            );
        }
        if let Some(f) = destroy_fn {
            self.on_destroy_key = Some(
                self.lua
                    .create_registry_value(f)
                    .map_err(|e| map_mlua_err(e, limit))?,
            );
        }
        Ok(())
    }

    pub fn call_init(&mut self, world: &World) -> Result<ScriptStepOutput, ScriptError> {
        let input = ScriptInput::default();
        self.initialized = true;
        let Some(ref key) = self.on_init_key else {
            return Ok(ScriptStepOutput {
                frame: self.frame(),
                sim_time: self.sim_time(),
                ..Default::default()
            });
        };
        let limit = self.config.max_interrupts_per_call.max(1);
        self.interrupt_counter.store(0, Ordering::Relaxed);
        let buffers = Arc::new(Mutex::new(CallBuffers {
            max_logs: self.config.max_logs_per_call,
            ..Default::default()
        }));
        let ctx = build_ctx_table(
            &self.lua,
            world,
            &input,
            FIXED_PHYSICS_DT,
            Arc::clone(&self.shared),
            Arc::clone(&buffers),
        )
        .map_err(|e| map_mlua_err(e, limit))?;

        let func: Function = self
            .lua
            .registry_value(key)
            .map_err(|e| map_mlua_err(e, limit))?;
        func.call::<()>(ctx).map_err(|e| map_mlua_err(e, limit))?;

        Ok(drain_buffers(&buffers, self.frame(), self.sim_time()))
    }

    /// Executes one deterministic `60Hz` (`FIXED_PHYSICS_DT`) Luau step and returns emitted commands + UI.
    pub fn call_fixed_update(
        &mut self,
        world: &World,
        input: &ScriptInput,
    ) -> Result<ScriptStepOutput, ScriptError> {
        let mut merged = ScriptStepOutput::default();
        if !self.initialized {
            let init_out = self.call_init(world)?;
            merged.commands.extend(init_out.commands);
            merged.ui_commands.extend(init_out.ui_commands);
            merged.logs.extend(init_out.logs);
        }

        let (frame, sim_time) = {
            let mut guard = self.shared.lock().unwrap();
            guard.frame += 1;
            guard.sim_time = (guard.frame as f64) * (FIXED_PHYSICS_DT as f64);
            (guard.frame, guard.sim_time)
        };
        merged.frame = frame;
        merged.sim_time = sim_time;

        let Some(ref key) = self.on_fixed_update_key else {
            return Ok(merged);
        };
        let limit = self.config.max_interrupts_per_call.max(1);
        self.interrupt_counter.store(0, Ordering::Relaxed);
        let buffers = Arc::new(Mutex::new(CallBuffers {
            max_logs: self.config.max_logs_per_call,
            ..Default::default()
        }));
        let ctx = build_ctx_table(
            &self.lua,
            world,
            input,
            FIXED_PHYSICS_DT,
            Arc::clone(&self.shared),
            Arc::clone(&buffers),
        )
        .map_err(|e| map_mlua_err(e, limit))?;

        let func: Function = self
            .lua
            .registry_value(key)
            .map_err(|e| map_mlua_err(e, limit))?;
        func.call::<()>((ctx, FIXED_PHYSICS_DT))
            .map_err(|e| map_mlua_err(e, limit))?;

        let step_out = drain_buffers(&buffers, frame, sim_time);
        merged.commands.extend(step_out.commands);
        if !step_out.ui_commands.is_empty() {
            merged.ui_commands = step_out.ui_commands;
        }
        merged.logs.extend(step_out.logs);
        Ok(merged)
    }

    pub fn call_destroy(&mut self, world: &World) -> Result<ScriptStepOutput, ScriptError> {
        let Some(ref key) = self.on_destroy_key else {
            return Ok(ScriptStepOutput {
                frame: self.frame(),
                sim_time: self.sim_time(),
                ..Default::default()
            });
        };
        let limit = self.config.max_interrupts_per_call.max(1);
        self.interrupt_counter.store(0, Ordering::Relaxed);
        let input = ScriptInput::default();
        let buffers = Arc::new(Mutex::new(CallBuffers {
            max_logs: self.config.max_logs_per_call,
            ..Default::default()
        }));
        let ctx = build_ctx_table(
            &self.lua,
            world,
            &input,
            FIXED_PHYSICS_DT,
            Arc::clone(&self.shared),
            Arc::clone(&buffers),
        )
        .map_err(|e| map_mlua_err(e, limit))?;

        let func: Function = self
            .lua
            .registry_value(key)
            .map_err(|e| map_mlua_err(e, limit))?;
        func.call::<()>(ctx).map_err(|e| map_mlua_err(e, limit))?;
        Ok(drain_buffers(&buffers, self.frame(), self.sim_time()))
    }
}

/// Advances `world` by exactly one fixed `60Hz` step (`FIXED_PHYSICS_DT`) driven by `runtime`.
pub fn step_world_fixed(
    world: &mut World,
    runtime: &mut LuauRuntime,
    input: &ScriptInput,
) -> Result<ScriptStepOutput, ScriptError> {
    let out = runtime.call_fixed_update(world, input)?;
    if !out.commands.is_empty() {
        world.apply_commands(&out.commands);
    }
    world.ui_commands = out.ui_commands.clone();
    world.step(FIXED_PHYSICS_DT);
    Ok(out)
}

/// Runs `frames` deterministic `60Hz` simulation steps with `runtime` and returns the final output + state SHA-256.
pub fn simulate_frames_with_script(
    world: &mut World,
    runtime: &mut LuauRuntime,
    frames: u32,
    mut input_provider: impl FnMut(u32) -> ScriptInput,
) -> Result<String, ScriptError> {
    for frame_idx in 0..frames {
        let input = input_provider(frame_idx);
        step_world_fixed(world, runtime, &input)?;
    }
    Ok(compute_world_state_hash(world))
}

/// Computes a deterministic SHA-256 digest of simulation-relevant `World` state (sorted by entity/light ID).
pub fn compute_world_state_hash(world: &World) -> String {
    let mut buf = Vec::with_capacity(4096);
    buf.extend_from_slice(&world.time.to_bits().to_le_bytes());
    buf.extend_from_slice(&world.camera.target[0].to_bits().to_le_bytes());
    buf.extend_from_slice(&world.camera.target[1].to_bits().to_le_bytes());
    buf.extend_from_slice(&world.settings.night.to_bits().to_le_bytes());
    match world.settings.time_of_day {
        Some(tod) => {
            buf.push(1);
            buf.extend_from_slice(&tod.to_bits().to_le_bytes());
        }
        None => buf.push(0),
    }
    buf.extend_from_slice(&world.settings.global_wetness.to_bits().to_le_bytes());
    buf.push(u8::from(world.spatial_field.enabled));
    for v in world.spatial_field.origin_xz {
        buf.extend_from_slice(&v.to_bits().to_le_bytes());
    }
    for v in world.spatial_field.direction_xz {
        buf.extend_from_slice(&v.to_bits().to_le_bytes());
    }
    buf.extend_from_slice(&world.spatial_field.base_strength.to_bits().to_le_bytes());
    buf.extend_from_slice(&world.spatial_field.strength_scale.to_bits().to_le_bytes());
    buf.extend_from_slice(&world.spatial_field.wave_speed.to_bits().to_le_bytes());
    buf.extend_from_slice(&world.spatial_field.gust_amp.to_bits().to_le_bytes());
    buf.extend_from_slice(&world.spatial_field.gust_freq.to_bits().to_le_bytes());

    let mut ent_indices: Vec<usize> = (0..world.entities.len()).collect();
    ent_indices.sort_unstable_by_key(|&i| world.entities[i].id);
    buf.extend_from_slice(&(ent_indices.len() as u32).to_le_bytes());
    for idx in ent_indices {
        let e = &world.entities[idx];
        buf.extend_from_slice(&e.id.to_le_bytes());
        buf.push(u8::from(e.active));
        for v in e.pos {
            buf.extend_from_slice(&v.to_bits().to_le_bytes());
        }
        buf.extend_from_slice(&e.yaw_deg.to_bits().to_le_bytes());
        buf.extend_from_slice(&e.pitch_deg.to_bits().to_le_bytes());
        buf.extend_from_slice(&e.roll_deg.to_bits().to_le_bytes());
        buf.extend_from_slice(&e.scale.to_bits().to_le_bytes());
        for c in e.color {
            buf.extend_from_slice(&c.to_bits().to_le_bytes());
        }
        for v in e.vel {
            buf.extend_from_slice(&v.to_bits().to_le_bytes());
        }
        buf.extend_from_slice(&e.buoyancy_state.vy.to_bits().to_le_bytes());
        buf.extend_from_slice(&e.buoyancy_state.vpitch.to_bits().to_le_bytes());
        buf.extend_from_slice(&e.buoyancy_state.vroll.to_bits().to_le_bytes());
    }

    let mut light_indices: Vec<usize> = (0..world.lights.len()).collect();
    light_indices.sort_unstable_by_key(|&i| world.lights[i].id);
    buf.extend_from_slice(&(light_indices.len() as u32).to_le_bytes());
    for idx in light_indices {
        let l = &world.lights[idx];
        buf.extend_from_slice(&l.id.to_le_bytes());
        for v in l.pos {
            buf.extend_from_slice(&v.to_bits().to_le_bytes());
        }
        for v in l.dir {
            buf.extend_from_slice(&v.to_bits().to_le_bytes());
        }
        buf.extend_from_slice(&l.inner_cone_deg.to_bits().to_le_bytes());
        buf.extend_from_slice(&l.outer_cone_deg.to_bits().to_le_bytes());
        buf.extend_from_slice(&l.radius.to_bits().to_le_bytes());
        buf.extend_from_slice(&l.intensity.to_bits().to_le_bytes());
    }

    buf.extend_from_slice(&(world.ripples.len() as u32).to_le_bytes());
    for r in &world.ripples {
        for v in r.pos_xz {
            buf.extend_from_slice(&v.to_bits().to_le_bytes());
        }
        buf.extend_from_slice(&r.age.to_bits().to_le_bytes());
        buf.extend_from_slice(&r.amplitude.to_bits().to_le_bytes());
        buf.extend_from_slice(&r.radius.to_bits().to_le_bytes());
        buf.extend_from_slice(&r.speed.to_bits().to_le_bytes());
        buf.extend_from_slice(&r.decay.to_bits().to_le_bytes());
    }

    let mut col_pairs: Vec<(u32, u32, bool)> = world
        .collisions
        .iter()
        .map(|c| {
            let b = c.entity_b.unwrap_or(0);
            (c.entity_a.min(b), c.entity_a.max(b), c.hit_wall)
        })
        .collect();
    col_pairs.sort_unstable();
    buf.extend_from_slice(&(col_pairs.len() as u32).to_le_bytes());
    for (a, b, hit_wall) in col_pairs {
        buf.extend_from_slice(&a.to_le_bytes());
        buf.extend_from_slice(&b.to_le_bytes());
        buf.push(u8::from(hit_wall));
    }

    if let Ok(ui_json) = serde_json::to_vec(&world.ui_commands) {
        buf.extend_from_slice(&(ui_json.len() as u32).to_le_bytes());
        buf.extend_from_slice(&ui_json);
    }
    sha256_hex(&buf)
}

fn drain_buffers(
    buffers: &Arc<Mutex<CallBuffers>>,
    frame: u64,
    sim_time: f64,
) -> ScriptStepOutput {
    let mut guard = buffers.lock().unwrap();
    ScriptStepOutput {
        frame,
        sim_time,
        commands: std::mem::take(&mut guard.commands),
        ui_commands: std::mem::take(&mut guard.ui_commands),
        logs: std::mem::take(&mut guard.logs),
    }
}

fn install_sandbox_and_determinism(
    lua: &Lua,
    shared: Arc<Mutex<SharedClockAndRng>>,
) -> mlua::Result<()> {
    let globals = lua.globals();

    // Strip all filesystem / OS / debug / dynamic-code escape vectors.
    for forbidden in [
        "io",
        "os",
        "debug",
        "package",
        "require",
        "dofile",
        "loadfile",
        "loadstring",
        "collectgarbage",
    ] {
        globals.set(forbidden, Value::Nil)?;
    }

    // Override math.random & math.randomseed to use our seeded DeterministicRng.
    if let Ok(math_tbl) = globals.get::<Table>("math") {
        let shared_rand = Arc::clone(&shared);
        let rand_fn = lua.create_function(move |_lua, (a, b): (Option<i64>, Option<i64>)| {
            let mut guard = shared_rand.lock().unwrap();
            match (a, b) {
                (None, None) => Ok(Value::Number(guard.rng.next_f64())),
                (Some(upper), None) => {
                    if upper < 1 {
                        return Err(mlua::Error::RuntimeError(
                            "math.random interval is empty".to_string(),
                        ));
                    }
                    Ok(Value::Number(guard.rng.int_range(1, upper) as f64))
                }
                (Some(lo), Some(hi)) => {
                    if hi < lo {
                        return Err(mlua::Error::RuntimeError(
                            "math.random interval is empty".to_string(),
                        ));
                    }
                    Ok(Value::Number(guard.rng.int_range(lo, hi) as f64))
                }
                (None, Some(_)) => Ok(Value::Number(guard.rng.next_f64())),
            }
        })?;
        math_tbl.set("random", rand_fn)?;

        let shared_seed = Arc::clone(&shared);
        let seed_fn = lua.create_function(move |_lua, new_seed: i64| {
            let mut guard = shared_seed.lock().unwrap();
            guard.rng.reseed(new_seed as u64);
            Ok(())
        })?;
        math_tbl.set("randomseed", seed_fn)?;
    }

    // Expose deterministic top-level `sim_time()` helper and safe `rng` helper.
    let shared_clock = Arc::clone(&shared);
    globals.set(
        "sim_time",
        lua.create_function(move |_lua, ()| Ok(shared_clock.lock().unwrap().sim_time))?,
    )?;

    Ok(())
}

fn build_ctx_table(
    lua: &Lua,
    world: &World,
    input: &ScriptInput,
    dt: f32,
    shared: Arc<Mutex<SharedClockAndRng>>,
    buffers: Arc<Mutex<CallBuffers>>,
) -> mlua::Result<Table> {
    let ctx = lua.create_table()?;
    let (frame, sim_time) = {
        let guard = shared.lock().unwrap();
        (guard.frame, guard.sim_time)
    };
    ctx.set("frame", frame)?;
    ctx.set("sim_time", sim_time)?;
    ctx.set("dt", dt)?;

    // Deterministic rng table: supports both `ctx.rng:next()` and `ctx.rng.next()`.
    let rng_tbl = lua.create_table()?;
    {
        let s = Arc::clone(&shared);
        rng_tbl.set(
            "next",
            lua.create_function(move |_lua, _self: Option<Value>| {
                Ok(s.lock().unwrap().rng.next_f64())
            })?,
        )?;
    }
    {
        let s = Arc::clone(&shared);
        rng_tbl.set(
            "range",
            lua.create_function(move |_lua, args: mlua::MultiValue| {
                let nums = extract_numbers_skipping_self(args);
                let lo = nums.first().copied().unwrap_or(0.0);
                let hi = nums.get(1).copied().unwrap_or(1.0);
                Ok(s.lock().unwrap().rng.range_f64(lo, hi))
            })?,
        )?;
    }
    {
        let s = Arc::clone(&shared);
        rng_tbl.set(
            "int",
            lua.create_function(move |_lua, args: mlua::MultiValue| {
                let nums = extract_numbers_skipping_self(args);
                let lo = nums.first().copied().unwrap_or(0.0) as i64;
                let hi = nums.get(1).copied().unwrap_or(1.0) as i64;
                Ok(s.lock().unwrap().rng.int_range(lo, hi))
            })?,
        )?;
    }
    ctx.set("rng", rng_tbl)?;

    // Input table
    let input_tbl = lua.create_table()?;
    input_tbl.set("move_x", input.move_x)?;
    input_tbl.set("move_z", input.move_z)?;
    input_tbl.set("mouse_x", input.mouse_x)?;
    input_tbl.set("mouse_y", input.mouse_y)?;
    let keys_down = input.keys_down.clone();
    input_tbl.set(
        "key_down",
        lua.create_function(move |_lua, key: String| Ok(keys_down.contains(&key)))?,
    )?;
    let keys_just = input.keys_just_pressed.clone();
    input_tbl.set(
        "just_pressed",
        lua.create_function(move |_lua, key: String| Ok(keys_just.contains(&key)))?,
    )?;
    ctx.set("input", input_tbl)?;

    // Read-only deterministic world snapshot
    let world_tbl = build_world_snapshot_table(lua, world)?;
    ctx.set("world", world_tbl)?;

    // Command emitter table (`ctx.cmd`)
    let cmd_tbl = build_cmd_table(lua, Arc::clone(&buffers))?;
    ctx.set("cmd", cmd_tbl)?;

    // Pixel UI builder table (`ctx.ui`)
    let ui_tbl = build_ui_table(lua, Arc::clone(&buffers))?;
    ctx.set("ui", ui_tbl)?;

    // Bounded logger (`ctx.log`)
    {
        let bufs = Arc::clone(&buffers);
        ctx.set(
            "log",
            lua.create_function(move |_lua, msg: String| {
                let mut guard = bufs.lock().unwrap();
                if guard.logs.len() < guard.max_logs {
                    guard.logs.push(msg);
                }
                Ok(())
            })?,
        )?;
    }

    Ok(ctx)
}

fn extract_numbers_skipping_self(args: mlua::MultiValue) -> Vec<f64> {
    let mut out = Vec::with_capacity(args.len());
    for val in args {
        match val {
            Value::Number(n) => out.push(n),
            Value::Integer(i) => out.push(i as f64),
            Value::Table(_) => {} // skip colon-call `self`
            _ => {}
        }
    }
    out
}

fn build_world_snapshot_table(lua: &Lua, world: &World) -> mlua::Result<Table> {
    let wt = lua.create_table()?;
    wt.set("entity_count", world.entities.len())?;
    wt.set("night", world.settings.night)?;
    wt.set("time_of_day", world.settings.effective_time_of_day())?;
    wt.set("global_wetness", world.settings.global_wetness)?;
    if let Some(fid) = world.camera_focus_entity {
        wt.set("focus_id", fid)?;
    } else {
        wt.set("focus_id", Value::Nil)?;
    }

    let mut ent_indices: Vec<usize> = (0..world.entities.len()).collect();
    ent_indices.sort_unstable_by_key(|&i| world.entities[i].id);

    let entities_arr = lua.create_table()?;
    let entities_by_id = lua.create_table()?;
    for (seq, idx) in ent_indices.iter().copied().enumerate() {
        let e = &world.entities[idx];
        let et = lua.create_table()?;
        et.set("id", e.id)?;
        et.set("name", e.name.as_str())?;
        et.set("tag", e.tag.as_str())?;
        et.set("prefab", format!("{:?}", e.prefab))?;
        et.set("x", e.pos[0])?;
        et.set("y", e.pos[1])?;
        et.set("z", e.pos[2])?;
        et.set("yaw_deg", e.yaw_deg)?;
        et.set("pitch_deg", e.pitch_deg)?;
        et.set("roll_deg", e.roll_deg)?;
        et.set("scale", e.scale)?;
        et.set("active", e.active)?;
        et.set("vx", e.vel[0])?;
        et.set("vy", e.vel[1])?;
        et.set("vz", e.vel[2])?;
        entities_arr.set(seq + 1, et.clone())?;
        entities_by_id.set(e.id, et)?;
    }
    wt.set("entities", entities_arr.clone())?;

    wt.set(
        "entity",
        lua.create_function(move |_lua, id: u32| entities_by_id.get::<Value>(id))?,
    )?;

    let arr_for_tag = entities_arr;
    wt.set(
        "find_by_tag",
        lua.create_function(move |lua, needle: String| {
            let out = lua.create_table()?;
            let mut out_idx = 1usize;
            for pair in arr_for_tag.clone().sequence_values::<Table>() {
                let row = pair?;
                if row.get::<String>("tag").ok().as_deref() == Some(needle.as_str()) {
                    out.set(out_idx, row)?;
                    out_idx += 1;
                }
            }
            Ok(out)
        })?,
    )?;

    let lights_arr = lua.create_table()?;
    let mut light_indices: Vec<usize> = (0..world.lights.len()).collect();
    light_indices.sort_unstable_by_key(|&i| world.lights[i].id);
    for (seq, idx) in light_indices.into_iter().enumerate() {
        let l = &world.lights[idx];
        let lt = lua.create_table()?;
        lt.set("id", l.id)?;
        lt.set("x", l.pos[0])?;
        lt.set("y", l.pos[1])?;
        lt.set("z", l.pos[2])?;
        lt.set("radius", l.radius)?;
        lt.set("intensity", l.intensity)?;
        lights_arr.set(seq + 1, lt)?;
    }
    wt.set("lights", lights_arr)?;

    wt.set("collision_count", world.collisions.len())?;
    let col_arr = lua.create_table()?;
    for (seq, c) in world.collisions.iter().enumerate() {
        let ct = lua.create_table()?;
        ct.set("a", c.entity_a)?;
        if let Some(b) = c.entity_b {
            ct.set("b", b)?;
        } else {
            ct.set("b", Value::Nil)?;
        }
        ct.set("hit_wall", c.hit_wall)?;
        ct.set("normal_x", c.normal[0])?;
        ct.set("normal_z", c.normal[1])?;
        ct.set("impulse", c.impulse)?;
        ct.set("is_trigger", c.is_trigger)?;
        col_arr.set(seq + 1, ct)?;
    }
    wt.set("collisions", col_arr)?;

    let tilemap_clone = world.tilemap.clone();
    wt.set(
        "find_path",
        lua.create_function(move |lua, (x0, z0, x1, z1): (f32, f32, f32, f32)| {
            let pts = pppixel_core::nav::find_path_25d(&tilemap_clone, [x0, z0], [x1, z1], 1);
            let out = lua.create_table()?;
            for (idx, pt) in pts.into_iter().enumerate() {
                let row = lua.create_table()?;
                row.set("x", pt[0])?;
                row.set("y", pt[1])?;
                row.set("z", pt[2])?;
                out.set(idx + 1, row)?;
            }
            Ok(out)
        })?,
    )?;

    let spatial_cfg = world.spatial_field.clone();
    let active_kernels = pppixel_core::field::collect_active_field_kernels(world);
    let field_time = world.time;
    wt.set(
        "sample_field",
        lua.create_function(move |_lua, (x, y, z): (f32, f32, f32)| {
            let force = pppixel_core::field::sample_spatial_field(
                &spatial_cfg,
                &active_kernels,
                [x, y, z],
                field_time,
            );
            Ok((force[0], force[1], force[2]))
        })?,
    )?;

    Ok(wt)
}

fn build_cmd_table(lua: &Lua, buffers: Arc<Mutex<CallBuffers>>) -> mlua::Result<Table> {
    let cmd = lua.create_table()?;

    macro_rules! push_cmd {
        ($bufs:expr, $val:expr) => {
            $bufs.lock().unwrap().commands.push($val);
        };
    }

    {
        let b = Arc::clone(&buffers);
        cmd.set(
            "move_entity",
            lua.create_function(move |_lua, (id, dx, dy, dz): (u32, f32, f32, f32)| {
                push_cmd!(b, ScriptCommand::MoveEntity { id, dx, dy, dz });
                Ok(())
            })?,
        )?;
    }
    {
        let b = Arc::clone(&buffers);
        cmd.set(
            "set_entity_pos",
            lua.create_function(move |_lua, (id, x, y, z): (u32, f32, f32, f32)| {
                push_cmd!(b, ScriptCommand::SetEntityPos { id, x, y, z });
                Ok(())
            })?,
        )?;
    }
    {
        let b = Arc::clone(&buffers);
        cmd.set(
            "set_entity_yaw",
            lua.create_function(move |_lua, (id, yaw_deg): (u32, f32)| {
                push_cmd!(b, ScriptCommand::SetEntityYaw { id, yaw_deg });
                Ok(())
            })?,
        )?;
    }
    {
        let b = Arc::clone(&buffers);
        cmd.set(
            "set_entity_rotation",
            lua.create_function(
                move |_lua, (id, yaw_deg, pitch_deg, roll_deg): (u32, f32, f32, f32)| {
                    push_cmd!(
                        b,
                        ScriptCommand::SetEntityRotation {
                            id,
                            yaw_deg,
                            pitch_deg,
                            roll_deg,
                        }
                    );
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let b = Arc::clone(&buffers);
        cmd.set(
            "set_wind",
            lua.create_function(move |_lua, opts: Table| {
                let enabled = opts.get::<Option<bool>>("enabled").ok().flatten();
                let strength_scale = opts.get::<Option<f32>>("strength_scale").ok().flatten();
                let wave_speed = opts.get::<Option<f32>>("wave_speed").ok().flatten();
                let direction_xz = opts
                    .get::<Option<Table>>("direction_xz")
                    .ok()
                    .flatten()
                    .and_then(|t| Some([t.get::<f32>(1).ok()?, t.get::<f32>(2).ok()?]))
                    .or_else(|| {
                        let dx = opts.get::<Option<f32>>("dir_x").ok().flatten()?;
                        let dz = opts.get::<Option<f32>>("dir_z").ok().flatten()?;
                        Some([dx, dz])
                    });
                push_cmd!(
                    b,
                    ScriptCommand::SetSpatialField {
                        enabled,
                        strength_scale,
                        direction_xz,
                        wave_speed,
                    }
                );
                Ok(())
            })?,
        )?;
    }
    {
        let b = Arc::clone(&buffers);
        cmd.set(
            "set_tile_wetness",
            lua.create_function(move |_lua, (gx, gy, wetness): (i32, i32, u8)| {
                push_cmd!(b, ScriptCommand::SetTileWetness { gx, gy, wetness });
                Ok(())
            })?,
        )?;
    }
    {
        let b = Arc::clone(&buffers);
        cmd.set(
            "set_time_of_day",
            lua.create_function(move |_lua, time_of_day: Option<f32>| {
                push_cmd!(b, ScriptCommand::SetTimeOfDay { time_of_day });
                Ok(())
            })?,
        )?;
    }
    {
        let b = Arc::clone(&buffers);
        cmd.set(
            "spawn_ripple",
            lua.create_function(
                move |_lua, (x, z, amplitude, radius): (f32, f32, f32, f32)| {
                    push_cmd!(
                        b,
                        ScriptCommand::SpawnWaterRipple {
                            x,
                            z,
                            amplitude,
                            radius,
                        }
                    );
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let b = Arc::clone(&buffers);
        cmd.set(
            "spawn_particle_burst",
            lua.create_function(
                move |_lua,
                      (emitter_id, count, x, y, z): (
                    u32,
                    u32,
                    Option<f32>,
                    Option<f32>,
                    Option<f32>,
                )| {
                    let pos = match (x, y, z) {
                        (Some(px), Some(py), Some(pz)) => Some([px, py, pz]),
                        _ => None,
                    };
                    push_cmd!(
                        b,
                        ScriptCommand::SpawnParticleBurst {
                            emitter_id,
                            count,
                            pos,
                        }
                    );
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let b = Arc::clone(&buffers);
        cmd.set(
            "set_entity_color",
            lua.create_function(move |_lua, (id, r, g, bl): (u32, f32, f32, f32)| {
                push_cmd!(b, ScriptCommand::SetEntityColor { id, color: [r, g, bl] });
                Ok(())
            })?,
        )?;
    }
    {
        let b = Arc::clone(&buffers);
        cmd.set(
            "set_entity_vox_asset",
            lua.create_function(move |_lua, (id, vox_asset): (u32, Option<String>)| {
                push_cmd!(b, ScriptCommand::SetEntityVoxAsset { id, vox_asset });
                Ok(())
            })?,
        )?;
    }
    {
        let b = Arc::clone(&buffers);
        cmd.set(
            "move_collide",
            lua.create_function(move |_lua, (id, dx, dz): (u32, f32, f32)| {
                push_cmd!(b, ScriptCommand::MoveCollide { id, dx, dz });
                Ok(())
            })?,
        )?;
    }
    {
        let b = Arc::clone(&buffers);
        cmd.set(
            "apply_impulse",
            lua.create_function(move |_lua, (id, ix, iy, iz): (u32, f32, f32, f32)| {
                push_cmd!(b, ScriptCommand::ApplyImpulse { id, ix, iy, iz });
                Ok(())
            })?,
        )?;
    }
    {
        let b = Arc::clone(&buffers);
        cmd.set(
            "set_velocity",
            lua.create_function(move |_lua, (id, vx, vy, vz): (u32, f32, f32, f32)| {
                push_cmd!(b, ScriptCommand::SetVelocity { id, vx, vy, vz });
                Ok(())
            })?,
        )?;
    }
    {
        let b = Arc::clone(&buffers);
        cmd.set(
            "set_light",
            lua.create_function(move |_lua, (id, opts): (u32, Table)| {
                let intensity = opts.get::<Option<f32>>("intensity").ok().flatten();
                let radius = opts.get::<Option<f32>>("radius").ok().flatten();
                let pos = opts.get::<Option<Table>>("pos").ok().flatten().and_then(|t| {
                    Some([
                        t.get::<f32>(1).ok()?,
                        t.get::<f32>(2).ok()?,
                        t.get::<f32>(3).ok()?,
                    ])
                });
                push_cmd!(
                    b,
                    ScriptCommand::SetLight {
                        id,
                        intensity,
                        radius,
                        pos,
                    }
                );
                Ok(())
            })?,
        )?;
    }
    {
        let b = Arc::clone(&buffers);
        cmd.set(
            "set_camera_target",
            lua.create_function(move |_lua, (x, y): (f32, f32)| {
                push_cmd!(b, ScriptCommand::SetCameraTarget { x, y });
                Ok(())
            })?,
        )?;
    }
    {
        let b = Arc::clone(&buffers);
        cmd.set(
            "camera_shake",
            lua.create_function(move |_lua, amount: f32| {
                push_cmd!(b, ScriptCommand::CameraShake { amount });
                Ok(())
            })?,
        )?;
    }
    {
        let b = Arc::clone(&buffers);
        cmd.set(
            "camera_look_offset",
            lua.create_function(move |_lua, (x, z): (f32, f32)| {
                push_cmd!(b, ScriptCommand::CameraLookOffset { x, z });
                Ok(())
            })?,
        )?;
    }
    {
        let b = Arc::clone(&buffers);
        cmd.set(
            "set_tile",
            lua.create_function(move |_lua, (gx, gy, tile, height): (i32, i32, u8, u8)| {
                push_cmd!(b, ScriptCommand::SetTile { gx, gy, tile, height });
                Ok(())
            })?,
        )?;
    }
    {
        let b = Arc::clone(&buffers);
        cmd.set(
            "set_night",
            lua.create_function(move |_lua, night: f32| {
                push_cmd!(b, ScriptCommand::SetNight { night });
                Ok(())
            })?,
        )?;
    }
    {
        let b = Arc::clone(&buffers);
        cmd.set(
            "set_emitter",
            lua.create_function(move |_lua, (id, opts): (u32, Table)| {
                let enabled = opts.get::<Option<bool>>("enabled").ok().flatten();
                let count = opts.get::<Option<u32>>("count").ok().flatten();
                let pos = opts.get::<Option<Table>>("pos").ok().flatten().and_then(|t| {
                    Some([
                        t.get::<f32>(1).ok()?,
                        t.get::<f32>(2).ok()?,
                        t.get::<f32>(3).ok()?,
                    ])
                });
                push_cmd!(
                    b,
                    ScriptCommand::SetEmitter {
                        id,
                        enabled,
                        pos,
                        count,
                    }
                );
                Ok(())
            })?,
        )?;
    }
    {
        let b = Arc::clone(&buffers);
        cmd.set(
            "spawn_noise",
            lua.create_function(
                move |_lua, (x, y, z, radius, r, g, bl): (f32, f32, f32, f32, f32, f32, f32)| {
                    push_cmd!(
                        b,
                        ScriptCommand::SpawnNoise {
                            pos: [x, y, z],
                            radius,
                            color: [r, g, bl],
                        }
                    );
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let b = Arc::clone(&buffers);
        cmd.set(
            "remove_entity",
            lua.create_function(move |_lua, id: u32| {
                push_cmd!(b, ScriptCommand::RemoveEntity { id });
                Ok(())
            })?,
        )?;
    }
    {
        let b = Arc::clone(&buffers);
        cmd.set(
            "set_zone_active",
            lua.create_function(move |_lua, (id, active): (String, bool)| {
                push_cmd!(b, ScriptCommand::SetZoneActive { id, active });
                Ok(())
            })?,
        )?;
    }
    {
        let b = Arc::clone(&buffers);
        cmd.set(
            "set_occlusion_volume_active",
            lua.create_function(move |_lua, (id, active): (String, bool)| {
                push_cmd!(b, ScriptCommand::SetOcclusionVolumeActive { id, active });
                Ok(())
            })?,
        )?;
    }
    {
        let b = Arc::clone(&buffers);
        cmd.set(
            "spawn_entity",
            lua.create_function(move |_lua, opts: Table| {
                let name = opts
                    .get::<Option<String>>("name")?
                    .unwrap_or_else(|| "Entity".to_string());
                let prefab = opts
                    .get::<Option<String>>("prefab")?
                    .unwrap_or_else(|| "crate".to_string());
                let x = opts.get::<Option<f32>>("x")?.unwrap_or(0.0);
                let z = opts.get::<Option<f32>>("z")?.unwrap_or(0.0);
                let scale = opts.get::<Option<f32>>("scale")?.unwrap_or(1.0);
                let tag = opts.get::<Option<String>>("tag")?.unwrap_or_default();
                let vox_asset = opts.get::<Option<String>>("vox_asset")?;
                let color = opts
                    .get::<Option<Table>>("color")?
                    .and_then(|t| {
                        Some([
                            t.get::<f32>(1).ok()?,
                            t.get::<f32>(2).ok()?,
                            t.get::<f32>(3).ok()?,
                        ])
                    })
                    .unwrap_or([0.8, 0.8, 0.8]);
                push_cmd!(
                    b,
                    ScriptCommand::SpawnEntity {
                        name,
                        prefab,
                        x,
                        z,
                        scale,
                        color,
                        tag,
                        vox_asset,
                    }
                );
                Ok(())
            })?,
        )?;
    }
    {
        let b = Arc::clone(&buffers);
        cmd.set(
            "emit",
            lua.create_function(move |lua, val: Value| {
                let parsed: ScriptCommand = lua.from_value(val)?;
                push_cmd!(b, parsed);
                Ok(())
            })?,
        )?;
    }

    Ok(cmd)
}

fn build_ui_table(lua: &Lua, buffers: Arc<Mutex<CallBuffers>>) -> mlua::Result<Table> {
    let ui = lua.create_table()?;

    {
        let b = Arc::clone(&buffers);
        ui.set(
            "panel",
            lua.create_function(
                move |_lua,
                      (x, y, w, h, ramp_id, border_ramp_id, nine_slice): (
                    i32,
                    i32,
                    u32,
                    u32,
                    u8,
                    Option<u8>,
                    Option<bool>,
                )| {
                    b.lock().unwrap().ui_commands.push(UiRenderCommand::Panel {
                        x,
                        y,
                        w,
                        h,
                        ramp_id,
                        border_ramp_id,
                        nine_slice: nine_slice.unwrap_or(true),
                    });
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let b = Arc::clone(&buffers);
        ui.set(
            "text",
            lua.create_function(
                move |_lua, (x, y, text, ramp_id, scale): (i32, i32, String, u8, Option<u8>)| {
                    b.lock().unwrap().ui_commands.push(UiRenderCommand::Text {
                        x,
                        y,
                        text,
                        ramp_id,
                        scale: scale.unwrap_or(1).max(1),
                    });
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let b = Arc::clone(&buffers);
        ui.set(
            "bar",
            lua.create_function(
                move |_lua,
                      (x, y, w, h, fill_ratio, fill_ramp_id, bg_ramp_id): (
                    i32,
                    i32,
                    u32,
                    u32,
                    f32,
                    u8,
                    u8,
                )| {
                    b.lock().unwrap().ui_commands.push(UiRenderCommand::Bar {
                        x,
                        y,
                        w,
                        h,
                        fill_ratio: fill_ratio.clamp(0.0, 1.0),
                        fill_ramp_id,
                        bg_ramp_id,
                    });
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let b = Arc::clone(&buffers);
        ui.set(
            "icon",
            lua.create_function(
                move |_lua,
                      (x, y, sprite_id, frame, scale): (i32, i32, u32, Option<usize>, Option<u8>)| {
                    b.lock().unwrap().ui_commands.push(UiRenderCommand::Icon {
                        x,
                        y,
                        sprite_id,
                        frame: frame.unwrap_or(0),
                        scale: scale.unwrap_or(1).max(1),
                    });
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let b = Arc::clone(&buffers);
        ui.set(
            "clear",
            lua.create_function(move |_lua, ()| {
                b.lock().unwrap().ui_commands.clear();
                Ok(())
            })?,
        )?;
    }

    Ok(ui)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn luau_600_frames_determinism_state_hash_matches_100_percent() {
        let script = r#"--!strict
local M = {}
function M.on_fixed_update(ctx, dt: number)
    local fid = ctx.world.focus_id
    if fid ~= nil then
        local jitter = (ctx.rng:next() - 0.5) * 0.25 + (math.random() - 0.5) * 0.1
        local mx = ctx.input.move_x + jitter
        local mz = ctx.input.move_z + math.sin(ctx.sim_time) * 0.3
        ctx.cmd.move_collide(fid, mx * dt * 3.0, mz * dt * 3.0)
        ctx.cmd.set_entity_yaw(fid, math.deg(math.atan2(mx, mz)))
    end
    if ctx.frame == 120 then
        ctx.cmd.spawn_entity({
            name = "CrateDrop",
            prefab = "crate",
            x = 5.0 + ctx.rng:range(-0.5, 0.5),
            z = 6.0,
            scale = 1.0,
            color = { 0.8, 0.5, 0.3 },
            tag = "prop"
        })
    end
    ctx.ui.panel(4, 4, 120, 20, 2, 3, true)
    ctx.ui.text(8, 8, "FRAME " .. tostring(ctx.frame), 4, 1)
end
return M
"#;

        let run_once = || {
            let mut world = World::from_template("arpg");
            let mut rt = LuauRuntime::from_source(
                script,
                ScriptConfig {
                    seed: 42_4242,
                    ..Default::default()
                },
            )
            .unwrap();
            let hash = simulate_frames_with_script(&mut world, &mut rt, 600, |f| {
                let mut inp = ScriptInput::default();
                if f < 200 {
                    inp.move_x = 1.0;
                } else if f < 400 {
                    inp.move_z = -1.0;
                } else {
                    inp.move_x = -0.5;
                    inp.move_z = 0.5;
                }
                inp
            })
            .unwrap();
            (hash, world.entities.len(), world.time)
        };

        let (hash_a, count_a, time_a) = run_once();
        let (hash_b, count_b, time_b) = run_once();
        assert_eq!(hash_a, hash_b, "600-frame Luau state hashes diverged");
        assert_eq!(count_a, count_b);
        assert!((time_a - time_b).abs() < 1e-6);
        assert!((time_a - 10.0).abs() < 0.05);
    }

    #[test]
    fn watchdog_interrupts_infinite_loop_cleanly() {
        let bad_script = r#"
local M = {}
function M.on_fixed_update(ctx, dt)
    local x = 0
    while true do
        x = x + 1
    end
end
return M
"#;
        let mut world = World::from_template("arpg");
        let mut rt = LuauRuntime::from_source(
            bad_script,
            ScriptConfig {
                seed: 1,
                max_interrupts_per_call: 2_000,
                max_logs_per_call: 16,
            },
        )
        .unwrap();
        let err = step_world_fixed(&mut world, &mut rt, &ScriptInput::default()).unwrap_err();
        assert!(matches!(err, ScriptError::WatchdogExceeded { .. }));
    }

    #[test]
    fn sandbox_disables_io_os_debug_and_protects_globals() {
        let script = r#"
local M = {}
function M.on_init(ctx)
    assert(io == nil, "io must be nil")
    assert(os == nil, "os must be nil")
    assert(debug == nil, "debug must be nil")
    assert(package == nil, "package must be nil")
    assert(require == nil, "require must be nil")
    assert(dofile == nil, "dofile must be nil")
    assert(loadfile == nil, "loadfile must be nil")
    assert(type(sim_time) == "function")
    ctx.log("sandbox_ok")
end
return M
"#;
        let world = World::from_template("arpg");
        let mut rt = LuauRuntime::from_source(script, ScriptConfig::default()).unwrap();
        let out = rt.call_init(&world).unwrap();
        assert_eq!(out.logs, vec!["sandbox_ok".to_string()]);
    }

    #[test]
    fn hot_reload_and_ui_builder_commands_work() {
        let mut world = World::from_template("arpg");
        let mut rt = LuauRuntime::from_source(DEFAULT_PLAYABLE_SCRIPT, ScriptConfig::default()).unwrap();
        let out1 = step_world_fixed(&mut world, &mut rt, &ScriptInput::default()).unwrap();
        assert_eq!(out1.ui_commands.len(), 3);
        assert_eq!(world.ui_commands.len(), 3);

        // Hot-reload with global-style functions (no `return M`)
        let reloaded = r#"
function on_fixed_update(ctx, dt)
    ctx.cmd.set_night(0.85)
    ctx.ui.text(10, 10, "RELOADED", 4, 2)
end
"#;
        rt.load_source(reloaded, "reloaded.luau").unwrap();
        let out2 = step_world_fixed(&mut world, &mut rt, &ScriptInput::default()).unwrap();
        assert_eq!(out2.ui_commands.len(), 1);
        assert!((world.settings.night - 0.85).abs() < 1e-5);
    }

    #[test]
    fn v4_luau_bindings_and_state_hash_work() {
        let script = r#"
function on_fixed_update(ctx, dt)
    local first = ctx.world.entities[1]
    assert(first ~= nil)
    ctx.cmd.set_entity_rotation(first.id, 30, 8, -5)
    ctx.cmd.set_wind({ enabled = true, strength_scale = 1.5, direction_xz = { 1, 0 }, wave_speed = 5 })
    ctx.cmd.set_tile_wetness(0, 0, 220)
    ctx.cmd.set_time_of_day(0.65)
    ctx.cmd.spawn_ripple(0.5, -0.5, 0.14, 2.2)
    ctx.cmd.spawn_particle_burst(1, 12, 0.0, 1.0, 0.0)
    local fx, fy, fz = ctx.world.sample_field(0.0, 0.5, 0.0)
    ctx.log(string.format("%.2f,%.2f,%.2f", fx, fy, fz))
end
"#;
        let mut world = World::from_template("arpg");
        let hash_before = compute_world_state_hash(&world);
        let mut rt = LuauRuntime::from_source(script, ScriptConfig::default()).unwrap();
        let out = step_world_fixed(&mut world, &mut rt, &ScriptInput::default()).unwrap();
        assert_eq!(out.logs.len(), 1);
        assert_ne!(hash_before, compute_world_state_hash(&world));
        assert_eq!(world.entities[0].pitch_deg, 8.0);
        assert_eq!(world.entities[0].roll_deg, -5.0);
        assert!(world.spatial_field.enabled);
        assert!((world.tilemap.wetness_at(0, 0) - 220.0 / 255.0).abs() < 1e-3);
        assert_eq!(world.settings.time_of_day, Some(0.65));
        assert_eq!(world.ripples.len(), 1);
        assert_eq!(world.pending_particle_bursts.len(), 1);
        // Second step sees active wind via sample_field.
        let out2 = step_world_fixed(&mut world, &mut rt, &ScriptInput::default()).unwrap();
        assert_ne!(out2.logs[0], "0.00,0.00,0.00");
    }
}
