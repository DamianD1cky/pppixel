use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use pppixel_core::{MaterialType, PaletteConfig, VoxelCell, VoxelModel};

/// Canonical face normal indices shared across CPU meshing, Pass 1 G-Buffer, and Pass 2 Resolve.
pub const NORMAL_POS_X: u8 = 0;
pub const NORMAL_NEG_X: u8 = 1;
pub const NORMAL_POS_Y: u8 = 2;
pub const NORMAL_NEG_Y: u8 = 3;
pub const NORMAL_POS_Z: u8 = 4;
pub const NORMAL_NEG_Z: u8 = 5;

pub const NORMAL_VECTORS: [[f32; 3]; 6] = [
    [1.0, 0.0, 0.0],
    [-1.0, 0.0, 0.0],
    [0.0, 1.0, 0.0],
    [0.0, -1.0, 0.0],
    [0.0, 0.0, 1.0],
    [0.0, 0.0, -1.0],
];

/// Compact GPU vertex for Greedy + Face-Atlas voxel meshes (24 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct VoxGreedyVertex {
    pub pos: [f32; 3],
    pub atlas_uv: [f32; 2],
    /// Bit layout:
    /// - bits 0..3:   `normal_idx` (0..=5)
    /// - bits 3..5:   `mat_type` (0=Matte, 1=Metal, 2=Glass, 3=Emissive)
    /// - bits 5..10:  `emissive_5b` (0..=31)
    /// - bits 10..26: `part_id` (u16)
    /// - bits 26..32: `flags` (bit 26 = layer_ground)
    pub packed_meta: u32,
}

impl VoxGreedyVertex {
    pub fn pack_meta(
        normal_idx: u8,
        mat_type: MaterialType,
        emissive_5b: u8,
        part_id: u16,
        layer_ground: bool,
    ) -> u32 {
        let n = (normal_idx as u32) & 0x07;
        let m = (mat_type.as_u8() as u32) & 0x03;
        let e = (emissive_5b.min(31) as u32) & 0x1F;
        let p = (part_id as u32) & 0xFFFF;
        let g = if layer_ground { 1u32 } else { 0u32 };
        n | (m << 3) | (e << 5) | (p << 10) | (g << 26)
    }
}

#[derive(Debug, Clone)]
pub struct GreedyQuad {
    pub normal_idx: u8,
    pub material: MaterialType,
    pub emissive_5b: u8,
    pub part_id: u16,
    /// Quad corners in local Y-up meters (CCW order from outside: p00, p10, p11, p01).
    pub corners: [[f32; 3]; 4],
    /// Width in voxels along local U axis.
    pub width_vox: u16,
    /// Height in voxels along local V axis.
    pub height_vox: u16,
    /// Per-voxel `(ramp_id, cavity_ao)` texels in row-major `[v * width_vox + u]` order.
    pub texels_rg: Vec<[u8; 2]>,
    /// Average sRGB color (0..=1) used for translucent glass pass fallback.
    pub avg_color: [f32; 3],
}

#[derive(Debug, Clone)]
pub struct GreedyMeshResult {
    pub opaque_quads: Vec<GreedyQuad>,
    pub glass_quads: Vec<GreedyQuad>,
    pub raw_exposed_faces: usize,
}

impl GreedyMeshResult {
    pub fn total_merged_quads(&self) -> usize {
        self.opaque_quads.len() + self.glass_quads.len()
    }

    pub fn reduction_ratio(&self) -> f32 {
        if self.raw_exposed_faces == 0 {
            return 0.0;
        }
        1.0 - (self.total_merged_quads() as f32 / self.raw_exposed_faces as f32)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct MergeKey {
    material: MaterialType,
    emissive_5b: u8,
    part_id: u16,
}

#[derive(Clone, Copy)]
struct FaceCellSample {
    key: MergeKey,
    ramp_id: u8,
    cavity_ao: u8,
    color: [u8; 3],
}

enum VoxelGrid<'a> {
    Dense {
        sx: usize,
        sy: usize,
        sz: usize,
        cells: Vec<Option<&'a VoxelCell>>,
    },
    Sparse {
        sx: i32,
        sy: i32,
        sz: i32,
        cells: HashMap<(u16, u16, u16), &'a VoxelCell>,
    },
}

impl<'a> VoxelGrid<'a> {
    fn from_model(model: &'a VoxelModel) -> Self {
        let sx = model.size[0] as usize;
        let sy = model.size[1] as usize;
        let sz = model.size[2] as usize;
        let total = sx.saturating_mul(sy).saturating_mul(sz);
        if total <= 2_097_152 {
            let mut cells = vec![None; total];
            for v in &model.voxels {
                if v.color[3] == 0 {
                    continue;
                }
                let (vx, vy, vz) = (v.x as usize, v.y as usize, v.z as usize);
                if vx < sx && vy < sy && vz < sz {
                    cells[vy * sz * sx + vz * sx + vx] = Some(v);
                }
            }
            Self::Dense { sx, sy, sz, cells }
        } else {
            let mut cells = HashMap::with_capacity(model.voxels.len());
            for v in &model.voxels {
                if v.color[3] == 0 {
                    continue;
                }
                if (v.x as usize) < sx && (v.y as usize) < sy && (v.z as usize) < sz {
                    cells.insert((v.x, v.y, v.z), v);
                }
            }
            Self::Sparse {
                sx: sx as i32,
                sy: sy as i32,
                sz: sz as i32,
                cells,
            }
        }
    }

    fn get(&self, x: i32, y: i32, z: i32) -> Option<&'a VoxelCell> {
        if x < 0 || y < 0 || z < 0 {
            return None;
        }
        match self {
            Self::Dense { sx, sy, sz, cells } => {
                let (ux, uy, uz) = (x as usize, y as usize, z as usize);
                if ux >= *sx || uy >= *sy || uz >= *sz {
                    return None;
                }
                cells[uy * (*sz) * (*sx) + uz * (*sx) + ux]
            }
            Self::Sparse { sx, sy, sz, cells } => {
                if x >= *sx || y >= *sy || z >= *sz {
                    return None;
                }
                cells.get(&(x as u16, y as u16, z as u16)).copied()
            }
        }
    }

    fn is_opaque_occluder(&self, x: i32, y: i32, z: i32) -> bool {
        match self.get(x, y, z) {
            Some(cell) => cell.color[3] > 0 && cell.material != MaterialType::Glass,
            None => false,
        }
    }
}

fn resolve_emissive_5b(cell: &VoxelCell) -> u8 {
    if cell.emissive > 0 {
        ((cell.emissive as u16 * 31 + 127) / 255).clamp(1, 31) as u8
    } else if cell.material == MaterialType::Emissive {
        28
    } else {
        0
    }
}

fn resolve_ramp_id(cell: &VoxelCell, palette: &PaletteConfig) -> u8 {
    if cell.ramp_id > 0 && palette.find_ramp(cell.ramp_id).is_some() {
        return cell.ramp_id;
    }
    let rgb = [cell.color[0], cell.color[1], cell.color[2]];
    palette
        .quantize_to_ramp(rgb, Some(cell.material))
        .or_else(|| palette.ramps.first().map(|r| r.id))
        .unwrap_or(1)
}

/// Computes per-voxel face Cavity AO (255 = completely open, lower = concave crease).
fn compute_face_cavity_ao(
    grid: &VoxelGrid<'_>,
    pos: [i32; 3],
    n_dir: [i32; 3],
    u_dir: [i32; 3],
    v_dir: [i32; 3],
) -> u8 {
    let base = [pos[0] + n_dir[0], pos[1] + n_dir[1], pos[2] + n_dir[2]];
    let mut occ = 0i32;
    for &(du, dv, weight) in &[
        (-1, 0, 40),
        (1, 0, 40),
        (0, -1, 40),
        (0, 1, 40),
        (-1, -1, 18),
        (1, -1, 18),
        (-1, 1, 18),
        (1, 1, 18),
    ] {
        let nx = base[0] + u_dir[0] * du + v_dir[0] * dv;
        let ny = base[1] + u_dir[1] * du + v_dir[1] * dv;
        let nz = base[2] + u_dir[2] * du + v_dir[2] * dv;
        if grid.is_opaque_occluder(nx, ny, nz) {
            occ += weight;
        }
    }
    (255 - occ).clamp(48, 255) as u8
}

struct FaceBasis {
    normal_idx: u8,
    n_axis: usize,
    u_axis: usize,
    v_axis: usize,
    n_sign: i32,
    u_sign: i32,
    v_sign: i32,
}

/// Face plane definitions whose `(u_dir × v_dir)` aligns with `+n_dir` so quads have CCW winding.
const FACE_BASES: [FaceBasis; 6] = [
    // +X: u = -Z, v = +Y => (-Z) × (+Y) = +X
    FaceBasis {
        normal_idx: NORMAL_POS_X,
        n_axis: 0,
        u_axis: 2,
        v_axis: 1,
        n_sign: 1,
        u_sign: -1,
        v_sign: 1,
    },
    // -X: u = +Z, v = +Y => (+Z) × (+Y) = -X
    FaceBasis {
        normal_idx: NORMAL_NEG_X,
        n_axis: 0,
        u_axis: 2,
        v_axis: 1,
        n_sign: -1,
        u_sign: 1,
        v_sign: 1,
    },
    // +Y: u = +X, v = -Z => (+X) × (-Z) = +Y
    FaceBasis {
        normal_idx: NORMAL_POS_Y,
        n_axis: 1,
        u_axis: 0,
        v_axis: 2,
        n_sign: 1,
        u_sign: 1,
        v_sign: -1,
    },
    // -Y: u = +X, v = +Z => (+X) × (+Z) = -Y
    FaceBasis {
        normal_idx: NORMAL_NEG_Y,
        n_axis: 1,
        u_axis: 0,
        v_axis: 2,
        n_sign: -1,
        u_sign: 1,
        v_sign: 1,
    },
    // +Z: u = +X, v = +Y => (+X) × (+Y) = +Z
    FaceBasis {
        normal_idx: NORMAL_POS_Z,
        n_axis: 2,
        u_axis: 0,
        v_axis: 1,
        n_sign: 1,
        u_sign: 1,
        v_sign: 1,
    },
    // -Z: u = -X, v = +Y => (-X) × (+Y) = -Z
    FaceBasis {
        normal_idx: NORMAL_NEG_Z,
        n_axis: 2,
        u_axis: 0,
        v_axis: 1,
        n_sign: -1,
        u_sign: -1,
        v_sign: 1,
    },
];

/// Builds a Greedy-merged face list for a Y-up `VoxelModel`.
/// Merges maximal coplanar rectangles sharing `(normal_idx, material, emissive_5b, part_id)`
/// while preserving per-voxel `(ramp_id, cavity_ao)` texels for the 2D Face-Atlas.
pub fn build_greedy_vox_mesh(
    model: &VoxelModel,
    palette: &PaletteConfig,
    voxel_world_size: f32,
) -> GreedyMeshResult {
    let dims = [
        model.size[0] as usize,
        model.size[1] as usize,
        model.size[2] as usize,
    ];
    if dims[0] == 0 || dims[1] == 0 || dims[2] == 0 || model.voxels.is_empty() {
        return GreedyMeshResult {
            opaque_quads: Vec::new(),
            glass_quads: Vec::new(),
            raw_exposed_faces: 0,
        };
    }

    let grid = VoxelGrid::from_model(model);
    let cell_size = voxel_world_size.max(1e-4);
    let pivot = model.pivot;

    let mut opaque_quads = Vec::new();
    let mut glass_quads = Vec::new();
    let mut raw_exposed_faces = 0usize;

    for basis in &FACE_BASES {
        let n_dim = dims[basis.n_axis];
        let u_dim = dims[basis.u_axis];
        let v_dim = dims[basis.v_axis];
        let mut n_dir = [0i32; 3];
        n_dir[basis.n_axis] = basis.n_sign;
        let mut u_dir = [0i32; 3];
        u_dir[basis.u_axis] = basis.u_sign;
        let mut v_dir = [0i32; 3];
        v_dir[basis.v_axis] = basis.v_sign;

        let mut mask: Vec<Option<FaceCellSample>> = vec![None; u_dim * v_dim];
        let mut visited: Vec<bool> = vec![false; u_dim * v_dim];

        for slice in 0..n_dim {
            mask.fill(None);
            visited.fill(false);
            let mut any_in_slice = false;

            for v in 0..v_dim {
                let v_coord = if basis.v_sign > 0 { v } else { v_dim - 1 - v };
                for u in 0..u_dim {
                    let u_coord = if basis.u_sign > 0 { u } else { u_dim - 1 - u };
                    let mut pos = [0i32; 3];
                    pos[basis.n_axis] = slice as i32;
                    pos[basis.u_axis] = u_coord as i32;
                    pos[basis.v_axis] = v_coord as i32;

                    let Some(cell) = grid.get(pos[0], pos[1], pos[2]) else {
                        continue;
                    };
                    let nb = [pos[0] + n_dir[0], pos[1] + n_dir[1], pos[2] + n_dir[2]];
                    let hidden = match grid.get(nb[0], nb[1], nb[2]) {
                        Some(other) if other.color[3] > 0 => {
                            if cell.material == MaterialType::Glass {
                                other.material == MaterialType::Glass
                            } else {
                                other.material != MaterialType::Glass
                            }
                        }
                        _ => false,
                    };
                    if hidden {
                        continue;
                    }

                    raw_exposed_faces += 1;
                    any_in_slice = true;
                    let sample = FaceCellSample {
                        key: MergeKey {
                            material: cell.material,
                            emissive_5b: resolve_emissive_5b(cell),
                            part_id: cell.part_id,
                        },
                        ramp_id: resolve_ramp_id(cell, palette),
                        cavity_ao: compute_face_cavity_ao(&grid, pos, n_dir, u_dir, v_dir),
                        color: [cell.color[0], cell.color[1], cell.color[2]],
                    };
                    mask[v * u_dim + u] = Some(sample);
                }
            }

            if !any_in_slice {
                continue;
            }

            for v in 0..v_dim {
                for u in 0..u_dim {
                    let start_idx = v * u_dim + u;
                    if visited[start_idx] {
                        continue;
                    }
                    let Some(first) = mask[start_idx] else {
                        continue;
                    };

                    // Expand width along +u
                    let mut w = 1usize;
                    while u + w < u_dim {
                        let idx = v * u_dim + (u + w);
                        if visited[idx] {
                            break;
                        }
                        match mask[idx] {
                            Some(s) if s.key == first.key => w += 1,
                            _ => break,
                        }
                    }

                    // Expand height along +v
                    let mut h = 1usize;
                    'grow_h: while v + h < v_dim {
                        for du in 0..w {
                            let idx = (v + h) * u_dim + (u + du);
                            if visited[idx] {
                                break 'grow_h;
                            }
                            match mask[idx] {
                                Some(s) if s.key == first.key => {}
                                _ => break 'grow_h,
                            }
                        }
                        h += 1;
                    }

                    let mut texels_rg = Vec::with_capacity(w * h);
                    let mut rgb_sum = [0.0f32; 3];
                    for dv in 0..h {
                        for du in 0..w {
                            let idx = (v + dv) * u_dim + (u + du);
                            visited[idx] = true;
                            let s = mask[idx].unwrap();
                            texels_rg.push([s.ramp_id, s.cavity_ao]);
                            rgb_sum[0] += s.color[0] as f32 / 255.0;
                            rgb_sum[1] += s.color[1] as f32 / 255.0;
                            rgb_sum[2] += s.color[2] as f32 / 255.0;
                        }
                    }
                    let inv_area = 1.0 / ((w * h) as f32);
                    let avg_color = [
                        rgb_sum[0] * inv_area,
                        rgb_sum[1] * inv_area,
                        rgb_sum[2] * inv_area,
                    ];

                    // Compute 4 CCW corners in voxel coordinates, then convert to local Y-up meters.
                    let n_plane = if basis.n_sign > 0 {
                        (slice + 1) as f32
                    } else {
                        slice as f32
                    };
                    let (u0, u1) = if basis.u_sign > 0 {
                        (u as f32, (u + w) as f32)
                    } else {
                        ((u_dim - u) as f32, (u_dim - (u + w)) as f32)
                    };
                    let (v0, v1) = if basis.v_sign > 0 {
                        (v as f32, (v + h) as f32)
                    } else {
                        ((v_dim - v) as f32, (v_dim - (v + h)) as f32)
                    };

                    let make_pt = |uc: f32, vc: f32| -> [f32; 3] {
                        let mut p = [0.0f32; 3];
                        p[basis.n_axis] = n_plane;
                        p[basis.u_axis] = uc;
                        p[basis.v_axis] = vc;
                        [
                            (p[0] - pivot[0]) * cell_size,
                            (p[1] - pivot[1]) * cell_size,
                            (p[2] - pivot[2]) * cell_size,
                        ]
                    };

                    let quad = GreedyQuad {
                        normal_idx: basis.normal_idx,
                        material: first.key.material,
                        emissive_5b: first.key.emissive_5b,
                        part_id: first.key.part_id,
                        corners: [
                            make_pt(u0, v0),
                            make_pt(u1, v0),
                            make_pt(u1, v1),
                            make_pt(u0, v1),
                        ],
                        width_vox: w as u16,
                        height_vox: h as u16,
                        texels_rg,
                        avg_color,
                    };

                    if quad.material == MaterialType::Glass {
                        glass_quads.push(quad);
                    } else {
                        opaque_quads.push(quad);
                    }
                }
            }
        }
    }

    GreedyMeshResult {
        opaque_quads,
        glass_quads,
        raw_exposed_faces,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    #[test]
    fn greedy_mesher_reduces_solid_cube_faces_by_over_95_percent() {
        let mut model = VoxelModel::new_empty(1, "Cube16", 16, 16, 16);
        for y in 0..16u16 {
            for z in 0..16u16 {
                for x in 0..16u16 {
                    // Mix two distinct colors so we prove multi-color Matte faces still merge via Face-Atlas!
                    let col = if (x + y + z) % 2 == 0 {
                        [230, 216, 189, 255]
                    } else {
                        [200, 95, 75, 255]
                    };
                    model.set_voxel(x, y, z, col);
                }
            }
        }
        let palette = PaletteConfig::default();
        let res = build_greedy_vox_mesh(&model, &palette, 1.0 / 32.0);
        assert_eq!(res.raw_exposed_faces, 16 * 16 * 6);
        assert_eq!(res.opaque_quads.len(), 6);
        assert!(res.reduction_ratio() > 0.99);

        // Verify CCW outward winding on all 6 faces
        for quad in &res.opaque_quads {
            let p0 = Vec3::from_array(quad.corners[0]);
            let p1 = Vec3::from_array(quad.corners[1]);
            let p2 = Vec3::from_array(quad.corners[2]);
            let computed_n = (p1 - p0).cross(p2 - p0).normalize();
            let expected_n = Vec3::from_array(NORMAL_VECTORS[quad.normal_idx as usize]);
            assert!(
                computed_n.dot(expected_n) > 0.99,
                "Face normal {} has wrong winding: computed={:?}, expected={:?}",
                quad.normal_idx,
                computed_n,
                expected_n
            );
        }
    }

    #[test]
    fn cavity_ao_darkens_concave_corners_compared_to_open_flat_faces() {
        // Build an L-shape: floor at y=0 (x=0..4, z=0..4) + wall at x=0 (y=1..4, z=0..4)
        let mut model = VoxelModel::new_empty(2, "LCorner", 4, 4, 4);
        for z in 0..4u16 {
            for x in 0..4u16 {
                model.set_voxel(x, 0, z, [180, 180, 180, 255]);
            }
            for y in 1..4u16 {
                model.set_voxel(0, y, z, [180, 180, 180, 255]);
            }
        }
        let palette = PaletteConfig::default();
        let res = build_greedy_vox_mesh(&model, &palette, 1.0 / 16.0);
        // Find the +Y floor quad at y=1 plane (adjacent to the wall at x=0)
        let floor_quad = res
            .opaque_quads
            .iter()
            .find(|q| q.normal_idx == NORMAL_POS_Y && q.width_vox == 3 && q.height_vox == 4)
            .expect("expected merged 3x4 floor quad");
        // u=0 is x=1 (adjacent to wall x=0) -> lower AO; u=2 is x=3 (open) -> AO = 255
        let corner_ao = floor_quad.texels_rg[0][1];
        let open_ao = floor_quad.texels_rg[2][1];
        assert!(
            corner_ao < open_ao,
            "expected concave corner AO ({corner_ao}) < open flat AO ({open_ao})"
        );
        assert_eq!(open_ao, 255);
    }
}
