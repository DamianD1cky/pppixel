use pppixel_core::{MaterialType, StyleDna, VoxelCell, VoxelModel};
use serde::{Deserialize, Serialize};

use crate::register::ViewAxis;
use crate::{DenseVoxelGrid, RgbaImage};

#[derive(Debug, Clone)]
pub struct ReliefConfig {
    /// Explicit emissive masks per view axis: pixel brightness >= `emissive_threshold` marks voxel Emissive.
    pub emissive_masks: Vec<(ViewAxis, RgbaImage)>,
    /// Explicit relief masks per view axis: > 168 extrudes +1 voxel along outward normal, < 88 indents -1 voxel.
    pub relief_masks: Vec<(ViewAxis, RgbaImage)>,
    /// Default MUST remain `false` (Contract D: never guess 3D relief blindly from grayscale texture patterns).
    pub conservative_grayscale_relief: bool,
    pub emissive_threshold: u8,
    pub emissive_ramp_id: Option<u8>,
}

impl Default for ReliefConfig {
    fn default() -> Self {
        Self {
            emissive_masks: Vec::new(),
            relief_masks: Vec::new(),
            conservative_grayscale_relief: false,
            emissive_threshold: 128,
            emissive_ramp_id: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ReliefReport {
    pub emissive_stamped: usize,
    pub relief_extruded: usize,
    pub relief_indented: usize,
    pub blind_grayscale_skipped: bool,
}

fn sample_mask_luma(img: &RgbaImage, u: f32, v: f32) -> u8 {
    if img.width == 0 || img.height == 0 {
        return 0;
    }
    let x = ((u.clamp(0.0, 0.999_999)) * img.width as f32).floor() as u32;
    let y = ((v.clamp(0.0, 0.999_999)) * img.height as f32).floor() as u32;
    let p = img.get_pixel(x, y);
    if p[3] < 32 {
        return 0;
    }
    ((p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000) as u8
}

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Applies explicit emissive and relief masks to a `VoxelModel`.
/// Never modifies geometry from grayscale albedo unless explicit masks or opt-in conservative mode are supplied.
pub fn apply_explicit_masks(
    model: &mut VoxelModel,
    style: &StyleDna,
    cfg: &ReliefConfig,
) -> Result<ReliefReport, String> {
    if cfg.emissive_masks.is_empty() && cfg.relief_masks.is_empty() {
        return Ok(ReliefReport {
            blind_grayscale_skipped: !cfg.conservative_grayscale_relief,
            ..Default::default()
        });
    }

    let base_grid = DenseVoxelGrid::from_voxel_model(model)?;
    let mut out_grid = base_grid.clone();
    let sx = model.size[0].max(1) as f32;
    let sy = model.size[1].max(1) as f32;
    let sz = model.size[2].max(1) as f32;

    let fallback_emissive_ramp = cfg.emissive_ramp_id.or_else(|| {
        style
            .palette
            .ramps
            .iter()
            .find(|r| r.material == MaterialType::Emissive)
            .map(|r| r.id)
    });

    let mut report = ReliefReport {
        blind_grayscale_skipped: !cfg.conservative_grayscale_relief,
        ..Default::default()
    };

    // 1. Apply explicit emissive masks to surface voxels facing each mask's view axis.
    if !cfg.emissive_masks.is_empty() {
        for cell in &model.voxels {
            if !base_grid.is_surface(cell.x, cell.y, cell.z) {
                continue;
            }
            let normal = base_grid.estimate_outward_normal(cell.x, cell.y, cell.z);
            let nx = (cell.x as f32 + 0.5) / sx;
            let ny = (cell.y as f32 + 0.5) / sy;
            let nz = (cell.z as f32 + 0.5) / sz;

            let mut max_em = 0u8;
            for (axis, mask_img) in &cfg.emissive_masks {
                if dot3(normal, axis.outward_normal()) < 0.35 {
                    continue;
                }
                let (u, v) = axis.project_norm_to_uv(nx, ny, nz);
                let luma = sample_mask_luma(mask_img, u, v);
                if luma >= cfg.emissive_threshold {
                    max_em = max_em.max(luma);
                }
            }

            if max_em >= cfg.emissive_threshold {
                let mut updated = *cell;
                updated.material = MaterialType::Emissive;
                updated.emissive = max_em.max(160);
                if let Some(eramp) = fallback_emissive_ramp {
                    updated.ramp_id = eramp;
                    if let Some(r) = style.palette.find_ramp(eramp) {
                        if let Ok(rgb) = r.base_rgb() {
                            updated.color = [rgb[0], rgb[1], rgb[2], 255];
                        }
                    }
                }
                out_grid.set(updated);
                report.emissive_stamped += 1;
            }
        }
    }

    // 2. Apply explicit relief masks (1-voxel extrude or safe 1-voxel indent)
    if !cfg.relief_masks.is_empty() {
        let current = out_grid.clone();
        for cell in &model.voxels {
            if !current.is_surface(cell.x, cell.y, cell.z) {
                continue;
            }
            let normal = current.estimate_outward_normal(cell.x, cell.y, cell.z);
            let nx = (cell.x as f32 + 0.5) / sx;
            let ny = (cell.y as f32 + 0.5) / sy;
            let nz = (cell.z as f32 + 0.5) / sz;

            let mut best_luma: Option<u8> = None;
            let mut best_dot = 0.35f32;
            for (axis, mask_img) in &cfg.relief_masks {
                let d = dot3(normal, axis.outward_normal());
                if d > best_dot {
                    let (u, v) = axis.project_norm_to_uv(nx, ny, nz);
                    best_dot = d;
                    best_luma = Some(sample_mask_luma(mask_img, u, v));
                }
            }
            let Some(luma) = best_luma else {
                continue;
            };
            let step = dominant_axis_step(normal);
            if luma > 168 {
                // Extrude +1 voxel along outward normal
                let tx = cell.x as i32 + step[0];
                let ty = cell.y as i32 + step[1];
                let tz = cell.z as i32 + step[2];
                if tx >= 0
                    && ty >= 0
                    && tz >= 0
                    && tx < model.size[0] as i32
                    && ty < model.size[1] as i32
                    && tz < model.size[2] as i32
                    && !out_grid.is_occupied(tx, ty, tz)
                {
                    let src = out_grid
                        .get(cell.x as i32, cell.y as i32, cell.z as i32)
                        .unwrap_or(*cell);
                    out_grid.set(VoxelCell {
                        x: tx as u16,
                        y: ty as u16,
                        z: tz as u16,
                        ..src
                    });
                    report.relief_extruded += 1;
                }
            } else if luma > 0 && luma < 88 {
                // Safe indent: only carve if there is an occupied backing voxel behind it (prevents puncturing thin walls)
                let bx = cell.x as i32 - step[0];
                let by = cell.y as i32 - step[1];
                let bz = cell.z as i32 - step[2];
                if cell.y > 0 && current.is_occupied(bx, by, bz) {
                    out_grid.clear(cell.x, cell.y, cell.z);
                    report.relief_indented += 1;
                }
            }
        }
    }

    *model = out_grid.to_voxel_model(model.id, &model.name)?;
    Ok(report)
}

fn dominant_axis_step(n: [f32; 3]) -> [i32; 3] {
    let ax = n[0].abs();
    let ay = n[1].abs();
    let az = n[2].abs();
    if ax >= ay && ax >= az {
        [if n[0] >= 0.0 { 1 } else { -1 }, 0, 0]
    } else if ay >= ax && ay >= az {
        [0, if n[1] >= 0.0 { 1 } else { -1 }, 0]
    } else {
        [0, 0, if n[2] >= 0.0 { 1 } else { -1 }]
    }
}
