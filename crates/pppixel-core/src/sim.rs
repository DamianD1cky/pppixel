use std::collections::BTreeMap;

use glam::Vec2;
use serde::{Deserialize, Serialize};
use slotmap::{new_key_type, SecondaryMap, SlotMap};

use crate::anim::{AnimFsmState, Facing8};
use crate::asset::{AssetId, Collider2D};
use crate::error::EngineResult;
use crate::field::{FieldKernel25D, FieldKernelKind};
use crate::project::sha256_hex;
use crate::scene::{BodyKind, SceneDocument};
use crate::spatial::WorldPos25D;
use crate::tilemap::TileRuntimeDelta;
use crate::water::{WaterRipple, MAX_ACTIVE_RIPPLES};

new_key_type! {
    pub struct EntityId;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeterministicRng {
    pub state: u64,
}

impl DeterministicRng {
    pub fn new(seed: u64) -> Self {
        Self {
            state: seed ^ 0x9E37_79B9_7F4A_7C15,
        }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn next_f32(&mut self) -> f32 {
        let bits = (self.next_u64() >> 40) as u32;
        (bits as f32) / ((1u32 << 24) as f32)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum BlackboardValue {
    Bool(bool),
    Int(i64),
    Float(f32),
    Str(String),
    Vec2([f32; 2]),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SimEntity {
    pub stable_id: u32,
    pub name: String,
    pub asset_key: String,
    #[serde(skip)]
    pub asset_id: Option<AssetId>,
    pub pos: WorldPos25D,
    pub vel: [f32; 2],
    pub facing: Facing8,
    pub body_kind: BodyKind,
    pub collider: Collider2D,
    pub is_player: bool,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActiveHitbox {
    pub shape: Collider2D,
    pub offset: [f32; 2],
    pub damage_tag: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CombatState {
    pub hp: i32,
    pub max_hp: i32,
    pub invuln: bool,
    pub stun_frames: u16,
    pub active_hitbox: Option<ActiveHitbox>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputAction {
    PrimaryAttack,
    SecondaryAttack,
    Dodge,
    Interact,
    OpenMenu,
    UiConfirm,
    UiCancel,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionMap {
    pub key_bindings: BTreeMap<String, InputAction>,
    pub gamepad_bindings: BTreeMap<String, InputAction>,
    pub stick_deadzone_milli: u16,
}

impl Default for ActionMap {
    fn default() -> Self {
        let mut key_bindings = BTreeMap::new();
        key_bindings.insert("MouseLeft".to_string(), InputAction::PrimaryAttack);
        key_bindings.insert("Space".to_string(), InputAction::Dodge);
        key_bindings.insert("KeyE".to_string(), InputAction::Interact);
        key_bindings.insert("KeyI".to_string(), InputAction::OpenMenu);
        key_bindings.insert("Escape".to_string(), InputAction::OpenMenu);
        key_bindings.insert("Enter".to_string(), InputAction::UiConfirm);

        let mut gamepad_bindings = BTreeMap::new();
        gamepad_bindings.insert("South".to_string(), InputAction::PrimaryAttack);
        gamepad_bindings.insert("East".to_string(), InputAction::Dodge);
        gamepad_bindings.insert("West".to_string(), InputAction::Interact);
        gamepad_bindings.insert("Start".to_string(), InputAction::OpenMenu);

        Self {
            key_bindings,
            gamepad_bindings,
            stick_deadzone_milli: 180,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiIntent {
    pub kind: String,
    pub payload: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct InputFrame {
    pub move_vec: [f32; 2],
    #[serde(default)]
    pub aim_dir: Option<[f32; 2]>,
    pub aim_world: Option<[f32; 2]>,
    pub mouse_phys: Option<[f32; 2]>,
    pub pressed: Vec<InputAction>,
    pub held: Vec<InputAction>,
    pub ui_intents: Vec<UiIntent>,
}

/// Deterministic simulation world. All cross-frame ARPG state lives here (Stateless Luau contract).
#[derive(Debug, Clone)]
pub struct SimWorld {
    pub sim_frame: u64,
    pub rng: DeterministicRng,
    pub camera_pos: Vec2,
    pub entities: SlotMap<EntityId, SimEntity>,
    pub stable_index: BTreeMap<u32, EntityId>,
    pub anim_states: SecondaryMap<EntityId, AnimFsmState>,
    pub combat_states: SecondaryMap<EntityId, CombatState>,
    pub tile_runtime: TileRuntimeDelta,
    pub active_ripples: Vec<WaterRipple>,
    pub field_kernels: Vec<FieldKernel25D>,
    pub hitstop_frames: u16,
    pub blackboard: BTreeMap<String, BlackboardValue>,
    pub entity_props: SecondaryMap<EntityId, BTreeMap<String, BlackboardValue>>,
}

impl SimWorld {
    pub fn new(seed: u64) -> Self {
        Self {
            sim_frame: 0,
            rng: DeterministicRng::new(seed),
            camera_pos: Vec2::ZERO,
            entities: SlotMap::with_key(),
            stable_index: BTreeMap::new(),
            anim_states: SecondaryMap::new(),
            combat_states: SecondaryMap::new(),
            tile_runtime: TileRuntimeDelta::default(),
            active_ripples: Vec::new(),
            field_kernels: Vec::new(),
            hitstop_frames: 0,
            blackboard: BTreeMap::new(),
            entity_props: SecondaryMap::new(),
        }
    }

    pub fn from_scene(doc: &SceneDocument, seed: u64) -> Self {
        let mut sim = Self::new(seed);
        for (&placement_id, placement) in &doc.placements {
            let entity = SimEntity {
                stable_id: placement_id,
                name: placement.name.clone(),
                asset_key: placement.asset_key.clone(),
                asset_id: None,
                pos: placement.pos,
                vel: [0.0, 0.0],
                facing: placement.facing,
                body_kind: placement.body_kind,
                collider: placement.collider,
                is_player: placement.is_player,
                active: true,
            };
            let id = sim.spawn_entity(entity);
            if let Some(anim) = sim.anim_states.get_mut(id) {
                anim.anim_set_key = placement.anim_set_key.clone();
            }
            if placement.is_player {
                sim.camera_pos = placement.pos.xy();
            }
            sim.combat_states.insert(
                id,
                CombatState {
                    hp: 100,
                    max_hp: 100,
                    ..CombatState::default()
                },
            );
        }
        sim
    }

    pub fn spawn_entity(&mut self, entity: SimEntity) -> EntityId {
        let stable_id = entity.stable_id;
        let facing = entity.facing;
        if let Some(prev_id) = self.stable_index.remove(&stable_id) {
            self.entities.remove(prev_id);
            self.anim_states.remove(prev_id);
            self.combat_states.remove(prev_id);
            self.entity_props.remove(prev_id);
        }
        let id = self.entities.insert(entity);
        self.stable_index.insert(stable_id, id);
        let anim = AnimFsmState {
            facing,
            ..Default::default()
        };
        self.anim_states.insert(id, anim);
        self.entity_props.insert(id, BTreeMap::new());
        id
    }

    pub fn push_ripple(&mut self, ripple: WaterRipple) {
        if self.active_ripples.len() >= MAX_ACTIVE_RIPPLES {
            self.active_ripples.remove(0);
        }
        self.active_ripples.push(ripple);
    }

    pub fn bb_set(&mut self, key: impl Into<String>, val: BlackboardValue) {
        self.blackboard.insert(key.into(), val);
    }

    pub fn bb_get(&self, key: &str) -> Option<&BlackboardValue> {
        self.blackboard.get(key)
    }

    pub fn prop_set(&mut self, id: EntityId, key: impl Into<String>, val: BlackboardValue) {
        if let Some(map) = self.entity_props.get_mut(id) {
            map.insert(key.into(), val);
        }
    }

    pub fn prop_get(&self, id: EntityId, key: &str) -> Option<&BlackboardValue> {
        self.entity_props.get(id)?.get(key)
    }

    pub fn to_save_snapshot(&self) -> SimSaveSnapshot {
        let mut saved_entities = Vec::with_capacity(self.stable_index.len());
        for (&stable_id, &id) in &self.stable_index {
            if let Some(entity) = self.entities.get(id) {
                saved_entities.push(SavedEntityRecord {
                    stable_id,
                    entity: entity.clone(),
                    anim: self.anim_states.get(id).cloned().unwrap_or_default(),
                    combat: self.combat_states.get(id).cloned(),
                    props: self.entity_props.get(id).cloned().unwrap_or_default(),
                });
            }
        }
        SimSaveSnapshot {
            save_version: CURRENT_SAVE_VERSION,
            sim_frame: self.sim_frame,
            rng: self.rng.clone(),
            camera_pos: [self.camera_pos.x, self.camera_pos.y],
            hitstop_frames: self.hitstop_frames,
            tile_runtime: self.tile_runtime.clone(),
            active_ripples: self.active_ripples.clone(),
            field_kernels: self.field_kernels.clone(),
            blackboard: self.blackboard.clone(),
            entities: saved_entities,
        }
    }

    pub fn from_save_snapshot(snap: SimSaveSnapshot) -> Self {
        let mut sim = Self::new(0);
        sim.sim_frame = snap.sim_frame;
        sim.rng = snap.rng;
        sim.camera_pos = Vec2::new(snap.camera_pos[0], snap.camera_pos[1]);
        sim.hitstop_frames = snap.hitstop_frames;
        sim.tile_runtime = snap.tile_runtime;
        sim.active_ripples = if snap.active_ripples.len() > MAX_ACTIVE_RIPPLES {
            let start = snap.active_ripples.len() - MAX_ACTIVE_RIPPLES;
            snap.active_ripples[start..].to_vec()
        } else {
            snap.active_ripples
        };
        sim.field_kernels = snap.field_kernels;
        sim.blackboard = snap.blackboard;
        for mut rec in snap.entities {
            rec.entity.asset_id = None;
            rec.entity.stable_id = rec.stable_id;
            if let Some(prev_id) = sim.stable_index.remove(&rec.stable_id) {
                sim.entities.remove(prev_id);
                sim.anim_states.remove(prev_id);
                sim.combat_states.remove(prev_id);
                sim.entity_props.remove(prev_id);
            }
            let id = sim.entities.insert(rec.entity);
            sim.stable_index.insert(rec.stable_id, id);
            sim.anim_states.insert(id, rec.anim);
            if let Some(combat) = rec.combat {
                sim.combat_states.insert(id, combat);
            }
            sim.entity_props.insert(id, rec.props);
        }
        sim
    }

    /// Computes a full canonical SHA-256 over all deterministic simulation state.
    /// Quantizes floats via canonical bits (normalizing `-0.0` to `+0.0`) so identical states hash identically.
    pub fn compute_state_hash(&self) -> String {
        let mut buf = Vec::with_capacity(2048);
        buf.extend_from_slice(&self.sim_frame.to_le_bytes());
        buf.extend_from_slice(&self.rng.state.to_le_bytes());
        push_f32(&mut buf, self.camera_pos.x);
        push_f32(&mut buf, self.camera_pos.y);
        buf.extend_from_slice(&self.hitstop_frames.to_le_bytes());

        // Entities in deterministic `stable_id` order.
        buf.extend_from_slice(&(self.stable_index.len() as u32).to_le_bytes());
        for (&stable_id, &id) in &self.stable_index {
            buf.extend_from_slice(&stable_id.to_le_bytes());
            if let Some(ent) = self.entities.get(id) {
                push_str(&mut buf, &ent.name);
                push_str(&mut buf, &ent.asset_key);
                push_f32(&mut buf, ent.pos.x);
                push_f32(&mut buf, ent.pos.y);
                push_f32(&mut buf, ent.pos.z);
                push_f32(&mut buf, ent.vel[0]);
                push_f32(&mut buf, ent.vel[1]);
                buf.push(ent.facing as u8);
                buf.push(ent.body_kind as u8);
                push_collider(&mut buf, ent.collider);
                buf.push(ent.is_player as u8);
                buf.push(ent.active as u8);
            }
            if let Some(anim) = self.anim_states.get(id) {
                if let Some(key) = &anim.anim_set_key {
                    buf.push(1);
                    push_str(&mut buf, key);
                } else {
                    buf.push(0);
                }
                push_str(&mut buf, &anim.clip);
                buf.push(anim.facing as u8);
                buf.extend_from_slice(&(anim.frame_index as u32).to_le_bytes());
                buf.extend_from_slice(&anim.elapsed_ms.to_le_bytes());
                buf.push(anim.finished as u8);
                buf.push(anim.entry_events_pending as u8);
                buf.push(anim.hit_flash_frames);
                buf.extend_from_slice(&anim.speed_percent.to_le_bytes());
            }
            if let Some(combat) = self.combat_states.get(id) {
                buf.push(1);
                buf.extend_from_slice(&combat.hp.to_le_bytes());
                buf.extend_from_slice(&combat.max_hp.to_le_bytes());
                buf.push(combat.invuln as u8);
                buf.extend_from_slice(&combat.stun_frames.to_le_bytes());
                if let Some(hb) = &combat.active_hitbox {
                    buf.push(1);
                    push_collider(&mut buf, hb.shape);
                    push_f32(&mut buf, hb.offset[0]);
                    push_f32(&mut buf, hb.offset[1]);
                    push_str(&mut buf, &hb.damage_tag);
                } else {
                    buf.push(0);
                }
            } else {
                buf.push(0);
            }
            if let Some(props) = self.entity_props.get(id) {
                push_bb_map(&mut buf, props);
            }
        }

        // TileMap runtime deltas.
        buf.extend_from_slice(&(self.tile_runtime.blocked_overrides.len() as u32).to_le_bytes());
        for (&(tx, ty), &blocked) in &self.tile_runtime.blocked_overrides {
            buf.extend_from_slice(&tx.to_le_bytes());
            buf.extend_from_slice(&ty.to_le_bytes());
            buf.push(blocked as u8);
        }
        buf.extend_from_slice(&(self.tile_runtime.wetness_u8.len() as u32).to_le_bytes());
        for (&(tx, ty), &wet) in &self.tile_runtime.wetness_u8 {
            buf.extend_from_slice(&tx.to_le_bytes());
            buf.extend_from_slice(&ty.to_le_bytes());
            buf.push(wet);
        }

        // Ripples, field kernels & blackboard.
        buf.extend_from_slice(&(self.active_ripples.len() as u32).to_le_bytes());
        for r in &self.active_ripples {
            push_f32(&mut buf, r.origin_xy[0]);
            push_f32(&mut buf, r.origin_xy[1]);
            push_f32(&mut buf, r.birth_time);
            push_f32(&mut buf, r.amplitude);
            push_f32(&mut buf, r.wavelength);
            push_f32(&mut buf, r.speed);
        }
        buf.extend_from_slice(&(self.field_kernels.len() as u32).to_le_bytes());
        for k in &self.field_kernels {
            buf.push(match k.kind {
                FieldKernelKind::DirectionalPush => 0,
                FieldKernelKind::WakeVortex => 1,
                FieldKernelKind::RadialImpulse => 2,
                FieldKernelKind::TurbulenceZone => 3,
            });
            push_f32(&mut buf, k.pos_xy[0]);
            push_f32(&mut buf, k.pos_xy[1]);
            push_f32(&mut buf, k.dir_xy[0]);
            push_f32(&mut buf, k.dir_xy[1]);
            push_f32(&mut buf, k.radius);
            push_f32(&mut buf, k.strength);
            push_f32(&mut buf, k.birth_time);
            push_f32(&mut buf, k.lifetime);
        }
        push_bb_map(&mut buf, &self.blackboard);

        sha256_hex(&buf)
    }
}

pub const CURRENT_SAVE_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedEntityRecord {
    pub stable_id: u32,
    pub entity: SimEntity,
    pub anim: AnimFsmState,
    pub combat: Option<CombatState>,
    pub props: BTreeMap<String, BlackboardValue>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimSaveSnapshot {
    pub save_version: u32,
    pub sim_frame: u64,
    pub rng: DeterministicRng,
    pub camera_pos: [f32; 2],
    pub hitstop_frames: u16,
    pub tile_runtime: TileRuntimeDelta,
    pub active_ripples: Vec<WaterRipple>,
    pub field_kernels: Vec<FieldKernel25D>,
    pub blackboard: BTreeMap<String, BlackboardValue>,
    pub entities: Vec<SavedEntityRecord>,
}

impl SimSaveSnapshot {
    pub fn to_json_string(&self) -> EngineResult<String> {
        Ok(serde_json::to_string(self)?)
    }

    pub fn from_json_str(raw: &str) -> EngineResult<Self> {
        #[derive(Deserialize)]
        struct SaveVersionProbe {
            save_version: u32,
        }
        let probe: SaveVersionProbe = serde_json::from_str(raw)?;
        if probe.save_version != CURRENT_SAVE_VERSION {
            return Err(crate::error::EngineError::UnsupportedSchemaVersion {
                found: probe.save_version,
                expected: CURRENT_SAVE_VERSION,
            });
        }
        let snap: Self = serde_json::from_str(raw)?;
        Ok(snap)
    }
}

fn push_collider(buf: &mut Vec<u8>, collider: Collider2D) {
    match collider {
        Collider2D::None => buf.push(0),
        Collider2D::Circle { radius } => {
            buf.push(1);
            push_f32(buf, radius);
        }
        Collider2D::Aabb { half_extents } => {
            buf.push(2);
            push_f32(buf, half_extents[0]);
            push_f32(buf, half_extents[1]);
        }
    }
}

#[inline]
fn push_f32(buf: &mut Vec<u8>, value: f32) {
    let clean = if value == 0.0 { 0.0f32 } else { value };
    buf.extend_from_slice(&clean.to_bits().to_le_bytes());
}

#[inline]
fn push_str(buf: &mut Vec<u8>, text: &str) {
    buf.extend_from_slice(&(text.len() as u32).to_le_bytes());
    buf.extend_from_slice(text.as_bytes());
}

fn push_bb_map(buf: &mut Vec<u8>, map: &BTreeMap<String, BlackboardValue>) {
    buf.extend_from_slice(&(map.len() as u32).to_le_bytes());
    for (k, v) in map {
        push_str(buf, k);
        match v {
            BlackboardValue::Bool(b) => {
                buf.push(1);
                buf.push(*b as u8);
            }
            BlackboardValue::Int(i) => {
                buf.push(2);
                buf.extend_from_slice(&i.to_le_bytes());
            }
            BlackboardValue::Float(f) => {
                buf.push(3);
                push_f32(buf, *f);
            }
            BlackboardValue::Str(s) => {
                buf.push(4);
                push_str(buf, s);
            }
            BlackboardValue::Vec2(v2) => {
                buf.push(5);
                push_f32(buf, v2[0]);
                push_f32(buf, v2[1]);
            }
        }
    }
}
