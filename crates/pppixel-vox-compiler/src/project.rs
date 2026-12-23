use std::collections::HashMap;

use pppixel_core::style::{linear_to_srgb_u8, srgb_u8_to_linear};
use pppixel_core::{MaterialType, StyleDna, VoxelModel};
use serde::{Deserialize, Serialize};

use crate::register::{RegisteredView, ViewAxis};
use crate::{DenseVoxelGrid, RgbaImage};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeLightConfig {
    pub enabled: bool,
    /// Separable low-frequency blur radius in pixels for estimating baked shading.
    pub blur_radius: u32,
    /// Strength in `[0.0, 1.0]` controlling how aggressively low-frequency shading is normalized.
    pub strength: f32,
}

impl Default for DeLightConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            blur_radius: 4,
            strength: 0.65,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectConfig {
    #[serde(default)]
    pub delight: DeLightConfig,
    /// Snap output voxel RGB to the matched `style.dna.json` ramp's canonical base color.
    #[serde(default = "default_true")]
    pub snap_to_ramp_base_rgb: bool,
    /// Preserve existing emissive voxels on the graybox rather than overwriting them with matte paint.
    #[serde(default = "default_true")]
    pub preserve_existing_emissive: bool,
}

fn default_true() -> bool {
    true
}

impl Default for ProjectConfig {
    fn default() -> Self {
        Self {
            delight: DeLightConfig::default(),
            snap_to_ramp_base_rgb: true,
            preserve_existing_emissive: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectStats {
    pub total_voxels: usize,
    pub projected_voxels: usize,
    pub preserved_emissive_voxels: usize,
    pub ramp_histogram: Vec<(u8, usize)>,
}

/// Removes low-frequency baked directional shading from a foreground-masked image in linear RGB space,
/// preserving local hue/chroma so Voxel GI and Palette Shading LUT handle lighting cleanly.
pub fn delight_image(img: &RgbaImage, mask: &[bool], cfg: &DeLightConfig) -> RgbaImage {
    if !cfg.enabled || cfg.strength <= 1e-4 || img.width == 0 || img.height == 0 {
        return img.clone();
    }
    let w = img.width as usize;
    let h = img.height as usize;
    let r = cfg.blur_radius.clamp(1, 32) as i32;
    let strength = cfg.strength.clamp(0.0, 1.0);

    let mut luma = vec![0.0f32; w * h];
    let mut fg_sum = 0.0f32;
    let mut fg_cnt = 0usize;
    for i in 0..(w * h) {
        if mask.get(i).copied().unwrap_or(false) {
            let off = i * 4;
            let rl = srgb_u8_to_linear(img.data[off]);
            let gl = srgb_u8_to_linear(img.data[off + 1]);
            let bl = srgb_u8_to_linear(img.data[off + 2]);
            let y = 0.2126 * rl + 0.7152 * gl + 0.0722 * bl;
            luma[i] = y;
            fg_sum += y;
            fg_cnt += 1;
        }
    }
    if fg_cnt == 0 {
        return img.clone();
    }
    let mean_luma = (fg_sum / fg_cnt as f32).max(0.04);

    // Horizontal masked blur
    let mut tmp = vec![0.0f32; w * h];
    let mut tmp_valid = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut sum = 0.0f32;
            let mut cnt = 0u32;
            let x0 = (x as i32 - r).max(0) as usize;
            let x1 = (x as i32 + r).min(w as i32 - 1) as usize;
            for xx in x0..=x1 {
                let idx = y * w + xx;
                if mask.get(idx).copied().unwrap_or(false) {
                    sum += luma[idx];
                    cnt += 1;
                }
            }
            if cnt > 0 {
                tmp[y * w + x] = sum / cnt as f32;
                tmp_valid[y * w + x] = true;
            }
        }
    }

    // Vertical masked blur
    let mut low_luma = vec![mean_luma; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut sum = 0.0f32;
            let mut cnt = 0u32;
            let y0 = (y as i32 - r).max(0) as usize;
            let y1 = (y as i32 + r).min(h as i32 - 1) as usize;
            for yy in y0..=y1 {
                let idx = yy * w + x;
                if tmp_valid[idx] {
                    sum += tmp[idx];
                    cnt += 1;
                }
            }
            if cnt > 0 {
                low_luma[y * w + x] = sum / cnt as f32;
            }
        }
    }

    let mut out = img.clone();
    for i in 0..(w * h) {
        if !mask.get(i).copied().unwrap_or(false) {
            continue;
        }
        let local = low_luma[i].max(0.03);
        let raw_gain = (mean_luma / local).clamp(0.55, 1.85);
        let gain = 1.0 + (raw_gain - 1.0) * strength;
        let off = i * 4;
        let rl = (srgb_u8_to_linear(img.data[off]) * gain).clamp(0.0, 1.0);
        let gl = (srgb_u8_to_linear(img.data[off + 1]) * gain).clamp(0.0, 1.0);
        let bl = (srgb_u8_to_linear(img.data[off + 2]) * gain).clamp(0.0, 1.0);
        out.data[off] = linear_to_srgb_u8(rl);
        out.data[off + 1] = linear_to_srgb_u8(gl);
        out.data[off + 2] = linear_to_srgb_u8(bl);
    }
    out
}

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn select_best_view_for_normal<'a>(
    views: &'a [RegisteredView],
    normal: [f32; 3],
) -> Option<&'a RegisteredView> {
    let mut best: Option<(&RegisteredView, f32)> = None;
    for v in views {
        let score = dot3(normal, v.axis.outward_normal());
        // Slight preference for canonical 6-axis views over diag45 when tied
        let bias = if v.axis == ViewAxis::Diag45 { -0.02 } else { 0.0 };
        let total = score + bias;
        if best.is_none_or(|(_, s)| total > s) {
            best = Some((v, total));
        }
    }
    best.map(|(v, _)| v)
}

/// Projects de-lighted multi-view colors onto a 3D graybox `VoxelModel` according to each voxel's
/// 6-axis outward surface normal, then quantizes colors in OKLab to `style.dna.json` Material Ramps.
pub fn project_views_onto_graybox(
    graybox: &VoxelModel,
    views: &[RegisteredView],
    style: &StyleDna,
    cfg: &ProjectConfig,
) -> Result<(VoxelModel, ProjectStats), String> {
    if views.is_empty() {
        return Err("At least one registered view is required for projection".to_string());
    }
    let delighted_views: Vec<RegisteredView> = views
        .iter()
        .map(|v| {
            let image = delight_image(&v.image, &v.mask, &cfg.delight);
            RegisteredView {
                axis: v.axis,
                image,
                mask: v.mask.clone(),
                source_bbox: v.source_bbox,
                fg_pixels: v.fg_pixels,
                bg_key_rgb: v.bg_key_rgb,
            }
        })
        .collect();

    let grid = DenseVoxelGrid::from_voxel_model(graybox)?;
    let mut out_grid = grid.clone();
    let sx = graybox.size[0].max(1) as f32;
    let sy = graybox.size[1].max(1) as f32;
    let sz = graybox.size[2].max(1) as f32;

    let mut projected_voxels = 0usize;
    let mut preserved_emissive_voxels = 0usize;
    let mut quant_cache: HashMap<([u8; 3], u8), u8> = HashMap::with_capacity(256);
    let mut ramp_counts: HashMap<u8, usize> = HashMap::new();

    for cell in &graybox.voxels {
        if cfg.preserve_existing_emissive
            && (cell.material == MaterialType::Emissive || cell.emissive > 0)
        {
            preserved_emissive_voxels += 1;
            *ramp_counts.entry(cell.ramp_id).or_insert(0) += 1;
            continue;
        }

        let normal = grid.estimate_outward_normal(cell.x, cell.y, cell.z);
        let nx = (cell.x as f32 + 0.5) / sx;
        let ny = (cell.y as f32 + 0.5) / sy;
        let nz = (cell.z as f32 + 0.5) / sz;

        let mut sampled_rgb = None;
        if let Some(best_view) = select_best_view_for_normal(&delighted_views, normal) {
            let (u, v) = best_view.axis.project_norm_to_uv(nx, ny, nz);
            sampled_rgb = best_view.sample_fg_rgb_uv(u, v, 3);
        }
        if sampled_rgb.is_none() {
            for fallback in &delighted_views {
                let (u, v) = fallback.axis.project_norm_to_uv(nx, ny, nz);
                if let Some(rgb) = fallback.sample_fg_rgb_uv(u, v, 4) {
                    sampled_rgb = Some(rgb);
                    break;
                }
            }
        }

        let mut updated = *cell;
        if let Some(rgb) = sampled_rgb {
            // Preserve material domain (Matte/Metal/Glass) so 2D albedo never accidentally turns walls into Emissive.
            let pref_mat = Some(cell.material);
            let pref_key = pref_mat.map(|m| m.as_u8() + 1).unwrap_or(0);
            let ramp_id = if let Some(&cached) = quant_cache.get(&(rgb, pref_key)) {
                cached
            } else {
                let resolved = style
                    .palette
                    .quantize_to_ramp(rgb, pref_mat)
                    .or_else(|| style.palette.ramps.first().map(|r| r.id))
                    .unwrap_or(1);
                if quant_cache.len() < 8192 {
                    quant_cache.insert((rgb, pref_key), resolved);
                }
                resolved
            };

            updated.ramp_id = ramp_id;
            if let Some(ramp) = style.palette.find_ramp(ramp_id) {
                if cell.material != MaterialType::Glass {
                    updated.material = ramp.material;
                }
                if cfg.snap_to_ramp_base_rgb {
                    if let Ok(base_rgb) = ramp.base_rgb() {
                        updated.color = [base_rgb[0], base_rgb[1], base_rgb[2], 255];
                    } else {
                        updated.color = [rgb[0], rgb[1], rgb[2], 255];
                    }
                } else {
                    updated.color = [rgb[0], rgb[1], rgb[2], 255];
                }
                if updated.material == MaterialType::Emissive {
                    updated.emissive = updated.emissive.max(200);
                }
            } else {
                updated.color = [rgb[0], rgb[1], rgb[2], 255];
            }
            projected_voxels += 1;
        }
        *ramp_counts.entry(updated.ramp_id).or_insert(0) += 1;
        out_grid.set(updated);
    }

    let model = out_grid.to_voxel_model(graybox.id, &graybox.name)?;
    let mut ramp_histogram: Vec<(u8, usize)> = ramp_counts.into_iter().collect();
    ramp_histogram.sort_unstable_by_key(|&(id, _)| id);
    let stats = ProjectStats {
        total_voxels: model.voxels.len(),
        projected_voxels,
        preserved_emissive_voxels,
        ramp_histogram,
    };
    Ok((model, stats))
}
