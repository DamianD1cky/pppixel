use glam::Vec3;
use image::{Rgba, RgbaImage};
use pppixel_core::{
    decode_oct_normal_rg8, encode_oct_normal_rg8, Collider2D, EngineError, EngineResult,
    SemanticGroup, SocketDef,
};
use serde::{Deserialize, Serialize};

use crate::tier0_png::compute_normals_from_height;
use crate::RawSurface25D;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ElevationBand {
    pub name: String,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    /// Height at bottom edge of the band in `[0..=255]`.
    pub base_h: u8,
    /// Height at top edge of the band in `[0..=255]`.
    pub top_h: u8,
    pub material_id: u8,
    pub semantic_group: SemanticGroup,
    pub is_canopy: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Blueprint25D {
    pub key: String,
    pub canvas_width: u32,
    pub canvas_height: u32,
    pub pivot_px: [f32; 2],
    pub height_scale: f32,
    pub footprint_collider: Collider2D,
    pub sockets: Vec<SocketDef>,
    pub bands: Vec<ElevationBand>,
}

impl Blueprint25D {
    pub fn validate(&self) -> EngineResult<()> {
        if self.canvas_width == 0 || self.canvas_height == 0 {
            return Err(EngineError::InvalidBlueprint {
                path: self.key.clone(),
                reason: "blueprint canvas dimensions must be non-zero".to_string(),
            });
        }
        if self.bands.is_empty() {
            return Err(EngineError::InvalidBlueprint {
                path: self.key.clone(),
                reason: "blueprint must declare at least one elevation band".to_string(),
            });
        }
        Ok(())
    }
}

/// Exports orthogonal height guide PNG and body/canopy silhouette guide PNG to constrain
/// external AI 2D image generation tools.
pub fn export_blueprint_guides(bp: &Blueprint25D) -> EngineResult<(RgbaImage, RgbaImage)> {
    bp.validate()?;
    let mut height_guide = RgbaImage::from_pixel(bp.canvas_width, bp.canvas_height, Rgba([0, 0, 0, 0]));
    let mut sil_guide = RgbaImage::from_pixel(bp.canvas_width, bp.canvas_height, Rgba([0, 0, 0, 0]));

    for band in &bp.bands {
        let x1 = band.x.saturating_add(band.width).min(bp.canvas_width);
        let y1 = band.y.saturating_add(band.height).min(bp.canvas_height);
        let span_y = (band.height.saturating_sub(1)).max(1) as f32;
        for y in band.y..y1 {
            let t_top = 1.0 - ((y - band.y) as f32 / span_y).clamp(0.0, 1.0);
            let h_val = (band.base_h as f32 + (band.top_h as f32 - band.base_h as f32) * t_top)
                .clamp(1.0, 255.0)
                .round() as u8;
            for x in band.x..x1 {
                let prev = height_guide.get_pixel(x, y).0[0];
                if h_val >= prev {
                    height_guide.put_pixel(x, y, Rgba([h_val, h_val, h_val, 255]));
                    let color = if band.is_canopy {
                        [240, 140, 60, 255]
                    } else {
                        [90, 175, 220, 255]
                    };
                    sil_guide.put_pixel(x, y, Rgba(color));
                }
            }
        }
    }
    Ok((height_guide, sil_guide))
}

/// Virtual-pixel center-sampling resampler: deterministically aligns arbitrary-resolution AI art
/// onto the exact blueprint virtual-pixel grid without soft bilinear mixel blur.
pub fn center_resample_to_grid(src: &RgbaImage, dst_w: u32, dst_h: u32) -> RgbaImage {
    let (sw, sh) = src.dimensions();
    if sw == 0 || sh == 0 || dst_w == 0 || dst_h == 0 {
        return RgbaImage::new(dst_w, dst_h);
    }
    if sw == dst_w && sh == dst_h {
        return src.clone();
    }
    let mut out = RgbaImage::new(dst_w, dst_h);
    for y in 0..dst_h {
        let sy = (((y as f32 + 0.5) * (sh as f32) / (dst_h as f32)).floor() as u32)
            .min(sh.saturating_sub(1));
        for x in 0..dst_w {
            let sx = (((x as f32 + 0.5) * (sw as f32) / (dst_w as f32)).floor() as u32)
                .min(sw.saturating_sub(1));
            out.put_pixel(x, y, *src.get_pixel(sx, sy));
        }
    }
    out
}

/// Tier 2 deterministic blueprint baker:
/// - Uses blueprint `ElevationBand`s as the **single source of truth** for macro height & normals.
/// - Resamples the externally de-lit AI 2D image via virtual-pixel center sampling.
/// - Applies hard alpha threshold cleanup + dynamic range clamping.
/// - Overlays restrained high-frequency micro-relief normals (`<= 0.18` weight).
/// - Splits `is_canopy == false` bands into `body` and `is_canopy == true` bands into `canopy`.
pub fn bake_tier2_blueprint(
    bp: &Blueprint25D,
    ai_delit_img: &RgbaImage,
    alpha_threshold: u8,
) -> EngineResult<(RawSurface25D, Option<RawSurface25D>)> {
    bp.validate()?;
    if ai_delit_img.width() == 0 || ai_delit_img.height() == 0 {
        return Err(EngineError::InvalidAssetInput {
            path: bp.key.clone(),
            reason: format!(
                "AI de-lit input image has zero dimensions {}x{}",
                ai_delit_img.width(),
                ai_delit_img.height()
            ),
        });
    }
    let w = bp.canvas_width;
    let h = bp.canvas_height;
    let resampled = center_resample_to_grid(ai_delit_img, w, h);
    let total = (w as usize) * (h as usize);

    let mut body_albedo = vec![[0u8; 4]; total];
    let mut body_height = vec![0u8; total];
    let mut body_mat = vec![0u8; total];
    let mut body_group = vec![SemanticGroup::Default; total];
    let mut body_solid = vec![false; total];

    let mut has_canopy = false;
    let mut canopy_albedo = vec![[0u8; 4]; total];
    let mut canopy_height = vec![0u8; total];
    let mut canopy_mat = vec![0u8; total];
    let mut canopy_group = vec![SemanticGroup::Default; total];
    let mut canopy_solid = vec![false; total];

    // Populate macro height & semantic channels strictly from Blueprint bands.
    for band in &bp.bands {
        let x1 = band.x.saturating_add(band.width).min(w);
        let y1 = band.y.saturating_add(band.height).min(h);
        let span_y = (band.height.saturating_sub(1)).max(1) as f32;
        for y in band.y..y1 {
            let t_top = 1.0 - ((y - band.y) as f32 / span_y).clamp(0.0, 1.0);
            let h_val = (band.base_h as f32 + (band.top_h as f32 - band.base_h as f32) * t_top)
                .clamp(1.0, 255.0)
                .round() as u8;
            for x in band.x..x1 {
                let idx = (y as usize) * (w as usize) + (x as usize);
                let raw_px = resampled.get_pixel(x, y).0;
                if raw_px[3] == 0 || raw_px[3] < alpha_threshold {
                    continue;
                }
                let clamped_rgb = clamp_albedo_dynamic_range([raw_px[0], raw_px[1], raw_px[2]]);
                let px = [clamped_rgb[0], clamped_rgb[1], clamped_rgb[2], 255];

                if band.is_canopy {
                    if h_val >= canopy_height[idx] {
                        has_canopy = true;
                        canopy_albedo[idx] = px;
                        canopy_height[idx] = h_val;
                        canopy_mat[idx] = band.material_id;
                        canopy_group[idx] = band.semantic_group;
                        canopy_solid[idx] = true;
                    }
                } else if h_val >= body_height[idx] {
                    body_albedo[idx] = px;
                    body_height[idx] = h_val;
                    body_mat[idx] = band.material_id;
                    body_group[idx] = band.semantic_group;
                    body_solid[idx] = true;
                }
            }
        }
    }

    let body_macro_n = compute_normals_from_height(w, h, &body_height, &body_solid, 2.6);
    let body_normal = blend_micro_relief_normals(w, h, &body_albedo, &body_solid, &body_macro_n, 0.16);

    let body = RawSurface25D {
        width: w,
        height: h,
        albedo_rgba: body_albedo,
        normal_rg: body_normal,
        mat_id: body_mat,
        emissive_flags: vec![0; total],
        height_u8: body_height,
        semantic_group: body_group,
        pivot_px: bp.pivot_px,
        height_scale: bp.height_scale,
    };

    let canopy = if has_canopy {
        let c_macro_n = compute_normals_from_height(w, h, &canopy_height, &canopy_solid, 2.6);
        let c_normal =
            blend_micro_relief_normals(w, h, &canopy_albedo, &canopy_solid, &c_macro_n, 0.16);
        Some(RawSurface25D {
            width: w,
            height: h,
            albedo_rgba: canopy_albedo,
            normal_rg: c_normal,
            mat_id: canopy_mat,
            emissive_flags: vec![0; total],
            height_u8: canopy_height,
            semantic_group: canopy_group,
            pivot_px: bp.pivot_px,
            height_scale: bp.height_scale,
        })
    } else {
        None
    };

    Ok((body, canopy))
}

/// Clamps albedo luminance into `[0.06, 0.92]` to avoid pitch-black crushed shadows or clipped white
/// highlights before 2.5D dynamic relighting.
fn clamp_albedo_dynamic_range(rgb: [u8; 3]) -> [u8; 3] {
    [
        rgb[0].clamp(16, 236),
        rgb[1].clamp(16, 236),
        rgb[2].clamp(16, 236),
    ]
}

fn blend_micro_relief_normals(
    w: u32,
    h: u32,
    albedo: &[[u8; 4]],
    solid: &[bool],
    macro_rg: &[[u8; 2]],
    weight: f32,
) -> Vec<[u8; 2]> {
    let wi = w as i32;
    let hi = h as i32;
    let luma = |x: i32, y: i32| -> f32 {
        let cx = x.clamp(0, wi - 1) as usize;
        let cy = y.clamp(0, hi - 1) as usize;
        let p = albedo[cy * (w as usize) + cx];
        (0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32) / 255.0
    };

    let w_clamped = weight.clamp(0.0, 0.18);
    let mut out = Vec::with_capacity((w as usize) * (h as usize));
    for y in 0..hi {
        for x in 0..wi {
            let idx = (y as usize) * (w as usize) + (x as usize);
            if !solid[idx] {
                out.push(macro_rg[idx]);
                continue;
            }
            let macro_n = decode_oct_normal_rg8(macro_rg[idx]);
            let gx = luma(x + 1, y) - luma(x - 1, y);
            let gy = luma(x, y + 1) - luma(x, y - 1);
            let micro = Vec3::new(-gx * w_clamped, -gy * w_clamped, 0.0);
            let blended = (macro_n + micro).normalize_or_zero();
            out.push(encode_oct_normal_rg8(blended));
        }
    }
    out
}
