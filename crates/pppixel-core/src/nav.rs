use std::cmp::Ordering;
use std::collections::BinaryHeap;

use crate::TileMap;

#[derive(Copy, Clone, Eq, PartialEq)]
struct Node {
    f: i32,
    g: i32,
    idx: usize,
}

impl Ord for Node {
    fn cmp(&self, other: &Self) -> Ordering {
        other.f.cmp(&self.f).then_with(|| other.g.cmp(&self.g))
    }
}

impl PartialOrd for Node {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

pub fn is_walkable(tm: &TileMap, gx: i32, gy: i32) -> bool {
    if let Some(idx) = tm.index(gx, gy) {
        let t = tm.tiles[idx];
        // Walkable: stone(1), grass(2), wood(3), sand(7). Blocked: empty(0), water(4), wall(5), lava(6)
        matches!(t, 1 | 2 | 3 | 7)
    } else {
        false
    }
}

/// 2.5D A* pathfinder respecting water/lava/walls and elevation step delta <= max_step
pub fn find_path_25d(tm: &TileMap, start: [f32; 2], goal: [f32; 2], max_step: u8) -> Vec<[f32; 3]> {
    let sx = start[0].floor() as i32;
    let sy = start[1].floor() as i32;
    let gx = goal[0].floor() as i32;
    let gy = goal[1].floor() as i32;

    let (Some(start_idx), Some(goal_idx)) = (tm.index(sx, sy), tm.index(gx, gy)) else {
        return Vec::new();
    };
    if !is_walkable(tm, sx, sy) || !is_walkable(tm, gx, gy) {
        return Vec::new();
    }
    if start_idx == goal_idx {
        let y = tm.get_height_world(sx as f32 + 0.5, sy as f32 + 0.5);
        return vec![[sx as f32 + 0.5, y, sy as f32 + 0.5]];
    }

    let total = (tm.width * tm.height) as usize;
    let mut g_score = vec![i32::MAX; total];
    let mut came_from = vec![usize::MAX; total];
    let mut open = BinaryHeap::new();

    let heur = |ax: i32, ay: i32| ((ax - gx).abs() + (ay - gy).abs()) * 10;
    g_score[start_idx] = 0;
    open.push(Node { f: heur(sx, sy), g: 0, idx: start_idx });

    let dirs = [(1, 0, 10), (-1, 0, 10), (0, 1, 10), (0, -1, 10), (1, 1, 14), (-1, 1, 14), (1, -1, 14), (-1, -1, 14)];

    while let Some(cur) = open.pop() {
        if cur.idx == goal_idx {
            break;
        }
        if cur.g > g_score[cur.idx] {
            continue;
        }
        let cx = (cur.idx as u32 % tm.width) as i32;
        let cy = (cur.idx as u32 / tm.width) as i32;
        let ch = tm.heights[cur.idx];

        for (dx, dy, cost) in dirs {
            let nx = cx + dx;
            let ny = cy + dy;
            if !is_walkable(tm, nx, ny) {
                continue;
            }
            // Prevent diagonal corner cutting through blocked cells
            if dx != 0 && dy != 0 && (!is_walkable(tm, cx + dx, cy) || !is_walkable(tm, cx, cy + dy)) {
                continue;
            }
            let nidx = match tm.index(nx, ny) {
                Some(i) => i,
                None => continue,
            };
            let nh = tm.heights[nidx];
            if ch.abs_diff(nh) > max_step {
                continue;
            }
            let tentative = cur.g + cost + (ch.abs_diff(nh) as i32) * 4;
            if tentative < g_score[nidx] {
                came_from[nidx] = cur.idx;
                g_score[nidx] = tentative;
                open.push(Node { f: tentative + heur(nx, ny), g: tentative, idx: nidx });
            }
        }
    }

    if came_from[goal_idx] == usize::MAX {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut cur = goal_idx;
    while cur != usize::MAX {
        let px = (cur as u32 % tm.width) as f32 + 0.5;
        let pz = (cur as u32 / tm.width) as f32 + 0.5;
        let py = tm.get_height_world(px, pz);
        out.push([px, py, pz]);
        if cur == start_idx {
            break;
        }
        cur = came_from[cur];
    }
    out.reverse();
    out
}
