use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use pppixel_core::{
    ActiveHitbox, AnimFrameEvent, BlackboardValue, BodyKind, Collider2D, CombatState,
    EngineResult, Facing8, FieldKernel25D, InputFrame, MultiLayerTileMap, ParticleBurst25D,
    SimEntity, SimWorld, TimeOfDay, UiIntent, WaterRipple, WorldPos25D,
};
use serde::{Deserialize, Serialize};

pub const DEFAULT_WATCHDOG_LIMIT_MS: u64 = 8;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScriptErrorInfo {
    pub code: String,
    pub stage: String,
    pub message: String,
    pub module: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScriptReloadReport {
    pub ok: bool,
    pub kept_last_good: bool,
    pub entry: String,
    pub loaded_modules: Vec<String>,
    pub reload_ms: f32,
    pub error: Option<ScriptErrorInfo>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptStepMetrics {
    pub step_us: u64,
    pub watchdog_limit_us: u64,
    pub watchdog_headroom_us: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum EntityCmd {
    Spawn {
        stable_id: u32,
        name: String,
        asset_key: String,
        pos: WorldPos25D,
        is_player: bool,
        body_kind: BodyKind,
        collider: Collider2D,
    },
    Despawn {
        stable_id: u32,
    },
    SetPos {
        stable_id: u32,
        pos: WorldPos25D,
    },
    SetVel {
        stable_id: u32,
        vel: [f32; 2],
    },
    SetFacing {
        stable_id: u32,
        facing: Facing8,
    },
    PlayAnim {
        stable_id: u32,
        clip: String,
        facing: Facing8,
        restart: bool,
    },
    SetHitFlash {
        stable_id: u32,
        frames: u8,
    },
    BbSet {
        key: String,
        value: BlackboardValue,
    },
    PropSet {
        stable_id: u32,
        key: String,
        value: BlackboardValue,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CombatCmd {
    ApplyDamage {
        target_id: u32,
        amount: i32,
        stun_frames: u16,
    },
    Heal {
        target_id: u32,
        amount: i32,
    },
    SetInvuln {
        target_id: u32,
        invuln: bool,
    },
    SetHitstop {
        frames: u16,
    },
    EnableHitbox {
        stable_id: u32,
        radius: f32,
        offset: [f32; 2],
        damage_tag: String,
    },
    DisableHitbox {
        stable_id: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum EnvCmd {
    SetTimeOfDay {
        mode: TimeOfDay,
    },
    PushRipple {
        ripple: WaterRipple,
    },
    SpawnBurst {
        burst: ParticleBurst25D,
    },
    PushFieldKernel {
        kernel: FieldKernel25D,
    },
    SetTileBlocked {
        tx: i32,
        ty: i32,
        blocked: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CameraCmd {
    SetTarget { xy: [f32; 2] },
    Shake { intensity: f32, duration_sec: f32 },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum UiCmd {
    SetHudSlot { key: String, value: String },
    ShowToast { text: String, duration_sec: f32 },
    ShowDialogue { speaker: String, body: String },
    ClearDialogue,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SaveCmd {
    RequestSave { slot: String },
    RequestLoad { slot: String },
}

/// Domain-grouped deterministic command buffer emitted by stateless scripts.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandBuffer {
    pub entity: Vec<EntityCmd>,
    pub combat: Vec<CombatCmd>,
    pub env: Vec<EnvCmd>,
    pub camera: Vec<CameraCmd>,
    pub ui: Vec<UiCmd>,
    pub save: Vec<SaveCmd>,
}

#[derive(Debug, Default, Clone)]
pub struct AppliedSideEffects {
    pub bursts: Vec<ParticleBurst25D>,
    pub time_of_day: Option<TimeOfDay>,
    pub camera_target: Option<[f32; 2]>,
    pub camera_shake: Option<(f32, f32)>,
    pub ui_cmds: Vec<UiCmd>,
    pub save_cmds: Vec<SaveCmd>,
    pub facing_overrides: BTreeSet<u32>,
}

impl CommandBuffer {
    pub fn clear(&mut self) {
        self.entity.clear();
        self.combat.clear();
        self.env.clear();
        self.camera.clear();
        self.ui.clear();
        self.save.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.entity.is_empty()
            && self.combat.is_empty()
            && self.env.is_empty()
            && self.camera.is_empty()
            && self.ui.is_empty()
            && self.save.is_empty()
    }

    /// Deterministically commits buffered commands to `SimWorld` in fixed domain order.
    pub fn apply_to_sim(&self, sim: &mut SimWorld) -> AppliedSideEffects {
        let mut fx = AppliedSideEffects::default();

        for cmd in &self.entity {
            match cmd {
                EntityCmd::Spawn {
                    stable_id,
                    name,
                    asset_key,
                    pos,
                    is_player,
                    body_kind,
                    collider,
                } => {
                    let eid = sim.spawn_entity(SimEntity {
                        stable_id: *stable_id,
                        name: name.clone(),
                        asset_key: asset_key.clone(),
                        asset_id: None,
                        pos: *pos,
                        vel: [0.0, 0.0],
                        facing: Facing8::South,
                        body_kind: *body_kind,
                        collider: *collider,
                        is_player: *is_player,
                        active: true,
                    });
                    if let Some(entry) = sim.combat_states.entry(eid) {
                        entry.or_insert(CombatState {
                            hp: 100,
                            max_hp: 100,
                            ..Default::default()
                        });
                    }
                }
                EntityCmd::Despawn { stable_id } => {
                    if let Some(eid) = sim.stable_index.remove(stable_id) {
                        sim.entities.remove(eid);
                        sim.anim_states.remove(eid);
                        sim.combat_states.remove(eid);
                        sim.entity_props.remove(eid);
                    }
                }
                EntityCmd::SetPos { stable_id, pos } => {
                    if let Some(&eid) = sim.stable_index.get(stable_id) {
                        if let Some(ent) = sim.entities.get_mut(eid) {
                            ent.pos = *pos;
                        }
                    }
                }
                EntityCmd::SetVel { stable_id, vel } => {
                    if let Some(&eid) = sim.stable_index.get(stable_id) {
                        if let Some(ent) = sim.entities.get_mut(eid) {
                            ent.vel = *vel;
                        }
                    }
                }
                EntityCmd::SetFacing { stable_id, facing } => {
                    if let Some(&eid) = sim.stable_index.get(stable_id) {
                        if let Some(ent) = sim.entities.get_mut(eid) {
                            ent.facing = *facing;
                        }
                        if let Some(anim) = sim.anim_states.get_mut(eid) {
                            anim.facing = *facing;
                        }
                        fx.facing_overrides.insert(*stable_id);
                    }
                }
                EntityCmd::PlayAnim {
                    stable_id,
                    clip,
                    facing,
                    restart,
                } => {
                    if let Some(&eid) = sim.stable_index.get(stable_id) {
                        if let Some(ent) = sim.entities.get_mut(eid) {
                            ent.facing = *facing;
                        }
                        if let Some(anim) = sim.anim_states.get_mut(eid) {
                            anim.play(clip.clone(), *facing, *restart);
                        }
                        fx.facing_overrides.insert(*stable_id);
                    }
                }
                EntityCmd::SetHitFlash { stable_id, frames } => {
                    if let Some(&eid) = sim.stable_index.get(stable_id) {
                        if let Some(anim) = sim.anim_states.get_mut(eid) {
                            anim.hit_flash_frames = *frames;
                        }
                    }
                }
                EntityCmd::BbSet { key, value } => {
                    sim.bb_set(key.clone(), value.clone());
                }
                EntityCmd::PropSet {
                    stable_id,
                    key,
                    value,
                } => {
                    if let Some(&eid) = sim.stable_index.get(stable_id) {
                        sim.prop_set(eid, key.clone(), value.clone());
                    }
                }
            }
        }

        for cmd in &self.combat {
            match cmd {
                CombatCmd::ApplyDamage {
                    target_id,
                    amount,
                    stun_frames,
                } => {
                    if let Some(&eid) = sim.stable_index.get(target_id) {
                        if let Some(entry) = sim.combat_states.entry(eid) {
                            let combat = entry.or_insert(CombatState {
                                hp: 100,
                                max_hp: 100,
                                ..Default::default()
                            });
                            if !combat.invuln && *amount > 0 {
                                combat.hp = (combat.hp - *amount).max(0);
                                combat.stun_frames = combat.stun_frames.max(*stun_frames);
                                if let Some(anim) = sim.anim_states.get_mut(eid) {
                                    anim.hit_flash_frames = anim.hit_flash_frames.max(6);
                                }
                            }
                        }
                    }
                }
                CombatCmd::Heal { target_id, amount } => {
                    if let Some(&eid) = sim.stable_index.get(target_id) {
                        if let Some(combat) = sim.combat_states.get_mut(eid) {
                            if *amount > 0 {
                                combat.hp = (combat.hp + *amount).min(combat.max_hp.max(1));
                            }
                        }
                    }
                }
                CombatCmd::SetInvuln { target_id, invuln } => {
                    if let Some(&eid) = sim.stable_index.get(target_id) {
                        if let Some(entry) = sim.combat_states.entry(eid) {
                            let combat = entry.or_insert(CombatState {
                                hp: 100,
                                max_hp: 100,
                                ..Default::default()
                            });
                            combat.invuln = *invuln;
                        }
                    }
                }
                CombatCmd::SetHitstop { frames } => {
                    sim.hitstop_frames = sim.hitstop_frames.max(*frames);
                }
                CombatCmd::EnableHitbox {
                    stable_id,
                    radius,
                    offset,
                    damage_tag,
                } => {
                    if let Some(&eid) = sim.stable_index.get(stable_id) {
                        if let Some(entry) = sim.combat_states.entry(eid) {
                            let combat = entry.or_insert(CombatState {
                                hp: 100,
                                max_hp: 100,
                                ..Default::default()
                            });
                            combat.active_hitbox = Some(ActiveHitbox {
                                shape: Collider2D::Circle {
                                    radius: radius.max(0.05),
                                },
                                offset: *offset,
                                damage_tag: damage_tag.clone(),
                            });
                        }
                    }
                }
                CombatCmd::DisableHitbox { stable_id } => {
                    if let Some(&eid) = sim.stable_index.get(stable_id) {
                        if let Some(combat) = sim.combat_states.get_mut(eid) {
                            combat.active_hitbox = None;
                        }
                    }
                }
            }
        }

        for cmd in &self.env {
            match cmd {
                EnvCmd::SetTimeOfDay { mode } => {
                    fx.time_of_day = Some(*mode);
                }
                EnvCmd::PushRipple { ripple } => {
                    sim.push_ripple(ripple.clone());
                }
                EnvCmd::SpawnBurst { burst } => {
                    fx.bursts.push(burst.clone());
                }
                EnvCmd::PushFieldKernel { kernel } => {
                    if sim.field_kernels.len() >= 32 {
                        sim.field_kernels.remove(0);
                    }
                    sim.field_kernels.push(kernel.clone());
                }
                EnvCmd::SetTileBlocked { tx, ty, blocked } => {
                    sim.tile_runtime.blocked_overrides.insert((*tx, *ty), *blocked);
                }
            }
        }

        for cmd in &self.camera {
            match cmd {
                CameraCmd::SetTarget { xy } => {
                    sim.camera_pos = glam::Vec2::new(xy[0], xy[1]);
                    fx.camera_target = Some(*xy);
                }
                CameraCmd::Shake {
                    intensity,
                    duration_sec,
                } => {
                    fx.camera_shake = Some((*intensity, *duration_sec));
                }
            }
        }

        fx.ui_cmds = self.ui.clone();
        fx.save_cmds = self.save.clone();
        fx
    }
}

/// Backend-agnostic stateless script host trait (isolates `mlua` from runtime/CLI/Studio).
pub trait ScriptHost {
    fn reload_from_project(&mut self, project_root: &Path, entry_rel_path: &str)
        -> ScriptReloadReport;

    fn reload_from_sources(
        &mut self,
        entry_module: &str,
        modules: &BTreeMap<String, String>,
    ) -> ScriptReloadReport;

    /// Destroys and recreates the live VM from the last good script sources (used by `--strict-stateless`).
    fn reset_vm(&mut self) -> EngineResult<()>;

    fn call_on_init(
        &mut self,
        sim: &SimWorld,
        tilemap: &MultiLayerTileMap,
        cmds: &mut CommandBuffer,
    ) -> EngineResult<ScriptStepMetrics>;

    fn call_on_fixed_step(
        &mut self,
        sim: &SimWorld,
        tilemap: &MultiLayerTileMap,
        input: &InputFrame,
        dt_sec: f32,
        cmds: &mut CommandBuffer,
    ) -> EngineResult<ScriptStepMetrics>;

    fn call_on_anim_event(
        &mut self,
        sim: &SimWorld,
        tilemap: &MultiLayerTileMap,
        stable_id: u32,
        event: &AnimFrameEvent,
        cmds: &mut CommandBuffer,
    ) -> EngineResult<ScriptStepMetrics>;

    fn call_on_hit(
        &mut self,
        sim: &SimWorld,
        tilemap: &MultiLayerTileMap,
        attacker_id: u32,
        target_id: u32,
        damage_tag: &str,
        cmds: &mut CommandBuffer,
    ) -> EngineResult<ScriptStepMetrics>;

    fn call_on_interact(
        &mut self,
        sim: &SimWorld,
        tilemap: &MultiLayerTileMap,
        actor_id: u32,
        target_id: u32,
        cmds: &mut CommandBuffer,
    ) -> EngineResult<ScriptStepMetrics>;

    fn call_on_ui_intent(
        &mut self,
        sim: &SimWorld,
        tilemap: &MultiLayerTileMap,
        intent: &UiIntent,
        cmds: &mut CommandBuffer,
    ) -> EngineResult<ScriptStepMetrics>;

    fn last_error(&self) -> Option<&ScriptErrorInfo>;
    fn watchdog_limit_ms(&self) -> u64;
}

pub fn parse_facing_str(raw: &str) -> Facing8 {
    match raw.to_ascii_lowercase().as_str() {
        "north" | "n" | "up" => Facing8::North,
        "northeast" | "ne" => Facing8::NorthEast,
        "east" | "e" | "right" => Facing8::East,
        "southeast" | "se" => Facing8::SouthEast,
        "south" | "s" | "down" => Facing8::South,
        "southwest" | "sw" => Facing8::SouthWest,
        "west" | "w" | "left" => Facing8::West,
        "northwest" | "nw" => Facing8::NorthWest,
        _ => Facing8::South,
    }
}

pub fn facing_to_str(facing: Facing8) -> &'static str {
    match facing {
        Facing8::North => "north",
        Facing8::NorthEast => "northeast",
        Facing8::East => "east",
        Facing8::SouthEast => "southeast",
        Facing8::South => "south",
        Facing8::SouthWest => "southwest",
        Facing8::West => "west",
        Facing8::NorthWest => "northwest",
    }
}

pub fn parse_time_of_day(raw: &str) -> Option<TimeOfDay> {
    match raw.to_ascii_lowercase().as_str() {
        "day" => Some(TimeOfDay::Day),
        "dusk" => Some(TimeOfDay::Dusk),
        "night" => Some(TimeOfDay::Night),
        _ => None,
    }
}
