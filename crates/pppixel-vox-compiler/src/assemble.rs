use std::collections::{BTreeMap, VecDeque};

use pppixel_core::{
    compute_palette_binding_version, ColliderLayer, MaterialType, StyleDna, VoxColliderMeta,
    VoxColliderShape, VoxMeta, VoxSourceMeta, VoxelCell, VoxelModel, MAX_VOX_DIM,
    VOX_META_SCHEMA_VERSION,
};
use serde::{Deserialize, Serialize};

use crate::DenseVoxelGrid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssemblePartSpec {
    pub path: String,
    #[serde(default)]
    pub part_id: u16,
    #[serde(default)]
    pub offset: [i32; 3],
    /// Rotation around +Y in 90° increments (`0`, `90`, `180`, `270`).
    #[serde(default)]
    pub rot_y_deg: i32,
    #[serde(default)]
    pub ramp_override: Option<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssembleSpec {
    pub name: String,
    /// Relative asset path stored inside `<name>.vox.meta.json` (e.g. `"assets/vox/cottage.vox"`).
    #[serde(default)]
    pub asset: String,
    pub parts: Vec<AssemblePartSpec>,
    #[serde(default)]
    pub collider_layer: ColliderLayer,
    #[serde(default = "default_true")]
    pub ground_align: bool,
    #[serde(default)]
    pub override_vox_per_meter: Option<f32>,
    #[serde(default = "default_source_kind")]
    pub source_kind: String,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub source_files: Vec<String>,
}

fn default_true() -> bool {
    true
}

fn default_source_kind() -> String {
    "vox_compiler".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoxInspectReport {
    pub name: String,
    pub size: [u16; 3],
    pub non_empty_voxels: usize,
    pub surface_voxels: usize,
    pub world_dimensions_meters: [f32; 3],
    pub ground_contact_voxels: usize,
    pub connected_components: usize,
    pub floating_islands: usize,
    pub emissive_voxels: usize,
    pub glass_voxels: usize,
    pub part_count: usize,
    pub content_hash: String,
    pub palette_compatible: Option<bool>,
    pub warnings: Vec<String>,
    pub passed: bool,
}

fn rotate_voxel_y(x: i32, z: i32, sx: i32, sz: i32, rot_y_deg: i32) -> (i32, i32) {
    let steps = ((rot_y_deg / 90) % 4 + 4) % 4;
    match steps {
        1 => (z, sx - 1 - x),
        2 => (sx - 1 - x, sz - 1 - z),
        3 => (sz - 1 - z, x),
        _ => (x, z),
    }
}

/// Builds `<name>.vox.meta.json` directly from a finalized `VoxelModel` and `StyleDna`.
pub fn build_vox_meta(
    model: &VoxelModel,
    asset_rel_path: &str,
    style: &StyleDna,
    collider_layer: ColliderLayer,
    ground_offset_vox: i32,
    override_vox_per_meter: Option<f32>,
    source: VoxSourceMeta,
) -> VoxMeta {
    let vpm = override_vox_per_meter
        .unwrap_or(style.scale.vox_per_meter)
        .clamp(4.0, 64.0);
    let voxel_m = 1.0 / vpm;
    let half_extents = [
        (model.size[0] as f32 * voxel_m * 0.5).max(0.05),
        (model.size[1] as f32 * voxel_m * 0.5).max(0.05),
        (model.size[2] as f32 * voxel_m * 0.5).max(0.05),
    ];
    let shape = match collider_layer {
        ColliderLayer::Decor => VoxColliderShape::None,
        _ => VoxColliderShape::Aabb { half_extents },
    };

    VoxMeta {
        schema_version: VOX_META_SCHEMA_VERSION,
        asset: asset_rel_path.to_string(),
        content_hash: model.content_hash.clone(),
        ground_offset_vox,
        override_vox_per_meter,
        collider: VoxColliderMeta {
            layer: collider_layer,
            shape,
        },
        palette_binding_version: compute_palette_binding_version(&style.palette),
        source,
    }
}

/// Assembles multiple `.vox` parts into one unified `VoxelModel` (with integer 90° Y rotations,
/// offsets, `part_id` tags, and optional ground alignment) and generates its `<name>.vox.meta.json`.
pub fn assemble_parts(
    parts: &[(&VoxelModel, &AssemblePartSpec)],
    spec: &AssembleSpec,
    style: &StyleDna,
) -> Result<(VoxelModel, VoxMeta), String> {
    if parts.is_empty() {
        return Err("AssembleSpec requires at least one part".to_string());
    }

    let mut placed: Vec<(i32, i32, i32, VoxelCell)> = Vec::new();
    let mut min_pt = [i32::MAX; 3];
    let mut max_pt = [i32::MIN; 3];

    for (idx, (model, part)) in parts.iter().enumerate() {
        let part_id = if part.part_id == 0 {
            (idx + 1) as u16
        } else {
            part.part_id
        };
        let sx = model.size[0] as i32;
        let sz = model.size[2] as i32;
        for cell in &model.voxels {
            let (rx, rz) = rotate_voxel_y(cell.x as i32, cell.z as i32, sx, sz, part.rot_y_deg);
            let wx = rx + part.offset[0];
            let wy = cell.y as i32 + part.offset[1];
            let wz = rz + part.offset[2];
            min_pt[0] = min_pt[0].min(wx);
            min_pt[1] = min_pt[1].min(wy);
            min_pt[2] = min_pt[2].min(wz);
            max_pt[0] = max_pt[0].max(wx);
            max_pt[1] = max_pt[1].max(wy);
            max_pt[2] = max_pt[2].max(wz);

            let mut out_cell = *cell;
            out_cell.part_id = part_id;
            if let Some(rid) = part.ramp_override {
                out_cell.ramp_id = rid;
                if let Some(ramp) = style.palette.find_ramp(rid) {
                    out_cell.material = ramp.material;
                    if let Ok(rgb) = ramp.base_rgb() {
                        out_cell.color = [rgb[0], rgb[1], rgb[2], 255];
                    }
                }
            }
            placed.push((wx, wy, wz, out_cell));
        }
    }

    if placed.is_empty() {
        return Err("All assembled parts are empty".to_string());
    }

    let shift_x = -min_pt[0];
    let shift_y = if spec.ground_align { -min_pt[1] } else { 0.max(-min_pt[1]) };
    let shift_z = -min_pt[2];
    let ground_offset_vox = if spec.ground_align { min_pt[1] } else { 0 };

    let dim_x = (max_pt[0] + shift_x + 1) as u32;
    let dim_y = (max_pt[1] + shift_y + 1) as u32;
    let dim_z = (max_pt[2] + shift_z + 1) as u32;
    if dim_x > MAX_VOX_DIM as u32 || dim_y > MAX_VOX_DIM as u32 || dim_z > MAX_VOX_DIM as u32 {
        return Err(format!(
            "Assembled dimensions ({dim_x}x{dim_y}x{dim_z}) exceed MAX_VOX_DIM ({MAX_VOX_DIM})"
        ));
    }

    let mut grid = DenseVoxelGrid::new([dim_x as u16, dim_y as u16, dim_z as u16])?;
    for (wx, wy, wz, mut cell) in placed {
        cell.x = (wx + shift_x) as u16;
        cell.y = (wy + shift_y) as u16;
        cell.z = (wz + shift_z) as u16;
        grid.set(cell);
    }

    let model = grid.to_voxel_model(1, &spec.name)?;
    let asset_rel = if spec.asset.trim().is_empty() {
        format!("assets/vox/{}.vox", spec.name.to_ascii_lowercase())
    } else {
        spec.asset.clone()
    };
    let source = VoxSourceMeta {
        kind: spec.source_kind.clone(),
        prompt: spec.prompt.clone(),
        source_files: if spec.source_files.is_empty() {
            spec.parts.iter().map(|p| p.path.clone()).collect()
        } else {
            spec.source_files.clone()
        },
    };
    let meta = build_vox_meta(
        &model,
        &asset_rel,
        style,
        spec.collider_layer,
        ground_offset_vox,
        spec.override_vox_per_meter,
        source,
    );
    Ok((model, meta))
}

/// Inspects a `VoxelModel` for geometry quotas, 6-connected floating islands, ground contact,
/// material composition, and `StyleDna` palette compatibility.
pub fn inspect_voxel_model(
    model: &VoxelModel,
    style: &StyleDna,
    meta: Option<&VoxMeta>,
) -> Result<VoxInspectReport, String> {
    let grid = DenseVoxelGrid::from_voxel_model(model)?;
    let (sx, sy, sz) = (model.size[0] as usize, model.size[1] as usize, model.size[2] as usize);
    let total = sx * sy * sz;
    let mut visited = vec![false; total];

    let mut surface_voxels = 0usize;
    let mut ground_contact_voxels = 0usize;
    let mut emissive_voxels = 0usize;
    let mut glass_voxels = 0usize;
    let mut parts: BTreeMap<u16, usize> = BTreeMap::new();

    for cell in &model.voxels {
        if grid.is_surface(cell.x, cell.y, cell.z) {
            surface_voxels += 1;
        }
        if cell.y == 0 {
            ground_contact_voxels += 1;
        }
        if cell.material == MaterialType::Emissive || cell.emissive > 0 {
            emissive_voxels += 1;
        }
        if cell.material == MaterialType::Glass {
            glass_voxels += 1;
        }
        *parts.entry(cell.part_id).or_insert(0) += 1;
    }

    // 6-connected component analysis for floating island detection
    let mut connected_components = 0usize;
    let mut floating_islands = 0usize;
    let mut queue = VecDeque::new();
    for cell in &model.voxels {
        let idx = (cell.z as usize) * sy * sx + (cell.y as usize) * sx + (cell.x as usize);
        if visited[idx] {
            continue;
        }
        connected_components += 1;
        visited[idx] = true;
        queue.push_back((cell.x as i32, cell.y as i32, cell.z as i32));
        let mut touches_ground = false;
        while let Some((cx, cy, cz)) = queue.pop_front() {
            if cy == 0 {
                touches_ground = true;
            }
            for (dx, dy, dz) in [
                (1, 0, 0),
                (-1, 0, 0),
                (0, 1, 0),
                (0, -1, 0),
                (0, 0, 1),
                (0, 0, -1),
            ] {
                let nx = cx + dx;
                let ny = cy + dy;
                let nz = cz + dz;
                if nx < 0 || ny < 0 || nz < 0 || nx >= sx as i32 || ny >= sy as i32 || nz >= sz as i32
                {
                    continue;
                }
                let nidx = (nz as usize) * sy * sx + (ny as usize) * sx + (nx as usize);
                if !visited[nidx] && grid.is_occupied(nx, ny, nz) {
                    visited[nidx] = true;
                    queue.push_back((nx, ny, nz));
                }
            }
        }
        if !touches_ground {
            floating_islands += 1;
        }
    }

    let vpm = meta
        .and_then(|m| m.override_vox_per_meter)
        .unwrap_or(style.scale.vox_per_meter)
        .clamp(4.0, 64.0);
    let world_dimensions_meters = [
        model.size[0] as f32 / vpm,
        model.size[1] as f32 / vpm,
        model.size[2] as f32 / vpm,
    ];

    let mut warnings = Vec::new();
    if ground_contact_voxels == 0 && !model.voxels.is_empty() {
        warnings.push("Model has zero voxels touching y=0 ground plane".to_string());
    }
    if floating_islands > 0 {
        warnings.push(format!(
            "Detected {floating_islands} disconnected floating voxel island(s)"
        ));
    }
    let palette_compatible = meta.map(|m| m.is_palette_compatible(&style.palette));
    if palette_compatible == Some(false) {
        warnings.push("VoxMeta palette_binding_version does not match current StyleDna".to_string());
    }
    if let Some(m) = meta {
        if let Some(ov) = m.override_vox_per_meter {
            warnings.push(format!(
                "Asset uses override_vox_per_meter={ov} (project style={})",
                style.scale.vox_per_meter
            ));
        }
    }

    let passed = !model.voxels.is_empty() && floating_islands == 0;
    Ok(VoxInspectReport {
        name: model.name.clone(),
        size: model.size,
        non_empty_voxels: model.voxels.len(),
        surface_voxels,
        world_dimensions_meters,
        ground_contact_voxels,
        connected_components,
        floating_islands,
        emissive_voxels,
        glass_voxels,
        part_count: parts.len(),
        content_hash: model.content_hash.clone(),
        palette_compatible,
        warnings,
        passed,
    })
}
