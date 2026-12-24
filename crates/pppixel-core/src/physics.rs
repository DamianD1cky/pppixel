use std::collections::{BTreeMap, BTreeSet};
use glam::{EulerRot, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::{Entity, TileMap, WorldTransform};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NoisePulse {
    pub pos: [f32; 3],
    pub max_radius: f32,
    pub age: f32,
    pub duration: f32,
    pub color: [f32; 3],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Zone {
    pub id: String,
    pub name: String,
    /// Generic engine zone kinds: "trigger" | "spawn" | "area"
    pub kind: String,
    pub min_x: f32,
    pub min_z: f32,
    pub max_x: f32,
    pub max_z: f32,
    pub y: f32,
    pub color: [f32; 3],
    #[serde(default)]
    pub event_name: String,
    #[serde(default = "default_zone_active")]
    pub active: bool,
    #[serde(default)]
    pub meta_json: String,
}

fn default_zone_active() -> bool {
    true
}

fn default_occlusion_color() -> [f32; 3] {
    [0.24, 0.30, 0.38]
}

/// Generic occlusion hide volume (replaces hardcoded roof_reveal).
/// When the active focus point enters [min, max] in XZ, this volume hides its shell
/// and any tagged interior cover volumes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OcclusionHideVolume {
    pub id: String,
    pub name: String,
    pub min: [f32; 3],
    pub max: [f32; 3],
    #[serde(default = "default_occlusion_color")]
    pub color: [f32; 3],
    #[serde(default)]
    pub target_tags: Vec<String>,
    #[serde(default = "default_zone_active")]
    pub active: bool,
}

impl OcclusionHideVolume {
    pub fn contains_xz(&self, x: f32, z: f32) -> bool {
        let min_x = self.min[0].min(self.max[0]);
        let max_x = self.min[0].max(self.max[0]);
        let min_z = self.min[2].min(self.max[2]);
        let max_z = self.min[2].max(self.max[2]);
        x >= min_x + 0.1 && x <= max_x - 0.1 && z >= min_z + 0.1 && z <= max_z - 0.1
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataTable {
    pub id: String,
    pub name: String,
    pub columns: Vec<String>,
    pub rows_json: Vec<String>,
}

impl DataTable {
    pub fn default_tables() -> Vec<Self> {
        Vec::new()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventAction {
    pub kind: String,
    #[serde(default)]
    pub param: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventRule {
    pub id: String,
    pub name: String,
    #[serde(default = "default_zone_active")]
    pub enabled: bool,
    #[serde(default)]
    pub once: bool,
    pub trigger_kind: String,
    #[serde(default)]
    pub trigger_param: String,
    #[serde(default)]
    pub actions: Vec<EventAction>,
}

impl EventRule {
    pub fn default_rules(_template: &str) -> Vec<Self> {
        Vec::new()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RaycastHit {
    pub hit: bool,
    pub x: f32,
    pub z: f32,
    pub dist: f32,
    pub hit_wall: bool,
    pub entity_id: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhysicsSettings {
    #[serde(default = "default_zone_active")]
    pub enabled: bool,
    #[serde(default = "default_gravity")]
    pub gravity: f32,
    #[serde(default)]
    pub show_colliders: bool,
    #[serde(default = "default_substeps")]
    pub substeps: u32,
}

fn default_gravity() -> f32 {
    -18.0
}

fn default_substeps() -> u32 {
    2
}

impl Default for PhysicsSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            gravity: -18.0,
            show_colliders: false,
            substeps: 2,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollisionContact {
    pub entity_a: u32,
    pub entity_b: Option<u32>,
    pub hit_wall: bool,
    pub normal: [f32; 2],
    pub point: [f32; 2],
    pub impulse: f32,
    #[serde(default)]
    pub is_trigger: bool,
}

/// Resolves a single entity's world-space transform across its `parent_id` chain with cycle protection.
pub fn resolve_entity_world_transform(entities: &[Entity], entity_id: u32) -> Option<WorldTransform> {
    let mut chain: Vec<&Entity> = Vec::with_capacity(8);
    let mut visited: Vec<u32> = Vec::with_capacity(8);
    let mut cur_id = Some(entity_id);
    while let Some(id) = cur_id {
        if visited.contains(&id) || chain.len() >= 32 {
            break;
        }
        visited.push(id);
        let Some(ent) = entities.iter().find(|e| e.id == id) else {
            break;
        };
        chain.push(ent);
        cur_id = ent.parent_id;
    }
    if chain.is_empty() {
        return None;
    }
    let root = chain.last().unwrap();
    let mut pos = Vec3::from_array(root.pos);
    let mut rot = Quat::from_euler(
        EulerRot::YXZ,
        root.yaw_deg.to_radians(),
        root.pitch_deg.to_radians(),
        root.roll_deg.to_radians(),
    );
    let mut scale = root.scale.max(0.05);
    for ent in chain.iter().rev().skip(1) {
        let local_pos = Vec3::from_array(ent.pos) * scale;
        pos += rot * local_pos;
        let local_rot = Quat::from_euler(
            EulerRot::YXZ,
            ent.yaw_deg.to_radians(),
            ent.pitch_deg.to_radians(),
            ent.roll_deg.to_radians(),
        );
        rot = (rot * local_rot).normalize();
        scale = (scale * ent.scale).max(0.05);
    }
    let (yaw_r, pitch_r, roll_r) = rot.to_euler(EulerRot::YXZ);
    Some(WorldTransform {
        pos: pos.to_array(),
        yaw_deg: yaw_r.to_degrees(),
        pitch_deg: pitch_r.to_degrees(),
        roll_deg: roll_r.to_degrees(),
        scale,
    })
}

/// Deterministically resolves world transforms for every entity keyed by sorted entity ID.
pub fn resolve_all_entity_world_transforms(entities: &[Entity]) -> BTreeMap<u32, WorldTransform> {
    let mut out = BTreeMap::new();
    for ent in entities {
        if let Some(wt) = resolve_entity_world_transform(entities, ent.id) {
            out.insert(ent.id, wt);
        }
    }
    out
}

pub fn is_tile_blocking_move(tm: &TileMap, gx: i32, gy: i32) -> bool {
    match tm.index(gx, gy) {
        None => true,
        Some(idx) => {
            let t = tm.tiles[idx];
            t == 0 || t == 4 || t == 5 || t == 6
        }
    }
}

pub fn is_tile_blocking_sight(tm: &TileMap, gx: i32, gy: i32) -> bool {
    match tm.index(gx, gy) {
        None => true,
        Some(idx) => tm.tiles[idx] == 5,
    }
}

fn circle_hits_wall(tm: &TileMap, x: f32, z: f32, radius: f32) -> bool {
    let r = radius.clamp(0.1, 6.0);
    let min_x = (x - r).floor() as i32;
    let max_x = (x + r).floor() as i32;
    let min_z = (z - r).floor() as i32;
    let max_z = (z + r).floor() as i32;
    for gz in min_z..=max_z {
        for gx in min_x..=max_x {
            if !is_tile_blocking_move(tm, gx, gz) {
                continue;
            }
            let cx = x.clamp(gx as f32, (gx + 1) as f32);
            let cz = z.clamp(gz as f32, (gz + 1) as f32);
            let dx = x - cx;
            let dz = z - cz;
            if dx * dx + dz * dz < r * r {
                return true;
            }
        }
    }
    false
}

fn box_hits_wall(tm: &TileMap, x: f32, z: f32, hx: f32, hz: f32) -> bool {
    let ex = hx.clamp(0.1, 6.0);
    let ez = hz.clamp(0.1, 6.0);
    let min_x = (x - ex).floor() as i32;
    let max_x = (x + ex).floor() as i32;
    let min_z = (z - ez).floor() as i32;
    let max_z = (z + ez).floor() as i32;
    for gz in min_z..=max_z {
        for gx in min_x..=max_x {
            if !is_tile_blocking_move(tm, gx, gz) {
                continue;
            }
            let tx0 = gx as f32;
            let tx1 = (gx + 1) as f32;
            let tz0 = gz as f32;
            let tz1 = (gz + 1) as f32;
            if x + ex > tx0 && x - ex < tx1 && z + ez > tz0 && z - ez < tz1 {
                return true;
            }
        }
    }
    false
}

fn entity_hits_wall_at(tm: &TileMap, ent: &Entity, wt: WorldTransform, x: f32, z: f32) -> bool {
    if ent.collider_shape == "box" {
        let hx = ent.half_extents[0].max(0.1) * wt.scale;
        let hz = ent.half_extents[1].max(0.1) * wt.scale;
        let rad = wt.yaw_deg.to_radians();
        let c = rad.cos().abs();
        let s = rad.sin().abs();
        let bound_hx = hx * c + hz * s;
        let bound_hz = hx * s + hz * c;
        box_hits_wall(tm, x, z, bound_hx, bound_hz)
    } else {
        circle_hits_wall(tm, x, z, ent.radius * wt.scale)
    }
}

#[inline]
pub fn layers_can_collide(a: &Entity, b: &Entity) -> bool {
    (a.layer & b.mask) != 0 && (b.layer & a.mask) != 0
}

fn entity_aabb_world(ent: &Entity, wt: WorldTransform) -> (f32, f32, f32, f32) {
    if ent.collider_shape == "box" {
        let hx = ent.half_extents[0].max(0.1) * wt.scale;
        let hz = ent.half_extents[1].max(0.1) * wt.scale;
        let rad = wt.yaw_deg.to_radians();
        let c = rad.cos().abs();
        let s = rad.sin().abs();
        let bhx = hx * c + hz * s;
        let bhz = hx * s + hz * c;
        (wt.pos[0] - bhx, wt.pos[2] - bhz, wt.pos[0] + bhx, wt.pos[2] + bhz)
    } else {
        let r = ent.radius.max(0.1) * wt.scale;
        (wt.pos[0] - r, wt.pos[2] - r, wt.pos[0] + r, wt.pos[2] + r)
    }
}

/// Deterministic Spatial Hash Grid broadphase using BTreeMap for cross-run determinism.
pub struct SpatialHashGrid {
    inv_cell: f32,
    cells: BTreeMap<(i32, i32), Vec<usize>>,
}

impl SpatialHashGrid {
    pub fn new(cell_size: f32) -> Self {
        Self {
            inv_cell: 1.0 / cell_size.max(0.5),
            cells: BTreeMap::new(),
        }
    }

    pub fn insert(&mut self, idx: usize, min_x: f32, min_z: f32, max_x: f32, max_z: f32) {
        let cx0 = (min_x * self.inv_cell).floor() as i32;
        let cx1 = (max_x * self.inv_cell).floor() as i32;
        let cz0 = (min_z * self.inv_cell).floor() as i32;
        let cz1 = (max_z * self.inv_cell).floor() as i32;
        for cz in cz0..=cz1 {
            for cx in cx0..=cx1 {
                self.cells.entry((cx, cz)).or_default().push(idx);
            }
        }
    }

    pub fn collect_candidate_pairs(&self, entities: &[Entity]) -> Vec<(usize, usize)> {
        let mut seen = BTreeSet::new();
        let mut pairs = Vec::new();
        for bucket in self.cells.values() {
            let n = bucket.len();
            if n < 2 {
                continue;
            }
            for a in 0..n {
                for b in (a + 1)..n {
                    let ia = bucket[a];
                    let ib = bucket[b];
                    let (first, second) = if entities[ia].id <= entities[ib].id {
                        (ia, ib)
                    } else {
                        (ib, ia)
                    };
                    if seen.insert((entities[first].id, entities[second].id)) {
                        pairs.push((first, second));
                    }
                }
            }
        }
        pairs.sort_unstable_by_key(|&(i, j)| (entities[i].id, entities[j].id));
        pairs
    }
}

/// Computes narrowphase penetration `(nx, nz, depth, contact_x, contact_z)` pointing from A -> B
/// using resolved world-space transforms (including `parent_id` chains).
fn compute_entity_overlap_world(
    a: &Entity,
    wt_a: WorldTransform,
    b: &Entity,
    wt_b: WorldTransform,
) -> Option<([f32; 2], f32, [f32; 2])> {
    let a_box = a.collider_shape == "box";
    let b_box = b.collider_shape == "box";
    let ax = wt_a.pos[0];
    let az = wt_a.pos[2];
    let bx = wt_b.pos[0];
    let bz = wt_b.pos[2];

    if !a_box && !b_box {
        let ra = a.radius.max(0.1) * wt_a.scale;
        let rb = b.radius.max(0.1) * wt_b.scale;
        let dx = bx - ax;
        let dz = bz - az;
        let dist2 = dx * dx + dz * dz;
        let sum = ra + rb;
        if dist2 >= sum * sum {
            return None;
        }
        let dist = dist2.sqrt();
        let (nx, nz) = if dist > 1e-4 { (dx / dist, dz / dist) } else { (1.0, 0.0) };
        let depth = sum - dist;
        return Some(([nx, nz], depth, [ax + nx * ra, az + nz * ra]));
    }

    if a_box && b_box {
        let ahx = a.half_extents[0].max(0.1) * wt_a.scale;
        let ahz = a.half_extents[1].max(0.1) * wt_a.scale;
        let bhx = b.half_extents[0].max(0.1) * wt_b.scale;
        let bhz = b.half_extents[1].max(0.1) * wt_b.scale;
        if wt_a.yaw_deg.abs() < 0.01 && wt_b.yaw_deg.abs() < 0.01 {
            let dx = bx - ax;
            let dz = bz - az;
            let ox = (ahx + bhx) - dx.abs();
            let oz = (ahz + bhz) - dz.abs();
            if ox <= 0.0 || oz <= 0.0 {
                return None;
            }
            if ox < oz {
                let nx = if dx >= 0.0 { 1.0 } else { -1.0 };
                return Some(([nx, 0.0], ox, [ax + nx * ahx, (az + bz) * 0.5]));
            } else {
                let nz = if dz >= 0.0 { 1.0 } else { -1.0 };
                return Some(([0.0, nz], oz, [(ax + bx) * 0.5, az + nz * ahz]));
            }
        }
        let ar = wt_a.yaw_deg.to_radians();
        let br = wt_b.yaw_deg.to_radians();
        let a_axes = [[ar.cos(), ar.sin()], [-ar.sin(), ar.cos()]];
        let b_axes = [[br.cos(), br.sin()], [-br.sin(), br.cos()]];
        let d = [bx - ax, bz - az];
        let mut best_overlap = f32::MAX;
        let mut best_axis = [1.0f32, 0.0f32];
        for axis in [a_axes[0], a_axes[1], b_axes[0], b_axes[1]] {
            let proj_a = ahx * (a_axes[0][0] * axis[0] + a_axes[0][1] * axis[1]).abs()
                + ahz * (a_axes[1][0] * axis[0] + a_axes[1][1] * axis[1]).abs();
            let proj_b = bhx * (b_axes[0][0] * axis[0] + b_axes[0][1] * axis[1]).abs()
                + bhz * (b_axes[1][0] * axis[0] + b_axes[1][1] * axis[1]).abs();
            let dist = d[0] * axis[0] + d[1] * axis[1];
            let overlap = (proj_a + proj_b) - dist.abs();
            if overlap <= 0.0 {
                return None;
            }
            if overlap < best_overlap {
                best_overlap = overlap;
                let sign = if dist >= 0.0 { 1.0 } else { -1.0 };
                best_axis = [axis[0] * sign, axis[1] * sign];
            }
        }
        return Some((best_axis, best_overlap, [(ax + bx) * 0.5, (az + bz) * 0.5]));
    }

    let (cx, cz, cr, rx, rz, rhx, rhz, ryaw, flip) = if !a_box {
        (
            ax,
            az,
            a.radius.max(0.1) * wt_a.scale,
            bx,
            bz,
            b.half_extents[0].max(0.1) * wt_b.scale,
            b.half_extents[1].max(0.1) * wt_b.scale,
            wt_b.yaw_deg.to_radians(),
            1.0,
        )
    } else {
        (
            bx,
            bz,
            b.radius.max(0.1) * wt_b.scale,
            ax,
            az,
            a.half_extents[0].max(0.1) * wt_a.scale,
            a.half_extents[1].max(0.1) * wt_a.scale,
            wt_a.yaw_deg.to_radians(),
            -1.0,
        )
    };
    let cos_r = ryaw.cos();
    let sin_r = ryaw.sin();
    let rel_x = cx - rx;
    let rel_z = cz - rz;
    let local_x = rel_x * cos_r + rel_z * sin_r;
    let local_z = -rel_x * sin_r + rel_z * cos_r;
    let clamped_lx = local_x.clamp(-rhx, rhx);
    let clamped_lz = local_z.clamp(-rhz, rhz);
    let ldx = clamped_lx - local_x;
    let ldz = clamped_lz - local_z;
    let dist2 = ldx * ldx + ldz * ldz;
    if dist2 >= cr * cr {
        return None;
    }
    let (lnx, lnz, depth) = if dist2 > 1e-6 {
        let d = dist2.sqrt();
        (ldx / d, ldz / d, cr - d)
    } else {
        let pen_x = rhx - local_x.abs();
        let pen_z = rhz - local_z.abs();
        if pen_x < pen_z {
            let s = if local_x >= 0.0 { -1.0 } else { 1.0 };
            (s, 0.0, cr + pen_x)
        } else {
            let s = if local_z >= 0.0 { -1.0 } else { 1.0 };
            (0.0, s, cr + pen_z)
        }
    };
    let wnx = lnx * cos_r - lnz * sin_r;
    let wnz = lnx * sin_r + lnz * cos_r;
    let wpx = rx + clamped_lx * cos_r - clamped_lz * sin_r;
    let wpz = rz + clamped_lx * sin_r + clamped_lz * cos_r;
    Some(([wnx * flip, wnz * flip], depth, [wpx, wpz]))
}

fn apply_world_delta_to_entity(
    tm: &TileMap,
    entities: &mut [Entity],
    xforms: &mut BTreeMap<u32, WorldTransform>,
    idx: usize,
    dx: f32,
    dz: f32,
) {
    let ent_id = entities[idx].id;
    let wt = xforms
        .get(&ent_id)
        .copied()
        .unwrap_or_else(|| WorldTransform::from_entity(&entities[idx]));
    let mut applied_dx = 0.0f32;
    let mut applied_dz = 0.0f32;
    let try_x = wt.pos[0] + dx;
    if !entity_hits_wall_at(tm, &entities[idx], wt, try_x, wt.pos[2]) {
        applied_dx = dx;
    }
    let try_z = wt.pos[2] + dz;
    if !entity_hits_wall_at(tm, &entities[idx], wt, wt.pos[0] + applied_dx, try_z) {
        applied_dz = dz;
    }
    if applied_dx.abs() <= 1e-7 && applied_dz.abs() <= 1e-7 {
        return;
    }
    if let Some(pid) = entities[idx].parent_id {
        if let Some(pw) = xforms.get(&pid).copied() {
            let inv_s = 1.0 / pw.scale.max(0.05);
            let rad = (-pw.yaw_deg).to_radians();
            let c = rad.cos();
            let s = rad.sin();
            entities[idx].pos[0] += (applied_dx * c + applied_dz * s) * inv_s;
            entities[idx].pos[2] += (-applied_dx * s + applied_dz * c) * inv_s;
        }
    } else {
        entities[idx].pos[0] += applied_dx;
        entities[idx].pos[2] += applied_dz;
    }
    if let Some(entry) = xforms.get_mut(&ent_id) {
        entry.pos[0] += applied_dx;
        entry.pos[2] += applied_dz;
    }
}

pub fn resolve_entity_overlaps(
    tm: &TileMap,
    entities: &mut [Entity],
    contacts: &mut Vec<CollisionContact>,
) {
    const MAX_CONTACTS: usize = 1024;
    let mut xforms = resolve_all_entity_world_transforms(entities);
    let mut sorted_indices: Vec<usize> = (0..entities.len()).collect();
    sorted_indices.sort_unstable_by_key(|&idx| entities[idx].id);

    let mut grid = SpatialHashGrid::new(2.0);
    for &idx in &sorted_indices {
        let ent = &entities[idx];
        if (!ent.solid && !ent.is_trigger) || !ent.active {
            continue;
        }
        let wt = xforms
            .get(&ent.id)
            .copied()
            .unwrap_or_else(|| WorldTransform::from_entity(ent));
        let (min_x, min_z, max_x, max_z) = entity_aabb_world(ent, wt);
        grid.insert(idx, min_x, min_z, max_x, max_z);
    }

    for (i, j) in grid.collect_candidate_pairs(entities) {
        if !layers_can_collide(&entities[i], &entities[j]) {
            continue;
        }
        let trigger_pair = entities[i].is_trigger || entities[j].is_trigger;
        let a_dyn = entities[i].body_type == "dynamic" && entities[i].parent_id.is_none();
        let b_dyn = entities[j].body_type == "dynamic" && entities[j].parent_id.is_none();
        if !trigger_pair && !a_dyn && !b_dyn {
            continue;
        }
        let wt_a = xforms
            .get(&entities[i].id)
            .copied()
            .unwrap_or_else(|| WorldTransform::from_entity(&entities[i]));
        let wt_b = xforms
            .get(&entities[j].id)
            .copied()
            .unwrap_or_else(|| WorldTransform::from_entity(&entities[j]));
        let Some(([nx, nz], depth, pt)) =
            compute_entity_overlap_world(&entities[i], wt_a, &entities[j], wt_b)
        else {
            continue;
        };
        if trigger_pair {
            if contacts.len() < MAX_CONTACTS {
                contacts.push(CollisionContact {
                    entity_a: entities[i].id,
                    entity_b: Some(entities[j].id),
                    hit_wall: false,
                    normal: [nx, nz],
                    point: pt,
                    impulse: 0.0,
                    is_trigger: true,
                });
            }
            continue;
        }
        let inv_a = if a_dyn { 1.0 / entities[i].mass.max(0.1) } else { 0.0 };
        let inv_b = if b_dyn { 1.0 / entities[j].mass.max(0.1) } else { 0.0 };
        let inv_sum = inv_a + inv_b;
        if inv_sum <= 1e-6 {
            continue;
        }
        let sep_a = depth * (inv_a / inv_sum);
        let sep_b = depth * (inv_b / inv_sum);

        if sep_a > 0.0 {
            apply_world_delta_to_entity(tm, entities, &mut xforms, i, -nx * sep_a, -nz * sep_a);
        }
        if sep_b > 0.0 {
            apply_world_delta_to_entity(tm, entities, &mut xforms, j, nx * sep_b, nz * sep_b);
        }

        let rvx = entities[j].vel[0] - entities[i].vel[0];
        let rvz = entities[j].vel[2] - entities[i].vel[2];
        let vel_along_normal = rvx * nx + rvz * nz;
        let mut j_imp = 0.0;
        if vel_along_normal < 0.0 {
            let e = entities[i]
                .restitution
                .min(entities[j].restitution)
                .clamp(0.0, 0.95);
            j_imp = -(1.0 + e) * vel_along_normal / inv_sum;
            if a_dyn {
                entities[i].vel[0] -= j_imp * inv_a * nx;
                entities[i].vel[2] -= j_imp * inv_a * nz;
            }
            if b_dyn {
                entities[j].vel[0] += j_imp * inv_b * nx;
                entities[j].vel[2] += j_imp * inv_b * nz;
            }
        }

        if contacts.len() < MAX_CONTACTS {
            contacts.push(CollisionContact {
                entity_a: entities[i].id,
                entity_b: Some(entities[j].id),
                hit_wall: false,
                normal: [nx, nz],
                point: pt,
                impulse: j_imp.abs(),
                is_trigger: false,
            });
        }
    }
}

/// Steps deterministic 2.5D rigidbody dynamics sorted by entity ID with swept CCD anti-tunneling
/// and `parent_id`-propagated entity separation.
pub fn step_physics(
    tm: &TileMap,
    settings: &PhysicsSettings,
    entities: &mut [Entity],
    dt: f32,
) -> Vec<CollisionContact> {
    const MAX_CONTACTS: usize = 1024;
    let mut contacts = Vec::new();
    if !settings.enabled || dt <= 1e-6 {
        return contacts;
    }
    let substeps = settings.substeps.clamp(1, 6);
    let sub_dt = dt / (substeps as f32);

    let mut sorted_indices: Vec<usize> = (0..entities.len()).collect();
    sorted_indices.sort_unstable_by_key(|&idx| entities[idx].id);

    for _ in 0..substeps {
        let xforms = resolve_all_entity_world_transforms(entities);
        for &idx in &sorted_indices {
            let ent = &mut entities[idx];
            if !ent.active {
                continue;
            }
            if ent.parent_id.is_some() {
                continue;
            }
            if ent.body_type == "kinematic" {
                ent.pos[0] += ent.vel[0] * sub_dt;
                ent.pos[1] += ent.vel[1] * sub_dt;
                ent.pos[2] += ent.vel[2] * sub_dt;
                continue;
            }
            if ent.body_type != "dynamic" {
                continue;
            }
            let wt = xforms
                .get(&ent.id)
                .copied()
                .unwrap_or_else(|| WorldTransform::from_entity(ent));
            ent.vel[1] += settings.gravity * ent.gravity_scale * sub_dt;
            let total_dx = ent.vel[0] * sub_dt;
            let total_dz = ent.vel[2] * sub_dt;
            let dist = (total_dx * total_dx + total_dz * total_dz).sqrt();
            let ccd_steps = ((dist / 0.22).ceil() as usize).clamp(1, 16);
            let step_dx = total_dx / (ccd_steps as f32);
            let step_dz = total_dz / (ccd_steps as f32);

            let mut hit_x = false;
            let mut hit_z = false;
            for _ in 0..ccd_steps {
                if step_dx.abs() > 1e-6 && !hit_x {
                    let try_x = ent.pos[0] + step_dx;
                    if !entity_hits_wall_at(tm, ent, wt, try_x, ent.pos[2]) {
                        ent.pos[0] = try_x;
                    } else {
                        hit_x = true;
                        ent.vel[0] = -ent.vel[0] * ent.restitution.clamp(0.0, 0.9);
                    }
                }
                if step_dz.abs() > 1e-6 && !hit_z {
                    let try_z = ent.pos[2] + step_dz;
                    if !entity_hits_wall_at(tm, ent, wt, ent.pos[0], try_z) {
                        ent.pos[2] = try_z;
                    } else {
                        hit_z = true;
                        ent.vel[2] = -ent.vel[2] * ent.restitution.clamp(0.0, 0.9);
                    }
                }
                if hit_x && hit_z {
                    break;
                }
            }
            if (hit_x || hit_z) && contacts.len() < MAX_CONTACTS {
                let nx = if hit_x {
                    if total_dx > 0.0 { -1.0 } else { 1.0 }
                } else {
                    0.0
                };
                let nz = if hit_z {
                    if total_dz > 0.0 { -1.0 } else { 1.0 }
                } else {
                    0.0
                };
                contacts.push(CollisionContact {
                    entity_a: ent.id,
                    entity_b: None,
                    hit_wall: true,
                    normal: [nx, nz],
                    point: [ent.pos[0], ent.pos[2]],
                    impulse: (total_dx.abs() + total_dz.abs()) / sub_dt.max(1e-4),
                    is_trigger: false,
                });
            }

            let ground = tm.get_height_world(ent.pos[0], ent.pos[2]);
            ent.pos[1] += ent.vel[1] * sub_dt;
            if ent.pos[1] <= ground + 0.001 {
                ent.pos[1] = ground;
                if ent.vel[1] < -1.8 && ent.restitution > 0.15 {
                    ent.vel[1] = -ent.vel[1] * ent.restitution.clamp(0.0, 0.85);
                    ent.grounded = false;
                } else {
                    ent.vel[1] = 0.0;
                    ent.grounded = true;
                }
            } else {
                ent.grounded = false;
            }

            let damp = (-ent.friction.clamp(0.0, 30.0) * sub_dt).exp();
            ent.vel[0] *= damp;
            ent.vel[2] *= damp;
            if ent.vel[0].abs() < 1e-3 {
                ent.vel[0] = 0.0;
            }
            if ent.vel[2].abs() < 1e-3 {
                ent.vel[2] = 0.0;
            }
        }

        resolve_entity_overlaps(tm, entities, &mut contacts);
    }
    contacts
}

/// Moves a circular body with axis-separated wall sliding so characters never snag on corners.
pub fn move_with_collision(tm: &TileMap, x: f32, z: f32, dx: f32, dz: f32, radius: f32) -> [f32; 2] {
    let dist = (dx * dx + dz * dz).sqrt();
    let steps = ((dist / 0.22).ceil() as usize).clamp(1, 16);
    let sdx = dx / (steps as f32);
    let sdz = dz / (steps as f32);
    let mut nx = x;
    let mut nz = z;
    for _ in 0..steps {
        let try_x = nx + sdx;
        if !circle_hits_wall(tm, try_x, nz, radius) {
            nx = try_x;
        }
        let try_z = nz + sdz;
        if !circle_hits_wall(tm, nx, try_z, radius) {
            nz = try_z;
        }
    }
    [nx, nz]
}

/// Fast 2D line-of-sight check across wall tiles (tile == 5).
pub fn has_line_of_sight(tm: &TileMap, ax: f32, az: f32, bx: f32, bz: f32) -> bool {
    let dx = bx - ax;
    let dz = bz - az;
    let dist = (dx * dx + dz * dz).sqrt();
    if dist < 0.2 {
        return true;
    }
    let steps = (dist * 5.0).ceil().clamp(4.0, 128.0) as i32;
    for i in 1..steps {
        let t = (i as f32) / (steps as f32);
        if t > 0.96 {
            break;
        }
        let px = ax + dx * t;
        let pz = az + dz * t;
        if is_tile_blocking_sight(tm, px.floor() as i32, pz.floor() as i32) {
            return false;
        }
    }
    true
}

/// Exact 2D grid DDA + world-transform entity raycast against walls and solid entities.
pub fn raycast_world(
    tm: &TileMap,
    entities: &[Entity],
    ox: f32,
    oz: f32,
    dir_x: f32,
    dir_z: f32,
    max_dist: f32,
    ignore_entity_id: Option<u32>,
) -> RaycastHit {
    let len = (dir_x * dir_x + dir_z * dir_z).sqrt();
    if len < 1e-5 {
        return RaycastHit {
            hit: false,
            x: ox,
            z: oz,
            dist: 0.0,
            hit_wall: false,
            entity_id: None,
        };
    }
    let dx = dir_x / len;
    let dz = dir_z / len;
    let max_d = max_dist.clamp(0.5, 256.0);

    let mut best_dist = max_d;
    let mut hit_wall = false;
    let mut gx = ox.floor() as i32;
    let mut gz = oz.floor() as i32;
    let step_x = if dx > 0.0 { 1 } else if dx < 0.0 { -1 } else { 0 };
    let step_z = if dz > 0.0 { 1 } else if dz < 0.0 { -1 } else { 0 };
    let t_delta_x = if dx.abs() > 1e-6 { (1.0 / dx).abs() } else { f32::INFINITY };
    let t_delta_z = if dz.abs() > 1e-6 { (1.0 / dz).abs() } else { f32::INFINITY };
    let mut t_max_x = if dx > 0.0 {
        ((gx + 1) as f32 - ox) * t_delta_x
    } else if dx < 0.0 {
        (ox - gx as f32) * t_delta_x
    } else {
        f32::INFINITY
    };
    let mut t_max_z = if dz > 0.0 {
        ((gz + 1) as f32 - oz) * t_delta_z
    } else if dz < 0.0 {
        (oz - gz as f32) * t_delta_z
    } else {
        f32::INFINITY
    };
    for _ in 0..512 {
        let cur_t = if t_max_x < t_max_z {
            let t = t_max_x;
            t_max_x += t_delta_x;
            gx += step_x;
            t
        } else {
            let t = t_max_z;
            t_max_z += t_delta_z;
            gz += step_z;
            t
        };
        if cur_t > max_d {
            break;
        }
        if is_tile_blocking_sight(tm, gx, gz) {
            best_dist = cur_t.max(0.05);
            hit_wall = true;
            break;
        }
    }

    let xforms = resolve_all_entity_world_transforms(entities);
    let mut sorted_indices: Vec<usize> = (0..entities.len()).collect();
    sorted_indices.sort_unstable_by_key(|&idx| entities[idx].id);

    let mut hit_entity: Option<u32> = None;
    for idx in sorted_indices {
        let ent = &entities[idx];
        if Some(ent.id) == ignore_entity_id || !ent.solid || ent.is_trigger || !ent.active {
            continue;
        }
        let wt = xforms
            .get(&ent.id)
            .copied()
            .unwrap_or_else(|| WorldTransform::from_entity(ent));
        if ent.collider_shape == "box" {
            let hx = ent.half_extents[0].max(0.15) * wt.scale;
            let hz = ent.half_extents[1].max(0.15) * wt.scale;
            let rad = wt.yaw_deg.to_radians();
            let cos_r = rad.cos();
            let sin_r = rad.sin();
            let rox = ox - wt.pos[0];
            let roz = oz - wt.pos[2];
            let lox = rox * cos_r + roz * sin_r;
            let loz = -rox * sin_r + roz * cos_r;
            let ldx = dx * cos_r + dz * sin_r;
            let ldz = -dx * sin_r + dz * cos_r;
            let (tx1, tx2) = if ldx.abs() > 1e-6 {
                let a = (-hx - lox) / ldx;
                let b = (hx - lox) / ldx;
                (a.min(b), a.max(b))
            } else if lox >= -hx && lox <= hx {
                (-1e6, 1e6)
            } else {
                continue;
            };
            let (tz1, tz2) = if ldz.abs() > 1e-6 {
                let a = (-hz - loz) / ldz;
                let b = (hz - loz) / ldz;
                (a.min(b), a.max(b))
            } else if loz >= -hz && loz <= hz {
                (-1e6, 1e6)
            } else {
                continue;
            };
            let t_enter = tx1.max(tz1);
            let t_exit = tx2.min(tz2);
            if t_exit >= t_enter.max(0.0) {
                let hit_d = t_enter.max(0.05);
                if hit_d < best_dist {
                    best_dist = hit_d;
                    hit_entity = Some(ent.id);
                    hit_wall = false;
                }
            }
            continue;
        }
        let r = ent.radius.max(0.28) * wt.scale;
        let ex = wt.pos[0] - ox;
        let ez = wt.pos[2] - oz;
        let proj = ex * dx + ez * dz;
        if proj < 0.0 || proj > best_dist {
            continue;
        }
        let perp2 = ex * ex + ez * ez - proj * proj;
        if perp2 <= r * r {
            let hit_d = (proj - (r * r - perp2).max(0.0).sqrt()).max(0.05);
            if hit_d < best_dist {
                best_dist = hit_d;
                hit_entity = Some(ent.id);
                hit_wall = false;
            }
        }
    }

    RaycastHit {
        hit: hit_wall || hit_entity.is_some(),
        x: ox + dx * best_dist,
        z: oz + dz * best_dist,
        dist: best_dist,
        hit_wall,
        entity_id: hit_entity,
    }
}
