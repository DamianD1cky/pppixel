use std::collections::BTreeMap;
use std::path::{Component, Path};

use glam::Vec2;
use mlua::{Lua, MultiValue, Result as LuaResult, Table, UserData, UserDataMethods, Value};
use pppixel_core::{
    has_line_of_sight_with_runtime, AnimFrameEvent, BlackboardValue, BodyKind, Collider2D,
    EngineError, EngineResult, ErrorStage, InputAction, InputFrame, MultiLayerTileMap,
    ParticleBurst25D, SimWorld, TileLayer, WaterRipple, WorldPos25D,
};

use crate::host::{
    facing_to_str, parse_facing_str, parse_time_of_day, CameraCmd, CombatCmd, CommandBuffer,
    EntityCmd, EnvCmd, SaveCmd, UiCmd,
};

/// Zero-copy scoped read-only query view over `SimWorld` and `MultiLayerTileMap`.
pub(crate) struct WorldView<'a> {
    pub(crate) sim: &'a SimWorld,
    pub(crate) tilemap: &'a MultiLayerTileMap,
}

impl UserData for WorldView<'_> {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("sim_frame", |_, this, ()| Ok(this.sim.sim_frame as i64));
        methods.add_method("hitstop_frames", |_, this, ()| {
            Ok(this.sim.hitstop_frames as i64)
        });
        methods.add_method("player_id", |_, this, ()| {
            for (&sid, &eid) in &this.sim.stable_index {
                if this.sim.entities.get(eid).is_some_and(|e| e.is_player) {
                    return Ok(Some(sid));
                }
            }
            Ok(None)
        });
        methods.add_method("entity_exists", |_, this, sid: u32| {
            Ok(this.sim.stable_index.contains_key(&sid))
        });
        methods.add_method("get_pos", |_, this, sid: u32| {
            let Some(&eid) = this.sim.stable_index.get(&sid) else {
                return Ok(MultiValue::new());
            };
            if let Some(e) = this.sim.entities.get(eid) {
                Ok(MultiValue::from_vec(vec![
                    Value::Number(e.pos.x as f64),
                    Value::Number(e.pos.y as f64),
                    Value::Number(e.pos.z as f64),
                ]))
            } else {
                Ok(MultiValue::new())
            }
        });
        methods.add_method("get_vel", |_, this, sid: u32| {
            let Some(&eid) = this.sim.stable_index.get(&sid) else {
                return Ok(MultiValue::new());
            };
            if let Some(e) = this.sim.entities.get(eid) {
                Ok(MultiValue::from_vec(vec![
                    Value::Number(e.vel[0] as f64),
                    Value::Number(e.vel[1] as f64),
                ]))
            } else {
                Ok(MultiValue::new())
            }
        });
        methods.add_method("get_facing", |_, this, sid: u32| {
            let Some(&eid) = this.sim.stable_index.get(&sid) else {
                return Ok(None);
            };
            Ok(this.sim.entities.get(eid).map(|e| facing_to_str(e.facing)))
        });
        methods.add_method("get_hp", |_, this, sid: u32| {
            let Some(&eid) = this.sim.stable_index.get(&sid) else {
                return Ok(MultiValue::new());
            };
            if let Some(c) = this.sim.combat_states.get(eid) {
                Ok(MultiValue::from_vec(vec![
                    Value::Integer(c.hp),
                    Value::Integer(c.max_hp),
                ]))
            } else {
                Ok(MultiValue::new())
            }
        });
        methods.add_method("is_invuln", |_, this, sid: u32| {
            let Some(&eid) = this.sim.stable_index.get(&sid) else {
                return Ok(false);
            };
            Ok(this.sim.combat_states.get(eid).is_some_and(|c| c.invuln))
        });
        methods.add_method("query_circle", |lua, this, (cx, cy, r): (f32, f32, f32)| {
            let r2 = r.max(0.0) * r.max(0.0);
            let tbl = lua.create_table()?;
            let mut idx = 1usize;
            for (&sid, &eid) in &this.sim.stable_index {
                if let Some(ent) = this.sim.entities.get(eid) {
                    let dx = ent.pos.x - cx;
                    let dy = ent.pos.y - cy;
                    if dx * dx + dy * dy <= r2 {
                        tbl.set(idx, sid)?;
                        idx += 1;
                    }
                }
            }
            Ok(tbl)
        });
        methods.add_method(
            "raycast",
            |_, this, (x0, y0, x1, y1): (f32, f32, f32, f32)| {
                Ok(has_line_of_sight_with_runtime(
                    this.tilemap,
                    Some(&this.sim.tile_runtime),
                    Vec2::new(x0, y0),
                    Vec2::new(x1, y1),
                ))
            },
        );
        methods.add_method("get_tile", |_, this, (tx, ty): (i32, i32)| {
            Ok(this.tilemap.get_tile(TileLayer::Ground, tx, ty))
        });
        methods.add_method("is_tile_blocked", |_, this, (tx, ty): (i32, i32)| {
            Ok(this
                .tilemap
                .move_cost(tx, ty, Some(&this.sim.tile_runtime), None)
                .is_none())
        });
        methods.add_method("bb_get", |lua, this, key: String| {
            match this.sim.bb_get(&key) {
                Some(val) => blackboard_to_lua(lua, val),
                None => Ok(Value::Nil),
            }
        });
        methods.add_method("prop_get", |lua, this, (sid, key): (u32, String)| {
            let Some(&eid) = this.sim.stable_index.get(&sid) else {
                return Ok(Value::Nil);
            };
            match this.sim.prop_get(eid, &key) {
                Some(val) => blackboard_to_lua(lua, val),
                None => Ok(Value::Nil),
            }
        });
    }
}

/// Zero-copy scoped command emitter exposed as `ctx` to Luau hooks.
pub(crate) struct CmdContext<'a> {
    pub(crate) cmds: &'a mut CommandBuffer,
    pub(crate) sim: &'a SimWorld,
}

impl UserData for CmdContext<'_> {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("bb_get", |lua, this, key: String| {
            match this.sim.bb_get(&key) {
                Some(val) => blackboard_to_lua(lua, val),
                None => Ok(Value::Nil),
            }
        });
        methods.add_method("prop_get", |lua, this, (sid, key): (u32, String)| {
            let Some(&eid) = this.sim.stable_index.get(&sid) else {
                return Ok(Value::Nil);
            };
            match this.sim.prop_get(eid, &key) {
                Some(val) => blackboard_to_lua(lua, val),
                None => Ok(Value::Nil),
            }
        });
        methods.add_method_mut("bb_set", |_, this, (key, val): (String, Value)| {
            let bb = lua_to_blackboard(val)?;
            this.cmds.entity.push(EntityCmd::BbSet { key, value: bb });
            Ok(())
        });
        methods.add_method_mut(
            "prop_set",
            |_, this, (stable_id, key, val): (u32, String, Value)| {
                let bb = lua_to_blackboard(val)?;
                this.cmds.entity.push(EntityCmd::PropSet {
                    stable_id,
                    key,
                    value: bb,
                });
                Ok(())
            },
        );
        methods.add_method_mut(
            "spawn_entity",
            |_,
             this,
             (stable_id, name, asset_key, x, y, z, is_player): (
                u32,
                String,
                String,
                f32,
                f32,
                f32,
                Option<bool>,
            )| {
                this.cmds.entity.push(EntityCmd::Spawn {
                    stable_id,
                    name,
                    asset_key,
                    pos: WorldPos25D::new(x, y, z),
                    is_player: is_player.unwrap_or(false),
                    body_kind: BodyKind::Dynamic,
                    collider: Collider2D::Circle { radius: 0.35 },
                });
                Ok(())
            },
        );
        methods.add_method_mut("despawn_entity", |_, this, stable_id: u32| {
            this.cmds.entity.push(EntityCmd::Despawn { stable_id });
            Ok(())
        });
        methods.add_method_mut("set_pos", |_, this, (stable_id, x, y, z): (u32, f32, f32, f32)| {
            this.cmds.entity.push(EntityCmd::SetPos {
                stable_id,
                pos: WorldPos25D::new(x, y, z),
            });
            Ok(())
        });
        methods.add_method_mut("set_vel", |_, this, (stable_id, vx, vy): (u32, f32, f32)| {
            this.cmds.entity.push(EntityCmd::SetVel {
                stable_id,
                vel: [vx, vy],
            });
            Ok(())
        });
        methods.add_method_mut("set_facing", |_, this, (stable_id, f): (u32, String)| {
            this.cmds.entity.push(EntityCmd::SetFacing {
                stable_id,
                facing: parse_facing_str(&f),
            });
            Ok(())
        });
        methods.add_method_mut(
            "play_anim",
            |_, this, (stable_id, clip, facing, restart): (u32, String, String, Option<bool>)| {
                this.cmds.entity.push(EntityCmd::PlayAnim {
                    stable_id,
                    clip,
                    facing: parse_facing_str(&facing),
                    restart: restart.unwrap_or(false),
                });
                Ok(())
            },
        );
        methods.add_method_mut("set_hit_flash", |_, this, (stable_id, frames): (u32, u8)| {
            this.cmds
                .entity
                .push(EntityCmd::SetHitFlash { stable_id, frames });
            Ok(())
        });
        methods.add_method_mut(
            "apply_damage",
            |_, this, (target_id, amount, stun): (u32, i32, Option<u16>)| {
                this.cmds.combat.push(CombatCmd::ApplyDamage {
                    target_id,
                    amount,
                    stun_frames: stun.unwrap_or(0),
                });
                Ok(())
            },
        );
        methods.add_method_mut("heal", |_, this, (target_id, amount): (u32, i32)| {
            this.cmds.combat.push(CombatCmd::Heal { target_id, amount });
            Ok(())
        });
        methods.add_method_mut("set_invuln", |_, this, (target_id, invuln): (u32, bool)| {
            this.cmds
                .combat
                .push(CombatCmd::SetInvuln { target_id, invuln });
            Ok(())
        });
        methods.add_method_mut("set_hitstop", |_, this, frames: u16| {
            this.cmds.combat.push(CombatCmd::SetHitstop { frames });
            Ok(())
        });
        methods.add_method_mut(
            "enable_hitbox",
            |_, this, (stable_id, radius, ox, oy, tag): (u32, f32, f32, f32, String)| {
                this.cmds.combat.push(CombatCmd::EnableHitbox {
                    stable_id,
                    radius,
                    offset: [ox, oy],
                    damage_tag: tag,
                });
                Ok(())
            },
        );
        methods.add_method_mut("disable_hitbox", |_, this, stable_id: u32| {
            this.cmds
                .combat
                .push(CombatCmd::DisableHitbox { stable_id });
            Ok(())
        });
        methods.add_method_mut("set_time_of_day", |_, this, mode: String| {
            if let Some(tod) = parse_time_of_day(&mode) {
                this.cmds.env.push(EnvCmd::SetTimeOfDay { mode: tod });
            }
            Ok(())
        });
        methods.add_method_mut("push_ripple", |_, this, (x, y, amp): (f32, f32, Option<f32>)| {
            let birth = this.sim.sim_frame as f32 / 60.0;
            this.cmds.env.push(EnvCmd::PushRipple {
                ripple: WaterRipple {
                    origin_xy: [x, y],
                    birth_time: birth,
                    amplitude: amp.unwrap_or(0.05),
                    wavelength: 0.85,
                    speed: 1.6,
                },
            });
            Ok(())
        });
        methods.add_method_mut(
            "spawn_burst",
            |_,
             this,
             (x, y, z, count, speed, r, g, b, emissive): (
                f32,
                f32,
                f32,
                u16,
                f32,
                u8,
                u8,
                u8,
                Option<bool>,
            )| {
                this.cmds.env.push(EnvCmd::SpawnBurst {
                    burst: ParticleBurst25D {
                        pos: WorldPos25D::new(x, y, z),
                        count,
                        speed,
                        color_rgba: [r, g, b, 255],
                        emissive: emissive.unwrap_or(true),
                    },
                });
                Ok(())
            },
        );
        methods.add_method_mut(
            "set_tile_blocked",
            |_, this, (tx, ty, blocked): (i32, i32, bool)| {
                this.cmds
                    .env
                    .push(EnvCmd::SetTileBlocked { tx, ty, blocked });
                Ok(())
            },
        );
        methods.add_method_mut("set_camera_target", |_, this, (x, y): (f32, f32)| {
            this.cmds.camera.push(CameraCmd::SetTarget { xy: [x, y] });
            Ok(())
        });
        methods.add_method_mut("camera_shake", |_, this, (intensity, dur): (f32, f32)| {
            this.cmds.camera.push(CameraCmd::Shake {
                intensity,
                duration_sec: dur,
            });
            Ok(())
        });
        methods.add_method_mut("ui_set_slot", |_, this, (key, value): (String, String)| {
            this.cmds.ui.push(UiCmd::SetHudSlot { key, value });
            Ok(())
        });
        methods.add_method_mut("ui_toast", |_, this, (text, dur): (String, Option<f32>)| {
            this.cmds.ui.push(UiCmd::ShowToast {
                text,
                duration_sec: dur.unwrap_or(2.0),
            });
            Ok(())
        });
        methods.add_method_mut("ui_dialogue", |_, this, (speaker, body): (String, String)| {
            this.cmds
                .ui
                .push(UiCmd::ShowDialogue { speaker, body });
            Ok(())
        });
        methods.add_method_mut("ui_clear_dialogue", |_, this, ()| {
            this.cmds.ui.push(UiCmd::ClearDialogue);
            Ok(())
        });
        methods.add_method_mut("request_save", |_, this, slot: String| {
            this.cmds.save.push(SaveCmd::RequestSave { slot });
            Ok(())
        });
        methods.add_method_mut("request_load", |_, this, slot: String| {
            this.cmds.save.push(SaveCmd::RequestLoad { slot });
            Ok(())
        });
    }
}

pub fn normalize_module_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') || trimmed.contains('\\') || trimmed.contains(':')
    {
        return Err("empty or illegal module path characters".to_string());
    }
    let stripped = trimmed
        .strip_prefix("scripts/")
        .unwrap_or(trimmed)
        .strip_suffix(".luau")
        .or_else(|| {
            trimmed
                .strip_prefix("scripts/")
                .unwrap_or(trimmed)
                .strip_suffix(".lua")
        })
        .unwrap_or_else(|| trimmed.strip_prefix("scripts/").unwrap_or(trimmed));
    if stripped.is_empty() {
        return Err("module path resolved to empty".to_string());
    }
    let mut parts = Vec::new();
    for comp in Path::new(stripped).components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                if s.is_empty() {
                    return Err("empty path segment".to_string());
                }
                parts.push(s.into_owned());
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err("path traversal outside scripts/ is forbidden".to_string());
            }
            Component::CurDir => {
                return Err("relative '.' segment is forbidden in module path".to_string());
            }
        }
    }
    if parts.is_empty() {
        return Err("empty normalized module path".to_string());
    }
    Ok(parts.join("/"))
}

pub(crate) fn collect_scripts_dir(
    scripts_root: &Path,
    cur_dir: &Path,
    out: &mut BTreeMap<String, String>,
) -> EngineResult<()> {
    let read_dir = std::fs::read_dir(cur_dir).map_err(|source| EngineError::Io {
        path: cur_dir.to_path_buf(),
        source,
    })?;
    let mut entries: Vec<_> = read_dir.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path).map_err(|source| EngineError::Io {
            path: path.clone(),
            source,
        })?;
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            collect_scripts_dir(scripts_root, &path, out)?;
        } else if meta.is_file() {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or_default();
            if ext == "luau" || ext == "lua" {
                let rel = path
                    .strip_prefix(scripts_root)
                    .map_err(|_| EngineError::PathTraversal {
                        path: path.clone(),
                        root: scripts_root.to_path_buf(),
                    })?;
                let key = normalize_module_name(&rel.to_string_lossy().replace('\\', "/"))
                    .map_err(|msg| EngineError::Validation {
                        stage: ErrorStage::Script,
                        message: msg,
                    })?;
                let src = std::fs::read_to_string(&path).map_err(|source| EngineError::Io {
                    path: path.clone(),
                    source,
                })?;
                out.insert(key, src);
            }
        }
    }
    Ok(())
}

fn blackboard_to_lua(lua: &Lua, val: &BlackboardValue) -> LuaResult<Value> {
    match val {
        BlackboardValue::Bool(b) => Ok(Value::Boolean(*b)),
        BlackboardValue::Int(i) => {
            if let Ok(small) = i32::try_from(*i) {
                Ok(Value::Integer(small))
            } else {
                Ok(Value::Number(*i as f64))
            }
        }
        BlackboardValue::Float(f) => Ok(Value::Number(*f as f64)),
        BlackboardValue::Str(s) => Ok(Value::String(lua.create_string(s)?)),
        BlackboardValue::Vec2([x, y]) => {
            let t = lua.create_table()?;
            t.set("x", *x)?;
            t.set("y", *y)?;
            Ok(Value::Table(t))
        }
    }
}

fn lua_to_blackboard(val: Value) -> LuaResult<BlackboardValue> {
    match val {
        Value::Boolean(b) => Ok(BlackboardValue::Bool(b)),
        Value::Integer(i) => Ok(BlackboardValue::Int(i64::from(i))),
        Value::Number(n) => {
            if !n.is_finite() {
                return Err(mlua::Error::RuntimeError(
                    "blackboard float value must be finite (NaN/Infinity rejected)".to_string(),
                ));
            }
            const MAX_SAFE_INT: f64 = 9_007_199_254_740_992.0; // 2^53
            if n.fract() == 0.0 && (-MAX_SAFE_INT..=MAX_SAFE_INT).contains(&n) {
                Ok(BlackboardValue::Int(n as i64))
            } else {
                let f = n as f32;
                if !f.is_finite() {
                    return Err(mlua::Error::RuntimeError(
                        "blackboard float value overflows finite f32 range".to_string(),
                    ));
                }
                Ok(BlackboardValue::Float(f))
            }
        }
        Value::String(s) => Ok(BlackboardValue::Str(s.to_str()?.to_string())),
        Value::Table(t) => {
            let x: f32 = t.get("x")?;
            let y: f32 = t.get("y")?;
            if !x.is_finite() || !y.is_finite() {
                return Err(mlua::Error::RuntimeError(
                    "blackboard Vec2 components must be finite".to_string(),
                ));
            }
            Ok(BlackboardValue::Vec2([x, y]))
        }
        other => Err(mlua::Error::RuntimeError(format!(
            "unsupported blackboard value type '{}'",
            other.type_name()
        ))),
    }
}

fn action_name(a: InputAction) -> &'static str {
    match a {
        InputAction::PrimaryAttack => "primary_attack",
        InputAction::SecondaryAttack => "secondary_attack",
        InputAction::Dodge => "dodge",
        InputAction::Interact => "interact",
        InputAction::OpenMenu => "open_menu",
        InputAction::UiConfirm => "ui_confirm",
        InputAction::UiCancel => "ui_cancel",
    }
}

pub(crate) fn input_frame_to_lua(lua: &Lua, input: &InputFrame) -> LuaResult<Table> {
    let tbl = lua.create_table()?;
    tbl.set("move_x", input.move_vec[0])?;
    tbl.set("move_y", input.move_vec[1])?;
    if let Some([dx, dy]) = input.aim_dir {
        tbl.set("aim_dir_x", dx)?;
        tbl.set("aim_dir_y", dy)?;
    }
    if let Some([ax, ay]) = input.aim_world {
        tbl.set("aim_x", ax)?;
        tbl.set("aim_y", ay)?;
    }
    let pressed = lua.create_table()?;
    for &a in &input.pressed {
        pressed.set(action_name(a), true)?;
    }
    tbl.set("pressed", pressed)?;
    let held = lua.create_table()?;
    for &a in &input.held {
        held.set(action_name(a), true)?;
    }
    tbl.set("held", held)?;
    let intents = lua.create_table()?;
    for (idx, it) in input.ui_intents.iter().enumerate() {
        let row = lua.create_table()?;
        row.set("kind", it.kind.as_str())?;
        row.set("payload", it.payload.as_str())?;
        intents.set(idx + 1, row)?;
    }
    tbl.set("ui_intents", intents)?;
    Ok(tbl)
}

pub(crate) fn anim_event_to_lua(lua: &Lua, event: &AnimFrameEvent) -> LuaResult<Table> {
    let tbl = lua.create_table()?;
    match event {
        AnimFrameEvent::EnableHitbox {
            shape,
            offset,
            damage_tag,
        } => {
            tbl.set("kind", "enable_hitbox")?;
            tbl.set("offset_x", offset[0])?;
            tbl.set("offset_y", offset[1])?;
            tbl.set("damage_tag", damage_tag.as_str())?;
            match shape {
                Collider2D::Circle { radius } => {
                    tbl.set("shape", "circle")?;
                    tbl.set("radius", *radius)?;
                }
                Collider2D::Aabb { half_extents } => {
                    tbl.set("shape", "aabb")?;
                    tbl.set("half_w", half_extents[0])?;
                    tbl.set("half_h", half_extents[1])?;
                }
                Collider2D::None => {
                    tbl.set("shape", "none")?;
                }
            }
        }
        AnimFrameEvent::DisableHitbox => {
            tbl.set("kind", "disable_hitbox")?;
        }
        AnimFrameEvent::SetInvuln { active } => {
            tbl.set("kind", "set_invuln")?;
            tbl.set("value", *active)?;
        }
        AnimFrameEvent::SpawnVfx { vfx_id, socket } => {
            tbl.set("kind", "spawn_vfx")?;
            tbl.set("vfx_id", vfx_id.as_str())?;
            tbl.set("socket", socket.as_str())?;
        }
        AnimFrameEvent::EmitSignal { signal } => {
            tbl.set("kind", "emit_signal")?;
            tbl.set("signal", signal.as_str())?;
        }
    }
    Ok(tbl)
}
