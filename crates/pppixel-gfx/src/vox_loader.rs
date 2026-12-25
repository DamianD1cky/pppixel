use std::collections::{HashMap, HashSet};
use std::path::Path;

use glam::{Vec2, Vec3};
use pppixel_core::{EngineError, EngineResult, ErrorStage};

use crate::mesh_3d::{CpuMesh3D, Vertex3D};

/// Sentinel texture layer stored in `Vertex3D.entity_mat[1] >> 8` telling `hd2d_gbuffer.wgsl`
/// to bypass the 2D material texture array and shade directly from per-vertex linear color * AO.
pub const MAT_LAYER_VERTEX_COLOR: u32 = 255;

const MAX_VOX_FILE_BYTES: usize = 64 * 1024 * 1024;
const MAX_TOTAL_VOXELS: usize = 2_000_000;
const MAX_DENSE_CELLS: usize = 48_000_000;

#[derive(Debug, Clone)]
pub struct VoxLoadOptions {
    /// World units per single voxel side (e.g. `0.04` -> 25 voxels = 1 world tile).
    pub voxel_size: f32,
    /// Strength of 4-neighbor per-vertex voxel ambient occlusion (`0.0..=0.85`).
    pub ao_strength: f32,
    /// Automatically mark luminous warm lantern/window palette colors as emissive when no `MATL` chunk marks them.
    pub detect_warm_emissive: bool,
    /// Packed G-Buffer entity id stamped onto every generated vertex.
    pub entity_id: u32,
    /// Style material table index (`0..=255`).
    pub mat_id: u32,
}

impl Default for VoxLoadOptions {
    fn default() -> Self {
        Self {
            voxel_size: 0.04,
            ao_strength: 0.44,
            detect_warm_emissive: true,
            entity_id: 0,
            mat_id: 2,
        }
    }
}

/// Pure-CPU structural & palette audit metrics for a parsed `VoxModel`.
#[derive(Debug, Clone)]
pub struct VoxAuditMetrics {
    pub voxel_dims: [usize; 3],
    pub voxel_count: usize,
    pub bounding_fill_ratio: f32,
    pub palette_colors_used: usize,
    pub emissive_voxel_count: usize,
    pub ground_contact_voxels: usize,
    pub ground_contact_ratio: f32,
    pub connected_components: usize,
    pub floating_components: usize,
    pub largest_component_ratio: f32,
    pub warnings: Vec<String>,
}

/// Flattened, Y-up right-handed dense voxel volume parsed from a MagicaVoxel `.vox` file.
#[derive(Debug, Clone)]
pub struct VoxModel {
    /// Dimensions `[sx, sy, sz]` in Y-up RH grid space (`x = East`, `y = Up`, `z = South`).
    pub size: [usize; 3],
    pub voxel_count: usize,
    /// Palette indexed `0..=255` (`0` is empty; `1..=255` are RGBA8 sRGB entries).
    pub palette: [[u8; 4]; 256],
    /// Explicit emissive strength (`0.0..=1.0`) parsed from `MATL` chunks.
    pub mat_emissive: [f32; 256],
    /// Flat grid indexed by `x + z * sx + y * sx * sz`. `0` = empty, `1..=255` = palette index.
    pub grid: Vec<u8>,
}

impl VoxModel {
    pub fn from_path(path: &Path) -> EngineResult<Self> {
        let bytes = std::fs::read(path).map_err(|source| EngineError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::from_bytes(&bytes)
    }

    pub fn from_bytes(bytes: &[u8]) -> EngineResult<Self> {
        if bytes.len() > MAX_VOX_FILE_BYTES {
            return Err(vox_err("VOX file exceeds 64 MiB limit"));
        }
        if bytes.len() < 20 {
            return Err(vox_err("VOX file truncated (< 20 bytes)"));
        }
        if &bytes[0..4] != b"VOX " {
            return Err(vox_err("invalid VOX magic header"));
        }
        let version = read_u32_le(bytes, 4)?;
        if version != 150 && version != 200 {
            return Err(vox_err(format!("unsupported VOX version {version}")));
        }
        if &bytes[8..12] != b"MAIN" {
            return Err(vox_err("missing VOX MAIN chunk"));
        }
        let main_content_size = read_u32_le(bytes, 12)? as usize;
        let main_children_size = read_u32_le(bytes, 16)? as usize;
        let end = 20usize
            .checked_add(main_content_size)
            .and_then(|v| v.checked_add(main_children_size))
            .ok_or_else(|| vox_err("VOX MAIN chunk overflow"))?;
        if end > bytes.len() {
            return Err(vox_err("VOX MAIN chunk bounds exceed file length"));
        }

        let mut parser = VoxChunkParser::default();
        parser.read_chunks(bytes, 20 + main_content_size, end)?;

        if parser.models.is_empty() {
            return Err(vox_err("VOX file contains no voxel models"));
        }

        let palette = parser.palette.unwrap_or_else(default_vox_palette);
        let flattened = flatten_scene(&parser.models, &parser.nodes)?;
        if flattened.is_empty() {
            return Err(vox_err("VOX scene graph produced zero voxels"));
        }

        // Convert MagicaVoxel Z-up RH `(vx, vy, vz)` -> pppixel Y-up RH `(gx = vx, gy = vz, gz = -vy)`.
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        let mut min_z = f32::INFINITY;
        let mut max_z = f32::NEG_INFINITY;

        for &(vx, vy, vz, _) in &flattened {
            let gx = vx;
            let gy = vz;
            let gz = -vy;
            min_x = min_x.min(gx);
            max_x = max_x.max(gx);
            min_y = min_y.min(gy);
            max_y = max_y.max(gy);
            min_z = min_z.min(gz);
            max_z = max_z.max(gz);
        }

        let sx = ((max_x - min_x).round() as usize) + 1;
        let sy = ((max_y - min_y).round() as usize) + 1;
        let sz = ((max_z - min_z).round() as usize) + 1;
        let total_cells = sx
            .checked_mul(sy)
            .and_then(|v| v.checked_mul(sz))
            .ok_or_else(|| vox_err("VOX grid dimensions overflow"))?;
        if total_cells > MAX_DENSE_CELLS {
            return Err(vox_err(format!(
                "VOX dense grid {sx}x{sy}x{sz} ({total_cells} cells) exceeds safety cap"
            )));
        }

        let mut grid = vec![0u8; total_cells];
        let mut voxel_count = 0usize;
        for &(vx, vy, vz, color_idx) in &flattened {
            if color_idx == 0 {
                continue;
            }
            let ix = ((vx - min_x).round() as isize).clamp(0, (sx - 1) as isize) as usize;
            let iy = ((vz - min_y).round() as isize).clamp(0, (sy - 1) as isize) as usize;
            let iz = ((-vy - min_z).round() as isize).clamp(0, (sz - 1) as isize) as usize;
            let idx = ix + iz * sx + iy * sx * sz;
            if grid[idx] == 0 {
                voxel_count += 1;
            }
            grid[idx] = color_idx;
        }

        Ok(Self {
            size: [sx, sy, sz],
            voxel_count,
            palette,
            mat_emissive: parser.mat_emissive,
            grid,
        })
    }

    #[inline]
    pub fn get(&self, x: isize, y: isize, z: isize) -> u8 {
        if x < 0
            || y < 0
            || z < 0
            || (x as usize) >= self.size[0]
            || (y as usize) >= self.size[1]
            || (z as usize) >= self.size[2]
        {
            return 0;
        }
        let sx = self.size[0];
        let sz = self.size[2];
        self.grid[(x as usize) + (z as usize) * sx + (y as usize) * sx * sz]
    }

    /// Runs a deterministic structural, grounding, connected-component, and palette audit.
    pub fn audit(&self, detect_warm_emissive: bool) -> VoxAuditMetrics {
        let [sx, sy, sz] = self.size;
        let total_cells = sx.saturating_mul(sy).saturating_mul(sz).max(1);
        let footprint = sx.saturating_mul(sz).max(1);

        let mut emissive_slot = [false; 256];
        for slot in 1..256 {
            let [r, g, b, _] = self.palette[slot];
            let explicit = self.mat_emissive[slot] > 0.05;
            let heuristic = detect_warm_emissive && detect_warm_emissive_strength(r, g, b) > 0.05;
            emissive_slot[slot] = explicit || heuristic;
        }

        let mut used_slots = [false; 256];
        let mut emissive_voxel_count = 0usize;
        let mut ground_contact_voxels = 0usize;
        let mut filled_count = 0usize;

        for y in 0..sy {
            let y_base = y * sx * sz;
            for z in 0..sz {
                let row_base = y_base + z * sx;
                for x in 0..sx {
                    let color = self.grid[row_base + x];
                    if color == 0 {
                        continue;
                    }
                    filled_count += 1;
                    used_slots[color as usize] = true;
                    if emissive_slot[color as usize] {
                        emissive_voxel_count += 1;
                    }
                    if y == 0 {
                        ground_contact_voxels += 1;
                    }
                }
            }
        }

        let palette_colors_used = used_slots.iter().filter(|&&used| used).count();

        // 6-connected component BFS to detect detached floating voxel islands.
        let mut visited = vec![false; self.grid.len()];
        let mut queue: Vec<(usize, usize, usize)> = Vec::new();
        let mut connected_components = 0usize;
        let mut floating_components = 0usize;
        let mut largest_component = 0usize;

        for y in 0..sy {
            for z in 0..sz {
                for x in 0..sx {
                    let idx = x + z * sx + y * sx * sz;
                    if self.grid[idx] == 0 || visited[idx] {
                        continue;
                    }
                    connected_components += 1;
                    visited[idx] = true;
                    queue.clear();
                    queue.push((x, y, z));
                    let mut comp_size = 0usize;
                    let mut touches_ground = false;
                    let mut head = 0usize;
                    while head < queue.len() {
                        let (cx, cy, cz) = queue[head];
                        head += 1;
                        comp_size += 1;
                        if cy == 0 {
                            touches_ground = true;
                        }
                        let neighbors = [
                            (cx.wrapping_sub(1), cy, cz, cx > 0),
                            (cx + 1, cy, cz, cx + 1 < sx),
                            (cx, cy.wrapping_sub(1), cz, cy > 0),
                            (cx, cy + 1, cz, cy + 1 < sy),
                            (cx, cy, cz.wrapping_sub(1), cz > 0),
                            (cx, cy, cz + 1, cz + 1 < sz),
                        ];
                        for (nx, ny, nz, ok) in neighbors {
                            if !ok {
                                continue;
                            }
                            let nidx = nx + nz * sx + ny * sx * sz;
                            if self.grid[nidx] != 0 && !visited[nidx] {
                                visited[nidx] = true;
                                queue.push((nx, ny, nz));
                            }
                        }
                    }
                    if !touches_ground {
                        floating_components += 1;
                    }
                    if comp_size > largest_component {
                        largest_component = comp_size;
                    }
                }
            }
        }

        let mut warnings = Vec::new();
        if ground_contact_voxels == 0 {
            warnings.push("model has zero ground-contact voxels at y=0".to_string());
        }
        if floating_components > 0 {
            warnings.push(format!(
                "detected {floating_components} floating disconnected voxel component(s) not touching y=0"
            ));
        }
        if sx.min(sy).min(sz) <= 2 {
            warnings.push(format!(
                "thin/flat bounding dimension in voxel_dims [{sx}, {sy}, {sz}]"
            ));
        }
        if palette_colors_used <= 1 {
            warnings.push("monochrome model (only 1 palette color used)".to_string());
        }

        VoxAuditMetrics {
            voxel_dims: self.size,
            voxel_count: filled_count,
            bounding_fill_ratio: (filled_count as f32) / (total_cells as f32),
            palette_colors_used,
            emissive_voxel_count,
            ground_contact_voxels,
            ground_contact_ratio: (ground_contact_voxels as f32) / (footprint as f32),
            connected_components,
            floating_components,
            largest_component_ratio: if filled_count > 0 {
                (largest_component as f32) / (filled_count as f32)
            } else {
                0.0
            },
            warnings,
        }
    }

    /// Generates a greedy-meshed `CpuMesh3D` with hidden-face culling and 4-neighbor per-vertex
    /// voxel ambient occlusion, centered horizontally at `(0, 0)` with base resting on `y = 0`.
    pub fn to_greedy_mesh(&self, opts: &VoxLoadOptions) -> CpuMesh3D {
        let mut mesh = CpuMesh3D::new();
        let [sx, sy, sz] = self.size;
        if sx == 0 || sy == 0 || sz == 0 {
            return mesh;
        }

        let dims = [sx, sy, sz];
        let vs = opts.voxel_size.max(1e-4);
        let origin = [-(sx as f32) * 0.5 * vs, 0.0, -(sz as f32) * 0.5 * vs];
        let ao_strength = opts.ao_strength.clamp(0.0, 0.85);
        let mat_packed = (MAT_LAYER_VERTEX_COLOR << 8) | (opts.mat_id & 0xFF);

        // Precompute linear RGB + emissive per palette slot.
        let mut linear_rgb = [[0.0f32; 3]; 256];
        let mut emissive_lut = [0.0f32; 256];
        for i in 1..256 {
            let [r, g, b, _a] = self.palette[i];
            linear_rgb[i] = [srgb_u8_to_linear(r), srgb_u8_to_linear(g), srgb_u8_to_linear(b)];
            let mut em = self.mat_emissive[i];
            if em <= 0.0 && opts.detect_warm_emissive {
                em = detect_warm_emissive_strength(r, g, b);
            }
            emissive_lut[i] = em;
        }

        #[derive(Clone, Copy, PartialEq, Eq, Default)]
        struct FaceCell {
            color: u8,
            ao: [u8; 4],
        }

        let mut mask: Vec<FaceCell> = Vec::new();

        for d in 0..3usize {
            let u_ax = (d + 1) % 3;
            let v_ax = (d + 2) % 3;
            let d_len = dims[d];
            let u_len = dims[u_ax];
            let v_len = dims[v_ax];
            mask.resize(u_len * v_len, FaceCell::default());

            for &sign in &[-1isize, 1isize] {
                let mut normal_arr = [0.0f32; 3];
                normal_arr[d] = sign as f32;
                let normal = Vec3::from_array(normal_arr);

                for slice in 0..d_len {
                    // Fill greedy mask for this slice & face orientation.
                    for v in 0..v_len {
                        let row_off = v * u_len;
                        for u in 0..u_len {
                            let mut pos = [0isize; 3];
                            pos[d] = slice as isize;
                            pos[u_ax] = u as isize;
                            pos[v_ax] = v as isize;

                            let col = self.get(pos[0], pos[1], pos[2]);
                            if col == 0 {
                                mask[row_off + u] = FaceCell::default();
                                continue;
                            }

                            let mut npos = pos;
                            npos[d] += sign;
                            if self.get(npos[0], npos[1], npos[2]) != 0 {
                                mask[row_off + u] = FaceCell::default();
                                continue;
                            }

                            // 4-neighbor voxel AO at corners:
                            // c0 = (-u, -v), c1 = (+u, -v), c2 = (+u, +v), c3 = (-u, +v)
                            let mut ao = [0u8; 4];
                            const CORNERS: [(isize, isize); 4] = [(-1, -1), (1, -1), (1, 1), (-1, 1)];
                            for (ci, &(su, sv)) in CORNERS.iter().enumerate() {
                                let mut s1 = npos;
                                s1[u_ax] += su;
                                let mut s2 = npos;
                                s2[v_ax] += sv;
                                let mut cn = npos;
                                cn[u_ax] += su;
                                cn[v_ax] += sv;

                                let b1 = self.get(s1[0], s1[1], s1[2]) != 0;
                                let b2 = self.get(s2[0], s2[1], s2[2]) != 0;
                                let bc = self.get(cn[0], cn[1], cn[2]) != 0;
                                ao[ci] = if b1 && b2 {
                                    3
                                } else {
                                    (b1 as u8) + (b2 as u8) + (bc as u8)
                                };
                            }

                            mask[row_off + u] = FaceCell { color: col, ao };
                        }
                    }

                    // Greedy rectangle extraction on the 2D mask.
                    let plane_d = if sign > 0 {
                        (slice + 1) as f32
                    } else {
                        slice as f32
                    };

                    for v in 0..v_len {
                        let mut u = 0usize;
                        while u < u_len {
                            let cell = mask[v * u_len + u];
                            if cell.color == 0 {
                                u += 1;
                                continue;
                            }

                            // Expand width along u.
                            let mut w = 1usize;
                            while u + w < u_len && mask[v * u_len + (u + w)] == cell {
                                w += 1;
                            }

                            // Expand height along v.
                            let mut h = 1usize;
                            'height: while v + h < v_len {
                                let row_base = (v + h) * u_len + u;
                                for du in 0..w {
                                    if mask[row_base + du] != cell {
                                        break 'height;
                                    }
                                }
                                h += 1;
                            }

                            // Clear consumed rectangle from mask.
                            for dv in 0..h {
                                let row_base = (v + dv) * u_len + u;
                                for du in 0..w {
                                    mask[row_base + du] = FaceCell::default();
                                }
                            }

                            // Emit quad with strict CCW outward winding.
                            let mut p00 = [0.0f32; 3];
                            let mut p10 = [0.0f32; 3];
                            let mut p11 = [0.0f32; 3];
                            let mut p01 = [0.0f32; 3];

                            let u0 = u as f32;
                            let u1 = (u + w) as f32;
                            let v0 = v as f32;
                            let v1 = (v + h) as f32;

                            p00[d] = plane_d;
                            p00[u_ax] = u0;
                            p00[v_ax] = v0;

                            p10[d] = plane_d;
                            p10[u_ax] = u1;
                            p10[v_ax] = v0;

                            p11[d] = plane_d;
                            p11[u_ax] = u1;
                            p11[v_ax] = v1;

                            p01[d] = plane_d;
                            p01[u_ax] = u0;
                            p01[v_ax] = v1;

                            let to_world = |p: [f32; 3]| {
                                Vec3::new(
                                    origin[0] + p[0] * vs,
                                    origin[1] + p[1] * vs,
                                    origin[2] + p[2] * vs,
                                )
                            };

                            let rgb = linear_rgb[cell.color as usize];
                            let em = emissive_lut[cell.color as usize];
                            let corner_col = |occ: u8| {
                                let factor = if em > 0.25 {
                                    1.0
                                } else {
                                    1.0 - (occ as f32 / 3.0) * ao_strength
                                };
                                [rgb[0] * factor, rgb[1] * factor, rgb[2] * factor, em]
                            };

                            let c00 = corner_col(cell.ao[0]);
                            let c10 = corner_col(cell.ao[1]);
                            let c11 = corner_col(cell.ao[2]);
                            let c01 = corner_col(cell.ao[3]);

                            let (vp, vc, va) = if sign > 0 {
                                (
                                    [to_world(p00), to_world(p10), to_world(p11), to_world(p01)],
                                    [c00, c10, c11, c01],
                                    [cell.ao[0], cell.ao[1], cell.ao[2], cell.ao[3]],
                                )
                            } else {
                                (
                                    [to_world(p00), to_world(p01), to_world(p11), to_world(p10)],
                                    [c00, c01, c11, c10],
                                    [cell.ao[0], cell.ao[3], cell.ao[2], cell.ao[1]],
                                )
                            };

                            let base = mesh.vertices.len() as u32;
                            let n_arr = normal.to_array();
                            let uvs = [
                                Vec2::new(0.0, 0.0),
                                Vec2::new(w as f32, 0.0),
                                Vec2::new(w as f32, h as f32),
                                Vec2::new(0.0, h as f32),
                            ];
                            for idx in 0..4 {
                                mesh.vertices.push(Vertex3D {
                                    pos: vp[idx].to_array(),
                                    normal: n_arr,
                                    uv: uvs[idx].to_array(),
                                    color_ao: vc[idx],
                                    entity_mat: [opts.entity_id, mat_packed],
                                });
                            }

                            // Flip quad diagonal when needed to avoid AO interpolation anisotropy.
                            if va[0] + va[2] > va[1] + va[3] {
                                mesh.indices.extend_from_slice(&[
                                    base,
                                    base + 1,
                                    base + 3,
                                    base + 1,
                                    base + 2,
                                    base + 3,
                                ]);
                            } else {
                                mesh.indices.extend_from_slice(&[
                                    base,
                                    base + 1,
                                    base + 2,
                                    base,
                                    base + 2,
                                    base + 3,
                                ]);
                            }

                            u += w;
                        }
                    }
                }
            }
        }

        mesh
    }
}

pub fn load_vox_mesh(path: &Path, opts: &VoxLoadOptions) -> EngineResult<CpuMesh3D> {
    let model = VoxModel::from_path(path)?;
    Ok(model.to_greedy_mesh(opts))
}

// ─────────────────────────────────────────────────────────────────────────────
// Internal MagicaVoxel Chunk & Scene Graph Parser
// ─────────────────────────────────────────────────────────────────────────────

struct RawVoxModel {
    size: [u32; 3],
    voxels: Vec<[u8; 4]>,
}

enum SceneNode {
    Transform {
        child: i32,
        rotation: [[i32; 3]; 3],
        translation: [i32; 3],
    },
    Group {
        children: Vec<i32>,
    },
    Shape {
        model_id: usize,
    },
}

struct VoxChunkParser {
    models: Vec<RawVoxModel>,
    nodes: HashMap<i32, SceneNode>,
    palette: Option<[[u8; 4]; 256]>,
    mat_emissive: [f32; 256],
    pending_size: Option<[u32; 3]>,
    occupied: usize,
}

impl Default for VoxChunkParser {
    fn default() -> Self {
        Self {
            models: Vec::new(),
            nodes: HashMap::new(),
            palette: None,
            mat_emissive: [0.0; 256],
            pending_size: None,
            occupied: 0,
        }
    }
}

impl VoxChunkParser {
    fn read_chunks(&mut self, bytes: &[u8], start: usize, end: usize) -> EngineResult<()> {
        let mut offset = start;
        while offset < end {
            if offset + 12 > end {
                return Err(vox_err("VOX chunk header truncated"));
            }
            let id = &bytes[offset..offset + 4];
            let content_size = read_u32_le(bytes, offset + 4)? as usize;
            let children_size = read_u32_le(bytes, offset + 8)? as usize;
            let content_start = offset + 12;
            let content_end = content_start
                .checked_add(content_size)
                .ok_or_else(|| vox_err("VOX chunk size overflow"))?;
            let next_offset = content_end
                .checked_add(children_size)
                .ok_or_else(|| vox_err("VOX children size overflow"))?;
            if next_offset > end {
                return Err(vox_err("VOX chunk bounds exceed parent chunk"));
            }

            match id {
                b"SIZE" => {
                    if content_size != 12 {
                        return Err(vox_err("invalid VOX SIZE chunk length"));
                    }
                    let sx = read_u32_le(bytes, content_start)?;
                    let sy = read_u32_le(bytes, content_start + 4)?;
                    let sz = read_u32_le(bytes, content_start + 8)?;
                    if sx == 0 || sy == 0 || sz == 0 || sx > 256 || sy > 256 || sz > 256 {
                        return Err(vox_err(format!("invalid VOX SIZE dimensions {sx}x{sy}x{sz}")));
                    }
                    self.pending_size = Some([sx, sy, sz]);
                }
                b"XYZI" => {
                    if content_size < 4 {
                        return Err(vox_err("VOX XYZI chunk too short"));
                    }
                    let size = self
                        .pending_size
                        .take()
                        .ok_or_else(|| vox_err("VOX XYZI encountered without preceding SIZE"))?;
                    let count = read_u32_le(bytes, content_start)? as usize;
                    if content_size != 4 + count * 4 {
                        return Err(vox_err("VOX XYZI length mismatch"));
                    }
                    if self.occupied + count > MAX_TOTAL_VOXELS {
                        return Err(vox_err("VOX total voxel occupancy exceeds safety cap"));
                    }
                    let mut voxels = Vec::with_capacity(count);
                    for i in 0..count {
                        let base = content_start + 4 + i * 4;
                        let v = [bytes[base], bytes[base + 1], bytes[base + 2], bytes[base + 3]];
                        if v[3] == 0
                            || (v[0] as u32) >= size[0]
                            || (v[1] as u32) >= size[1]
                            || (v[2] as u32) >= size[2]
                        {
                            return Err(vox_err("VOX XYZI coordinate out of bounds"));
                        }
                        voxels.push(v);
                    }
                    self.occupied += count;
                    self.models.push(RawVoxModel { size, voxels });
                }
                b"RGBA" => {
                    if content_size != 1024 {
                        return Err(vox_err("invalid VOX RGBA chunk size"));
                    }
                    let mut pal = [[0u8; 4]; 256];
                    for (idx, slot) in pal.iter_mut().enumerate().skip(1) {
                        let base = content_start + (idx - 1) * 4;
                        *slot = [
                            bytes[base],
                            bytes[base + 1],
                            bytes[base + 2],
                            bytes[base + 3],
                        ];
                    }
                    self.palette = Some(pal);
                }
                b"MATL" => {
                    let mut cursor = content_start;
                    if cursor + 4 <= content_end {
                        let mat_id = read_i32_le(bytes, cursor)?;
                        cursor += 4;
                        if (1..=255).contains(&mat_id) {
                            let dict = read_vox_dict(bytes, &mut cursor, content_end)?;
                            if dict.get("_type").map(String::as_str) == Some("_emit") {
                                let emit_val = dict
                                    .get("_emit")
                                    .and_then(|s| s.parse::<f32>().ok())
                                    .unwrap_or(0.8);
                                let flux = dict
                                    .get("_flux")
                                    .and_then(|s| s.parse::<f32>().ok())
                                    .unwrap_or(1.0);
                                self.mat_emissive[mat_id as usize] =
                                    (emit_val * (0.65 + 0.15 * flux)).clamp(0.15, 1.0);
                            }
                        }
                    }
                }
                b"nTRN" | b"nGRP" | b"nSHP" => {
                    let mut cursor = content_start;
                    let node_id = read_i32_cursor(bytes, &mut cursor, content_end)?;
                    let _attrs = read_vox_dict(bytes, &mut cursor, content_end)?;
                    let node = match id {
                        b"nTRN" => {
                            let child = read_i32_cursor(bytes, &mut cursor, content_end)?;
                            let _reserved = read_i32_cursor(bytes, &mut cursor, content_end)?;
                            let _layer_id = read_i32_cursor(bytes, &mut cursor, content_end)?;
                            let num_frames = read_i32_cursor(bytes, &mut cursor, content_end)?;
                            if num_frames < 1 {
                                return Err(vox_err("VOX nTRN has zero frames"));
                            }
                            let frame = read_vox_dict(bytes, &mut cursor, content_end)?;
                            for _ in 1..num_frames {
                                let _ = read_vox_dict(bytes, &mut cursor, content_end)?;
                            }
                            let rot_code = frame
                                .get("_r")
                                .and_then(|s| s.trim().parse::<u8>().ok())
                                .unwrap_or(4);
                            let rotation = decode_vox_rotation(rot_code)?;
                            let translation = if let Some(t) = frame.get("_t") {
                                parse_ivec3(t)?
                            } else {
                                [0, 0, 0]
                            };
                            SceneNode::Transform {
                                child,
                                rotation,
                                translation,
                            }
                        }
                        b"nGRP" => {
                            let count = read_i32_cursor(bytes, &mut cursor, content_end)?;
                            if !(0..=4096).contains(&count) {
                                return Err(vox_err("VOX nGRP child count out of range"));
                            }
                            let mut children = Vec::with_capacity(count as usize);
                            for _ in 0..count {
                                children.push(read_i32_cursor(bytes, &mut cursor, content_end)?);
                            }
                            SceneNode::Group { children }
                        }
                        _ => {
                            let num_models = read_i32_cursor(bytes, &mut cursor, content_end)?;
                            if num_models < 1 {
                                return Err(vox_err("VOX nSHP has zero models"));
                            }
                            let model_id = read_i32_cursor(bytes, &mut cursor, content_end)?;
                            let _model_attrs = read_vox_dict(bytes, &mut cursor, content_end)?;
                            for _ in 1..num_models {
                                let _ = read_i32_cursor(bytes, &mut cursor, content_end)?;
                                let _ = read_vox_dict(bytes, &mut cursor, content_end)?;
                            }
                            if model_id < 0 {
                                return Err(vox_err("VOX nSHP negative model id"));
                            }
                            SceneNode::Shape {
                                model_id: model_id as usize,
                            }
                        }
                    };
                    self.nodes.insert(node_id, node);
                }
                _ => {
                    // Safely ignore metadata chunks (`PACK`, `MATT`, `LAYR`, `rOBJ`, `rCAM`, `NOTE`, `IMAP`).
                }
            }

            if children_size > 0 {
                self.read_chunks(bytes, content_end, next_offset)?;
            }
            offset = next_offset;
        }
        Ok(())
    }
}

fn flatten_scene(
    models: &[RawVoxModel],
    nodes: &HashMap<i32, SceneNode>,
) -> EngineResult<Vec<(f32, f32, f32, u8)>> {
    let mut out = Vec::new();
    if nodes.is_empty() {
        for model in models {
            for &[x, y, z, c] in &model.voxels {
                out.push((x as f32 + 0.5, y as f32 + 0.5, z as f32 + 0.5, c));
            }
        }
        return Ok(out);
    }

    let mut referenced = HashSet::new();
    for node in nodes.values() {
        match node {
            SceneNode::Transform { child, .. } => {
                referenced.insert(*child);
            }
            SceneNode::Group { children } => {
                for &c in children {
                    referenced.insert(c);
                }
            }
            SceneNode::Shape { .. } => {}
        }
    }

    let mut roots: Vec<i32> = nodes
        .keys()
        .copied()
        .filter(|id| !referenced.contains(id))
        .collect();
    roots.sort_unstable();
    if roots.is_empty() {
        return Err(vox_err("VOX scene graph has no root node (cycle)"));
    }

    let identity = [[1, 0, 0], [0, 1, 0], [0, 0, 1]];
    let mut stack = Vec::new();
    for root in roots {
        visit_node(
            root,
            identity,
            [0, 0, 0],
            models,
            nodes,
            &mut stack,
            &mut out,
        )?;
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn visit_node(
    node_id: i32,
    rot: [[i32; 3]; 3],
    trans: [i32; 3],
    models: &[RawVoxModel],
    nodes: &HashMap<i32, SceneNode>,
    ancestors: &mut Vec<i32>,
    out: &mut Vec<(f32, f32, f32, u8)>,
) -> EngineResult<()> {
    if ancestors.contains(&node_id) || ancestors.len() > 256 {
        return Err(vox_err("VOX scene graph cycle or excessive depth"));
    }
    let node = nodes
        .get(&node_id)
        .ok_or_else(|| vox_err(format!("VOX missing scene node {node_id}")))?;
    ancestors.push(node_id);

    match node {
        SceneNode::Transform {
            child,
            rotation,
            translation,
        } => {
            let combined_rot = mat3_mul(rot, *rotation);
            let moved = mat3_mul_vec3_i32(rot, *translation);
            let next_trans = [
                trans[0] + moved[0],
                trans[1] + moved[1],
                trans[2] + moved[2],
            ];
            visit_node(*child, combined_rot, next_trans, models, nodes, ancestors, out)?;
        }
        SceneNode::Group { children } => {
            for &child in children {
                visit_node(child, rot, trans, models, nodes, ancestors, out)?;
            }
        }
        SceneNode::Shape { model_id } => {
            let model = models
                .get(*model_id)
                .ok_or_else(|| vox_err(format!("VOX missing model {model_id}")))?;
            if out.len() + model.voxels.len() > MAX_TOTAL_VOXELS {
                return Err(vox_err("VOX flattened instance occupancy exceeds cap"));
            }
            let half = [
                model.size[0] as f32 * 0.5,
                model.size[1] as f32 * 0.5,
                model.size[2] as f32 * 0.5,
            ];
            for &[x, y, z, c] in &model.voxels {
                let local = [
                    x as f32 + 0.5 - half[0],
                    y as f32 + 0.5 - half[1],
                    z as f32 + 0.5 - half[2],
                ];
                let world = [
                    rot[0][0] as f32 * local[0]
                        + rot[0][1] as f32 * local[1]
                        + rot[0][2] as f32 * local[2]
                        + trans[0] as f32,
                    rot[1][0] as f32 * local[0]
                        + rot[1][1] as f32 * local[1]
                        + rot[1][2] as f32 * local[2]
                        + trans[1] as f32,
                    rot[2][0] as f32 * local[0]
                        + rot[2][1] as f32 * local[1]
                        + rot[2][2] as f32 * local[2]
                        + trans[2] as f32,
                ];
                out.push((world[0], world[1], world[2], c));
            }
        }
    }

    ancestors.pop();
    Ok(())
}

fn mat3_mul(a: [[i32; 3]; 3], b: [[i32; 3]; 3]) -> [[i32; 3]; 3] {
    let mut out = [[0i32; 3]; 3];
    for r in 0..3 {
        for c in 0..3 {
            out[r][c] = a[r][0] * b[0][c] + a[r][1] * b[1][c] + a[r][2] * b[2][c];
        }
    }
    out
}

fn mat3_mul_vec3_i32(m: [[i32; 3]; 3], v: [i32; 3]) -> [i32; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

fn decode_vox_rotation(code: u8) -> EngineResult<[[i32; 3]; 3]> {
    let first = (code & 3) as usize;
    let second = ((code >> 2) & 3) as usize;
    if code > 127 || first > 2 || second > 2 || first == second {
        return Err(vox_err(format!("invalid VOX rotation byte {code}")));
    }
    let third = 3 - first - second;
    let axes = [first, second, third];
    let mut mat = [[0i32; 3]; 3];
    for (row, &axis) in axes.iter().enumerate() {
        let sign = if (code & (1 << (row + 4))) != 0 { -1 } else { 1 };
        mat[row][axis] = sign;
    }
    Ok(mat)
}

fn parse_ivec3(s: &str) -> EngineResult<[i32; 3]> {
    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.len() != 3 {
        return Err(vox_err(format!("invalid VOX translation '{s}'")));
    }
    Ok([
        parts[0]
            .parse::<i32>()
            .map_err(|_| vox_err("invalid VOX translation X"))?,
        parts[1]
            .parse::<i32>()
            .map_err(|_| vox_err("invalid VOX translation Y"))?,
        parts[2]
            .parse::<i32>()
            .map_err(|_| vox_err("invalid VOX translation Z"))?,
    ])
}

fn read_vox_dict(
    bytes: &[u8],
    cursor: &mut usize,
    end: usize,
) -> EngineResult<HashMap<String, String>> {
    let count = read_i32_cursor(bytes, cursor, end)?;
    if !(0..=4096).contains(&count) {
        return Err(vox_err("VOX dictionary count out of range"));
    }
    let mut map = HashMap::with_capacity(count as usize);
    for _ in 0..count {
        let key = read_vox_string(bytes, cursor, end)?;
        let val = read_vox_string(bytes, cursor, end)?;
        map.insert(key, val);
    }
    Ok(map)
}

fn read_vox_string(bytes: &[u8], cursor: &mut usize, end: usize) -> EngineResult<String> {
    let len = read_i32_cursor(bytes, cursor, end)?;
    if len < 0 {
        return Err(vox_err("VOX negative string length"));
    }
    let len = len as usize;
    if *cursor + len > end {
        return Err(vox_err("VOX string exceeds chunk bounds"));
    }
    let s = std::str::from_utf8(&bytes[*cursor..*cursor + len])
        .map_err(|_| vox_err("VOX string is not valid UTF-8"))?
        .to_string();
    *cursor += len;
    Ok(s)
}

fn read_u32_le(bytes: &[u8], offset: usize) -> EngineResult<u32> {
    if offset + 4 > bytes.len() {
        return Err(vox_err("unexpected EOF reading u32"));
    }
    Ok(u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ]))
}

fn read_i32_le(bytes: &[u8], offset: usize) -> EngineResult<i32> {
    Ok(read_u32_le(bytes, offset)? as i32)
}

fn read_i32_cursor(bytes: &[u8], cursor: &mut usize, end: usize) -> EngineResult<i32> {
    if *cursor + 4 > end {
        return Err(vox_err("unexpected EOF reading VOX i32"));
    }
    let val = read_i32_le(bytes, *cursor)?;
    *cursor += 4;
    Ok(val)
}

fn default_vox_palette() -> [[u8; 4]; 256] {
    let mut pal = [[0u8; 4]; 256];
    let levels = [255u8, 204, 153, 102, 51, 0];
    let mut idx = 1usize;
    for &r in &levels {
        for &g in &levels {
            for &b in &levels {
                if (r | g | b) != 0 && idx < 256 {
                    pal[idx] = [r, g, b, 255];
                    idx += 1;
                }
            }
        }
    }
    let ramp = [238u8, 221, 187, 170, 136, 119, 85, 68, 34, 17];
    for axis in 0..4 {
        for &v in &ramp {
            if idx < 256 {
                pal[idx] = match axis {
                    0 => [v, 0, 0, 255],
                    1 => [0, v, 0, 255],
                    2 => [0, 0, v, 255],
                    _ => [v, v, v, 255],
                };
                idx += 1;
            }
        }
    }
    pal
}

/// Recognizes luminous warm lantern/window swatches (including Feed-the-Kraken's
/// `0xff922b`, `0xffb84d`, `0xffe07d`, `0xfff7cc` glow palette) so windows and
/// lanterns automatically trigger real emissive bloom even when a `.vox` lacks `MATL`.
fn detect_warm_emissive_strength(r: u8, g: u8, b: u8) -> f32 {
    if r >= 250 && g >= 240 && (190..=220).contains(&b) {
        return 0.95;
    }
    if r >= 250 && g >= 210 && (100..=150).contains(&b) {
        return 0.85;
    }
    if r >= 250 && (168..=205).contains(&g) && (55..=105).contains(&b) {
        return 0.72;
    }
    if r >= 248 && (130..=165).contains(&g) && b <= 65 {
        return 0.62;
    }
    0.0
}

#[inline]
fn srgb_u8_to_linear(v: u8) -> f32 {
    let s = v as f32 / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

fn vox_err(message: impl Into<String>) -> EngineError {
    EngineError::Validation {
        stage: ErrorStage::Baker,
        message: message.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_minimal_vox(voxels: &[[u8; 4]], size: [u32; 3], palette_1: [u8; 4]) -> Vec<u8> {
        let mut size_chunk = Vec::new();
        size_chunk.extend_from_slice(b"SIZE");
        size_chunk.extend_from_slice(&12u32.to_le_bytes());
        size_chunk.extend_from_slice(&0u32.to_le_bytes());
        for s in size {
            size_chunk.extend_from_slice(&s.to_le_bytes());
        }

        let mut xyzi_chunk = Vec::new();
        xyzi_chunk.extend_from_slice(b"XYZI");
        xyzi_chunk.extend_from_slice(&(4 + voxels.len() as u32 * 4).to_le_bytes());
        xyzi_chunk.extend_from_slice(&0u32.to_le_bytes());
        xyzi_chunk.extend_from_slice(&(voxels.len() as u32).to_le_bytes());
        for v in voxels {
            xyzi_chunk.extend_from_slice(v);
        }

        let mut rgba_chunk = Vec::new();
        rgba_chunk.extend_from_slice(b"RGBA");
        rgba_chunk.extend_from_slice(&1024u32.to_le_bytes());
        rgba_chunk.extend_from_slice(&0u32.to_le_bytes());
        rgba_chunk.extend_from_slice(&palette_1);
        rgba_chunk.resize(rgba_chunk.len() + 1020, 255);

        let mut children = Vec::new();
        children.extend_from_slice(&size_chunk);
        children.extend_from_slice(&xyzi_chunk);
        children.extend_from_slice(&rgba_chunk);

        let mut out = Vec::new();
        out.extend_from_slice(b"VOX ");
        out.extend_from_slice(&150u32.to_le_bytes());
        out.extend_from_slice(b"MAIN");
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(children.len() as u32).to_le_bytes());
        out.extend_from_slice(&children);
        out
    }

    #[test]
    fn greedy_mesh_merges_adjacent_coplanar_voxels_and_culls_interior_faces() {
        let bytes =
            build_minimal_vox(&[[0, 0, 0, 1], [1, 0, 0, 1]], [2, 1, 1], [220, 180, 140, 255]);
        let model = VoxModel::from_bytes(&bytes).expect("valid vox");
        assert_eq!(model.size, [2, 1, 1]);
        assert_eq!(model.voxel_count, 2);

        let mesh = model.to_greedy_mesh(&VoxLoadOptions::default());
        assert_eq!(mesh.vertices.len(), 24);
        assert_eq!(mesh.indices.len(), 36);
        assert_eq!(mesh.vertices[0].entity_mat[1] >> 8, MAT_LAYER_VERTEX_COLOR);
    }

    #[test]
    fn greedy_mesh_computes_concave_corner_voxel_ao() {
        let bytes = build_minimal_vox(
            &[[0, 0, 0, 1], [1, 0, 0, 1], [0, 0, 1, 1]],
            [2, 1, 2],
            [200, 200, 200, 255],
        );
        let model = VoxModel::from_bytes(&bytes).expect("valid vox");
        let mesh = model.to_greedy_mesh(&VoxLoadOptions::default());
        let mut min_r = f32::INFINITY;
        let mut max_r = 0.0f32;
        for v in &mesh.vertices {
            if v.normal[1] > 0.5 {
                min_r = min_r.min(v.color_ao[0]);
                max_r = max_r.max(v.color_ao[0]);
            }
        }
        assert!(
            min_r < max_r * 0.92,
            "expected AO darkening in concave corner: min={min_r} max={max_r}"
        );
    }

    #[test]
    fn audit_detects_grounded_model_and_floating_island() {
        // MagicaVoxel coords (vx, vy, vz): vz maps to Y-up height!
        let bytes = build_minimal_vox(
            &[[0, 0, 0, 1], [1, 0, 0, 1], [1, 0, 2, 1]],
            [2, 1, 3],
            [255, 220, 120, 255],
        );
        let model = VoxModel::from_bytes(&bytes).expect("valid vox");
        let report = model.audit(true);
        assert_eq!(report.voxel_count, 3);
        assert_eq!(report.ground_contact_voxels, 2);
        assert_eq!(report.connected_components, 2);
        assert_eq!(report.floating_components, 1);
        assert!(
            report.warnings.iter().any(|w| w.contains("floating")),
            "expected floating warning, got {:?}",
            report.warnings
        );
    }
}
