use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

use crate::tilemap::{MultiLayerTileMap, TileRuntimeDelta};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OpenNode {
    f_cost: u32,
    g_cost: u32,
    tx: i32,
    ty: i32,
}

impl Ord for OpenNode {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .f_cost
            .cmp(&self.f_cost)
            .then_with(|| other.g_cost.cmp(&self.g_cost))
            .then_with(|| self.ty.cmp(&other.ty))
            .then_with(|| self.tx.cmp(&other.tx))
    }
}

impl PartialOrd for OpenNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[inline]
fn octile_heuristic(ax: i32, ay: i32, bx: i32, by: i32) -> u32 {
    let dx = ax.abs_diff(bx);
    let dy = ay.abs_diff(by);
    let diag = dx.min(dy);
    let straight = dx.max(dy) - diag;
    diag.saturating_mul(141)
        .saturating_add(straight.saturating_mul(100))
}

/// Deterministic 8-way corner-cutting-free A* using data-driven `MultiLayerTileMap` move costs,
/// elevation step limit (`max_step_z`), runtime deltas, and dynamic obstacles.
pub fn find_path_25d(
    tilemap: &MultiLayerTileMap,
    start: (i32, i32),
    goal: (i32, i32),
    max_step_z: f32,
    delta: Option<&TileRuntimeDelta>,
    dynamic_obstacles: Option<&BTreeSet<(i32, i32)>>,
    max_expansions: usize,
) -> Option<Vec<(i32, i32)>> {
    if !tilemap.in_bounds(start.0, start.1) {
        return None;
    }
    if start == goal {
        tilemap.move_cost(start.0, start.1, delta, dynamic_obstacles)?;
        return Some(vec![start]);
    }
    tilemap.move_cost(goal.0, goal.1, delta, dynamic_obstacles)?;

    let mut open = BinaryHeap::new();
    let mut g_score: BTreeMap<(i32, i32), u32> = BTreeMap::new();
    let mut came_from: BTreeMap<(i32, i32), (i32, i32)> = BTreeMap::new();

    g_score.insert(start, 0);
    open.push(OpenNode {
        f_cost: octile_heuristic(start.0, start.1, goal.0, goal.1),
        g_cost: 0,
        tx: start.0,
        ty: start.1,
    });

    const DIRS: [(i32, i32, u32); 8] = [
        (1, 0, 100),
        (-1, 0, 100),
        (0, 1, 100),
        (0, -1, 100),
        (1, 1, 141),
        (-1, 1, 141),
        (1, -1, 141),
        (-1, -1, 141),
    ];

    let mut expansions = 0usize;
    while let Some(cur) = open.pop() {
        let cur_pos = (cur.tx, cur.ty);
        if cur_pos == goal {
            let mut path = vec![goal];
            let mut node = goal;
            while let Some(&prev) = came_from.get(&node) {
                path.push(prev);
                node = prev;
            }
            path.reverse();
            return Some(path);
        }
        if let Some(&best_g) = g_score.get(&cur_pos) {
            if cur.g_cost > best_g {
                continue;
            }
        }
        expansions += 1;
        if expansions > max_expansions.max(1) {
            return None;
        }

        let cur_z = tilemap.get_elevation(cur.tx, cur.ty);
        for &(dx, dy, base_mult) in &DIRS {
            let (Some(nx), Some(ny)) = (cur.tx.checked_add(dx), cur.ty.checked_add(dy)) else {
                continue;
            };
            let Some(tile_cost) = tilemap.move_cost(nx, ny, delta, dynamic_obstacles) else {
                continue;
            };
            let next_z = tilemap.get_elevation(nx, ny);
            if (next_z - cur_z).abs() > max_step_z {
                continue;
            }
            // Prevent diagonal corner cutting across blocked or cliff-separated orthogonal neighbors.
            if dx != 0 && dy != 0 {
                if tilemap
                    .move_cost(nx, cur.ty, delta, dynamic_obstacles)
                    .is_none()
                    || tilemap
                        .move_cost(cur.tx, ny, delta, dynamic_obstacles)
                        .is_none()
                {
                    continue;
                }
                let flank_x_z = tilemap.get_elevation(nx, cur.ty);
                let flank_y_z = tilemap.get_elevation(cur.tx, ny);
                if (flank_x_z - cur_z).abs() > max_step_z
                    || (flank_x_z - next_z).abs() > max_step_z
                    || (flank_y_z - cur_z).abs() > max_step_z
                    || (flank_y_z - next_z).abs() > max_step_z
                {
                    continue;
                }
            }
            let step_cost = (base_mult * tile_cost as u32) / 100;
            let tentative_g = cur.g_cost.saturating_add(step_cost.max(1));
            if g_score.get(&(nx, ny)).is_none_or(|&old| tentative_g < old) {
                g_score.insert((nx, ny), tentative_g);
                came_from.insert((nx, ny), cur_pos);
                let f_cost = tentative_g.saturating_add(octile_heuristic(nx, ny, goal.0, goal.1));
                open.push(OpenNode {
                    f_cost,
                    g_cost: tentative_g,
                    tx: nx,
                    ty: ny,
                });
            }
        }
    }
    None
}
