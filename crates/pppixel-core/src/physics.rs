use std::collections::{BTreeMap, BTreeSet};

use glam::Vec2;

use crate::asset::{AssetRegistry, Collider2D, SubMesh25D};
use crate::sim::{EntityId, SimWorld};
use crate::spatial::ViewportTransform;
use crate::tilemap::{MultiLayerTileMap, TileRuntimeDelta};

/// Deterministic 2D spatial hash grid backed by `BTreeMap` for order-independent broad-phase queries.
#[derive(Debug, Clone)]
pub struct SpatialHashGrid2D {
    cell_size: f32,
    cells: BTreeMap<(i32, i32), Vec<(u32, EntityId)>>,
}

impl SpatialHashGrid2D {
    pub fn new(cell_size: f32) -> Self {
        Self {
            cell_size: cell_size.max(0.25),
            cells: BTreeMap::new(),
        }
    }

    pub fn clear(&mut self) {
        self.cells.clear();
    }

    #[inline]
    fn cell_coord(&self, v: f32) -> i32 {
        (v / self.cell_size).floor() as i32
    }

    pub fn insert_aabb(&mut self, stable_id: u32, id: EntityId, min_xy: Vec2, max_xy: Vec2) {
        let cx0 = self.cell_coord(min_xy.x);
        let cy0 = self.cell_coord(min_xy.y);
        let cx1 = self.cell_coord(max_xy.x);
        let cy1 = self.cell_coord(max_xy.y);
        for cy in cy0..=cy1 {
            for cx in cx0..=cx1 {
                self.cells.entry((cx, cy)).or_default().push((stable_id, id));
            }
        }
    }

    /// Queries all candidate entities overlapping `[min_xy, max_xy]`, deduplicated in `stable_id` order.
    pub fn query_aabb(&self, min_xy: Vec2, max_xy: Vec2) -> Vec<(u32, EntityId)> {
        let cx0 = self.cell_coord(min_xy.x);
        let cy0 = self.cell_coord(min_xy.y);
        let cx1 = self.cell_coord(max_xy.x);
        let cy1 = self.cell_coord(max_xy.y);
        let mut seen = BTreeMap::new();
        for cy in cy0..=cy1 {
            for cx in cx0..=cx1 {
                if let Some(bucket) = self.cells.get(&(cx, cy)) {
                    for &(stable_id, id) in bucket {
                        seen.insert(stable_id, id);
                    }
                }
            }
        }
        seen.into_iter().collect()
    }

    pub fn rebuild_from_world(
        &mut self,
        world: &SimWorld,
        assets: &AssetRegistry,
        ppu: f32,
    ) {
        self.clear();
        let inv_ppu = 1.0 / ppu.max(1.0);
        for (&stable_id, &id) in &world.stable_index {
            let Some(ent) = world.entities.get(id) else {
                continue;
            };
            if !ent.active {
                continue;
            }
            let half = match ent.collider {
                Collider2D::Circle { radius } => Vec2::splat(radius.max(0.25)),
                Collider2D::Aabb { half_extents } => Vec2::from_array(half_extents),
                Collider2D::None => Vec2::splat(0.5),
            };
            let resolved_asset = ent
                .asset_id
                .and_then(|aid| assets.assets.get(aid))
                .or_else(|| assets.get_by_key(&ent.asset_key).ok().map(|(_, a)| a));
            let (mut pad_left, mut pad_right, mut pad_up, mut pad_down) = (
                half.x.max(1.0),
                half.x.max(1.0),
                half.y.max(1.0),
                half.y.max(1.0),
            );
            if let Some(asset) = resolved_asset {
                for sub in std::iter::once(&asset.body).chain(asset.canopy.as_ref()) {
                    let left = sub.pivot_px[0].max(0.0) * inv_ppu;
                    let right = (sub.atlas_rect.width as f32 - sub.pivot_px[0]).max(0.0) * inv_ppu;
                    // Conservative oblique inverse scale (y_scale >= 0.5 -> <= 2x ground projection).
                    let up = (sub.pivot_px[1].max(0.0) * inv_ppu * 2.0)
                        + (ent.pos.z.max(0.0) + sub.height_scale.max(0.0)) * 2.0;
                    let down = ((sub.atlas_rect.height as f32 - sub.pivot_px[1]).max(0.0)
                        * inv_ppu
                        * 2.0)
                        + (-ent.pos.z).max(0.0) * 2.0;
                    pad_left = pad_left.max(left);
                    pad_right = pad_right.max(right);
                    pad_up = pad_up.max(up);
                    pad_down = pad_down.max(down);
                }
            } else {
                pad_up = pad_up.max(ent.pos.z.max(0.0) * 2.0 + 1.0);
                pad_down = pad_down.max((-ent.pos.z).max(0.0) * 2.0 + 1.0);
            }
            let center = ent.pos.xy();
            let min_xy = Vec2::new(center.x - pad_left, center.y - pad_up);
            let max_xy = Vec2::new(center.x + pad_right, center.y + pad_down);
            self.insert_aabb(stable_id, id, min_xy, max_xy);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickLayer {
    Body,
    Canopy,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PickHit25D {
    pub entity_id: EntityId,
    pub stable_id: u32,
    pub layer: PickLayer,
    pub world_height: f32,
    pub sort_depth: f32,
}

/// Zero-GPU-stall CPU 2.5D pixel-accurate ID picking using `SpatialHashGrid2D` + compressed `AlphaMask` + `height_u8`.
pub fn pick_entity_at_stage_px(
    stage_px: Vec2,
    viewport: &ViewportTransform,
    grid: &SpatialHashGrid2D,
    world: &SimWorld,
    assets: &AssetRegistry,
) -> Option<PickHit25D> {
    let ground_world = viewport.stage_px_to_world_at_z(stage_px, 0.0);
    let search_pad = Vec2::new(4.0, 6.0);
    let candidates = grid.query_aabb(
        ground_world.xy() - search_pad,
        ground_world.xy() + search_pad,
    );

    let mut best: Option<PickHit25D> = None;
    for (stable_id, entity_id) in candidates {
        let Some(ent) = world.entities.get(entity_id) else {
            continue;
        };
        if !ent.active {
            continue;
        }
        let asset = ent
            .asset_id
            .and_then(|aid| assets.assets.get(aid))
            .or_else(|| assets.get_by_key(&ent.asset_key).ok().map(|(_, a)| a));
        let Some(asset) = asset else {
            continue;
        };

        let anchor_stage = viewport.world_to_stage_px(ent.pos);
        let mut test_submesh = |sub: &SubMesh25D, layer: PickLayer| {
            let local_x = (stage_px.x - (anchor_stage.x - sub.pivot_px[0])).floor() as i32;
            let local_y = (stage_px.y - (anchor_stage.y - sub.pivot_px[1])).floor() as i32;
            if local_x < 0
                || local_y < 0
                || (local_x as u32) >= sub.atlas_rect.width
                || (local_y as u32) >= sub.atlas_rect.height
            {
                return;
            }
            let lx = local_x as u32;
            let ly = local_y as u32;
            if !sub.alpha_mask.is_opaque(lx, ly) {
                return;
            }
            let h_u8 = sub.sample_height_u8(lx, ly);
            let world_height = ent.pos.z + (h_u8 as f32 / 255.0) * sub.height_scale;
            // Higher screen-Y (closer to bottom/front) and higher world_height win.
            let layer_bias = if layer == PickLayer::Canopy { 0.05 } else { 0.0 };
            let sort_depth = ent.pos.y + world_height * 0.25 + layer_bias;
            let replace = match best {
                None => true,
                Some(prev) => {
                    sort_depth > prev.sort_depth + 1e-4
                        || ((sort_depth - prev.sort_depth).abs() <= 1e-4
                            && stable_id > prev.stable_id)
                }
            };
            if replace {
                best = Some(PickHit25D {
                    entity_id,
                    stable_id,
                    layer,
                    world_height,
                    sort_depth,
                });
            }
        };

        test_submesh(&asset.body, PickLayer::Body);
        if let Some(canopy) = &asset.canopy {
            test_submesh(canopy, PickLayer::Canopy);
        }
    }
    best
}

/// Circle vs Circle or Circle vs AABB overlap test for ARPG combat hitboxes & movement.
pub fn colliders_overlap(pos_a: Vec2, col_a: Collider2D, pos_b: Vec2, col_b: Collider2D) -> bool {
    match (col_a, col_b) {
        (Collider2D::None, _) | (_, Collider2D::None) => false,
        (Collider2D::Circle { radius: ra }, Collider2D::Circle { radius: rb }) => {
            pos_a.distance_squared(pos_b) <= (ra + rb).powi(2)
        }
        (Collider2D::Aabb { half_extents: ha }, Collider2D::Aabb { half_extents: hb }) => {
            (pos_a.x - pos_b.x).abs() <= ha[0] + hb[0] && (pos_a.y - pos_b.y).abs() <= ha[1] + hb[1]
        }
        (Collider2D::Circle { radius }, Collider2D::Aabb { half_extents }) => {
            circle_aabb_overlap(pos_a, radius, pos_b, Vec2::from_array(half_extents))
        }
        (Collider2D::Aabb { half_extents }, Collider2D::Circle { radius }) => {
            circle_aabb_overlap(pos_b, radius, pos_a, Vec2::from_array(half_extents))
        }
    }
}

fn circle_aabb_overlap(circle: Vec2, radius: f32, box_center: Vec2, half: Vec2) -> bool {
    let closest = Vec2::new(
        circle.x.clamp(box_center.x - half.x, box_center.x + half.x),
        circle.y.clamp(box_center.y - half.y, box_center.y + half.y),
    );
    circle.distance_squared(closest) <= radius * radius
}

/// Resolves a moving circle entity against blocked tiles in `MultiLayerTileMap`.
pub fn resolve_circle_against_tilemap(
    mut center: Vec2,
    radius: f32,
    tilemap: &MultiLayerTileMap,
    delta: Option<&TileRuntimeDelta>,
    dynamic_obstacles: Option<&BTreeSet<(i32, i32)>>,
) -> Vec2 {
    let ts = tilemap.tile_world_size;
    let min_t = tilemap.world_to_tile(center.x - radius, center.y - radius);
    let max_t = tilemap.world_to_tile(center.x + radius, center.y + radius);
    for ty in min_t.1..=max_t.1 {
        for tx in min_t.0..=max_t.0 {
            if tilemap.move_cost(tx, ty, delta, dynamic_obstacles).is_some() {
                continue;
            }
            let bmin = Vec2::new(tx as f32 * ts, ty as f32 * ts);
            let bmax = bmin + Vec2::splat(ts);
            let closest = Vec2::new(
                center.x.clamp(bmin.x, bmax.x),
                center.y.clamp(bmin.y, bmax.y),
            );
            let diff = center - closest;
            let dist_sq = diff.length_squared();
            if dist_sq < radius * radius {
                let dist = dist_sq.sqrt();
                if dist > 1e-5 {
                    center += (diff / dist) * (radius - dist);
                } else {
                    center.y += radius;
                }
            }
        }
    }
    center
}

/// Deterministic 2D grid DDA line-of-sight check against `MultiLayerTileMap::blocks_sight`.
pub fn has_line_of_sight(tilemap: &MultiLayerTileMap, from: Vec2, to: Vec2) -> bool {
    has_line_of_sight_with_runtime(tilemap, None, from, to)
}

/// Deterministic 2D grid DDA line-of-sight check honoring runtime `SetTileBlocked` overrides.
pub fn has_line_of_sight_with_runtime(
    tilemap: &MultiLayerTileMap,
    runtime: Option<&TileRuntimeDelta>,
    from: Vec2,
    to: Vec2,
) -> bool {
    let cell_blocks = |x: i32, y: i32| -> bool {
        if let Some(rt) = runtime {
            if let Some(&blocked) = rt.blocked_overrides.get(&(x, y)) {
                return blocked;
            }
        }
        tilemap.blocks_sight(x, y)
    };
    let s = tilemap.tile_world_size.max(0.01);
    let fx = from.x / s;
    let fy = from.y / s;
    let tx = to.x / s;
    let ty = to.y / s;

    let mut cx = fx.floor() as i32;
    let mut cy = fy.floor() as i32;
    let ex = tx.floor() as i32;
    let ey = ty.floor() as i32;

    if cell_blocks(cx, cy) {
        return false;
    }
    if cx == ex && cy == ey {
        return true;
    }

    let dx = tx - fx;
    let dy = ty - fy;
    let step_x = if dx > 0.0 { 1 } else if dx < 0.0 { -1 } else { 0 };
    let step_y = if dy > 0.0 { 1 } else if dy < 0.0 { -1 } else { 0 };

    let mut t_max_x = if step_x > 0 {
        ((cx + 1) as f32 - fx) / dx
    } else if step_x < 0 {
        (cx as f32 - fx) / dx
    } else {
        f32::INFINITY
    };
    let mut t_max_y = if step_y > 0 {
        ((cy + 1) as f32 - fy) / dy
    } else if step_y < 0 {
        (cy as f32 - fy) / dy
    } else {
        f32::INFINITY
    };
    let t_delta_x = if step_x != 0 { (1.0 / dx).abs() } else { f32::INFINITY };
    let t_delta_y = if step_y != 0 { (1.0 / dy).abs() } else { f32::INFINITY };

    let max_iters = (cx.abs_diff(ex) as usize)
        .saturating_add(cy.abs_diff(ey) as usize)
        .saturating_add(2);
    for _ in 0..max_iters {
        if (t_max_x - t_max_y).abs() <= 1e-6 {
            // Exact grid corner: reject if either orthogonal flanking cell blocks sight.
            if cell_blocks(cx + step_x, cy) || cell_blocks(cx, cy + step_y) {
                return false;
            }
            cx += step_x;
            cy += step_y;
            t_max_x += t_delta_x;
            t_max_y += t_delta_y;
        } else if t_max_x < t_max_y {
            cx += step_x;
            t_max_x += t_delta_x;
        } else {
            cy += step_y;
            t_max_y += t_delta_y;
        }
        if cell_blocks(cx, cy) {
            return false;
        }
        if cx == ex && cy == ey {
            return true;
        }
    }
    !cell_blocks(ex, ey)
}
