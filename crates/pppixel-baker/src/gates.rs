use glam::Vec3;
use image::{Rgba, RgbaImage};
use pppixel_core::{
    decode_oct_normal_rg8, Collider2D, EngineError, EngineResult, LightingGrade, StyleDnaV5,
};

use crate::RawSurface25D;

#[derive(Debug, Clone)]
pub struct GateThresholds {
    /// Max allowed fraction of semi-transparent fringe pixels (`1 <= alpha < 128`).
    pub max_alpha_fringe_ratio: f32,
    /// Max allowed sub-pixel mixel mismatch energy on pre-resampled source images.
    pub max_mixel_energy: f32,
    /// Max allowed low-frequency luminance std-dev across opaque pixels (catches baked heavy shadows).
    pub max_lighting_luma_stddev: f32,
}

impl Default for GateThresholds {
    fn default() -> Self {
        Self {
            max_alpha_fringe_ratio: 0.12,
            max_mixel_energy: 0.35,
            max_lighting_luma_stddev: 0.34,
        }
    }
}

#[derive(Debug, Clone)]
pub struct QualityGateReport {
    pub alpha_fringe_ratio: f32,
    pub mixel_energy: f32,
    pub lighting_luma_stddev: f32,
}

/// Runs deterministic asset quality gates (`AlphaFringeGate`, `MixelAlignmentGate`, `LightingVarianceGate`).
pub fn evaluate_asset_gates(
    asset_id: &str,
    raw_source: Option<&RgbaImage>,
    body: &RawSurface25D,
    canopy: Option<&RawSurface25D>,
    alpha_threshold: u8,
    thresholds: &GateThresholds,
) -> EngineResult<QualityGateReport> {
    let (alpha_fringe_ratio, mixel_energy) = if let Some(src) = raw_source {
        (
            measure_alpha_fringe(src, alpha_threshold),
            measure_mixel_energy(src, body.width, body.height, alpha_threshold),
        )
    } else {
        (0.0, 0.0)
    };

    if alpha_fringe_ratio > thresholds.max_alpha_fringe_ratio {
        return Err(EngineError::QualityGateFailed {
            gate: "AlphaFringeGate".to_string(),
            asset_id: asset_id.to_string(),
            detail: format!(
                "semi-transparent fringe ratio {:.3} exceeds limit {:.3}; apply hard alpha cutoff",
                alpha_fringe_ratio, thresholds.max_alpha_fringe_ratio
            ),
        });
    }
    if mixel_energy > thresholds.max_mixel_energy {
        return Err(EngineError::QualityGateFailed {
            gate: "MixelAlignmentGate".to_string(),
            asset_id: asset_id.to_string(),
            detail: format!(
                "sub-pixel mixel energy {:.3} exceeds limit {:.3}; re-generate on integer pixel grid",
                mixel_energy, thresholds.max_mixel_energy
            ),
        });
    }

    let lighting_luma_stddev = measure_lighting_stddev(body, canopy, alpha_threshold);
    if lighting_luma_stddev > thresholds.max_lighting_luma_stddev {
        return Err(EngineError::QualityGateFailed {
            gate: "LightingVarianceGate".to_string(),
            asset_id: asset_id.to_string(),
            detail: format!(
                "albedo luminance stddev {:.3} exceeds limit {:.3}; run external de-lighting pass",
                lighting_luma_stddev, thresholds.max_lighting_luma_stddev
            ),
        });
    }

    Ok(QualityGateReport {
        alpha_fringe_ratio,
        mixel_energy,
        lighting_luma_stddev,
    })
}

pub fn check_vram_budget(asset_id: &str, used_bytes: u64, budget_bytes: u64) -> EngineResult<()> {
    if used_bytes > budget_bytes {
        return Err(EngineError::QualityGateFailed {
            gate: "VramBudgetGate".to_string(),
            asset_id: asset_id.to_string(),
            detail: format!(
                "atlas VRAM {} bytes exceeds budget {} bytes",
                used_bytes, budget_bytes
            ),
        });
    }
    Ok(())
}

fn measure_alpha_fringe(img: &RgbaImage, alpha_threshold: u8) -> f32 {
    let mut semi = 0u64;
    let mut non_empty = 0u64;
    for px in img.pixels() {
        let a = px.0[3];
        if a > 0 {
            non_empty += 1;
            if a < alpha_threshold {
                semi += 1;
            }
        }
    }
    if non_empty == 0 {
        0.0
    } else {
        semi as f32 / non_empty as f32
    }
}

/// Measures average intra-block RGB deviation when downscaling `src` onto `(target_w, target_h)`.
/// Uses exact floating-point virtual-pixel footprints matching `center_resample_to_grid` so both
/// integer (`>= 2x`) and fractional (`(1x, 2x)` or non-integer `> 2x`) mixel misalignment are detected.
fn measure_mixel_energy(
    src: &RgbaImage,
    target_w: u32,
    target_h: u32,
    alpha_threshold: u8,
) -> f32 {
    let (sw, sh) = src.dimensions();
    if sw == 0 || sh == 0 || target_w == 0 || target_h == 0 {
        return 0.0;
    }
    if sw <= target_w && sh <= target_h {
        return 0.0;
    }
    let scale_x = sw as f32 / target_w as f32;
    let scale_y = sh as f32 / target_h as f32;
    let mut energy_sum = 0.0f32;
    let mut blocks = 0u64;
    for ty in 0..target_h {
        let fy0 = ty as f32 * scale_y;
        let fy1 = (ty + 1) as f32 * scale_y;
        let iy0 = (fy0.floor() as u32).min(sh - 1);
        let iy1 = (fy1.ceil() as u32).saturating_sub(1).max(iy0).min(sh - 1);
        let cy = (((ty as f32 + 0.5) * scale_y).floor() as u32).min(sh - 1);
        for tx in 0..target_w {
            let fx0 = tx as f32 * scale_x;
            let fx1 = (tx + 1) as f32 * scale_x;
            let ix0 = (fx0.floor() as u32).min(sw - 1);
            let ix1 = (fx1.ceil() as u32).saturating_sub(1).max(ix0).min(sw - 1);
            let cx = (((tx as f32 + 0.5) * scale_x).floor() as u32).min(sw - 1);
            let center = src.get_pixel(cx, cy).0;
            if center[3] == 0 || center[3] < alpha_threshold {
                continue;
            }
            let mut dev = 0.0f32;
            let mut count = 0.0f32;
            for sy in iy0..=iy1 {
                for sx in ix0..=ix1 {
                    if sx == cx && sy == cy {
                        continue;
                    }
                    let p = src.get_pixel(sx, sy).0;
                    let rgb_dev = ((p[0] as f32 - center[0] as f32).abs()
                        + (p[1] as f32 - center[1] as f32).abs()
                        + (p[2] as f32 - center[2] as f32).abs())
                        / (3.0 * 255.0);
                    let alpha_dev = (p[3] as f32 - center[3] as f32).abs() / 255.0;
                    dev += rgb_dev.max(alpha_dev);
                    count += 1.0;
                }
            }
            if count > 0.0 {
                energy_sum += dev / count;
                blocks += 1;
            }
        }
    }
    if blocks == 0 {
        0.0
    } else {
        energy_sum / blocks as f32
    }
}

fn measure_lighting_stddev(
    body: &RawSurface25D,
    canopy: Option<&RawSurface25D>,
    alpha_threshold: u8,
) -> f32 {
    let mut sum = 0.0f64;
    let mut sum_sq = 0.0f64;
    let mut count = 0u64;
    for surf in std::iter::once(body).chain(canopy) {
        for &px in &surf.albedo_rgba {
            if px[3] == 0 || px[3] < alpha_threshold {
                continue;
            }
            let luma = (0.2126 * px[0] as f64 + 0.7152 * px[1] as f64 + 0.0722 * px[2] as f64)
                / 255.0;
            sum += luma;
            sum_sq += luma * luma;
            count += 1;
        }
    }
    if count < 2 {
        return 0.0;
    }
    let mean = sum / count as f64;
    let var = (sum_sq / count as f64 - mean * mean).max(0.0);
    var.sqrt() as f32
}

/// Renders a 4-panel horizontal diagnostic PNG:
/// `[Albedo | Continuous Normal | Height | Canopy+Body+Collider Overlay]`.
pub fn render_diagnostic_sheet(
    body: &RawSurface25D,
    canopy: Option<&RawSurface25D>,
    collider: Option<Collider2D>,
) -> RgbaImage {
    let w = body.width;
    let h = body.height;
    if w == 0 || h == 0 {
        return RgbaImage::new(w.max(1) * 4, h.max(1));
    }
    let mut sheet = RgbaImage::from_pixel(w * 4, h, Rgba([18, 20, 26, 255]));
    let canopy_matched = canopy.filter(|c| c.width == w && c.height == h);

    for y in 0..h {
        for x in 0..w {
            let idx = (y as usize) * (w as usize) + (x as usize);
            let c_solid = canopy_matched.is_some_and(|c| c.albedo_rgba[idx][3] >= 128);
            let b_solid = body.albedo_rgba[idx][3] >= 128;

            let (albedo, n_rg, h_val, split_col) = if c_solid {
                let c = canopy_matched.unwrap();
                (c.albedo_rgba[idx], c.normal_rg[idx], c.height_u8[idx], [245, 145, 55, 255])
            } else if b_solid {
                (
                    body.albedo_rgba[idx],
                    body.normal_rg[idx],
                    body.height_u8[idx],
                    [75, 180, 225, 255],
                )
            } else {
                continue;
            };

            sheet.put_pixel(x, y, Rgba(albedo));
            let n = decode_oct_normal_rg8(n_rg);
            let n_rgb = [
                ((n.x * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8,
                ((n.y * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8,
                ((n.z * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8,
                255,
            ];
            sheet.put_pixel(w + x, y, Rgba(n_rgb));
            sheet.put_pixel(w * 2 + x, y, Rgba([h_val, h_val, h_val, 255]));
            sheet.put_pixel(w * 3 + x, y, Rgba(split_col));
        }
    }

    // Overlay green footprint collider outline centered on `body.pivot_px` on panel 4.
    if let Some(col) = collider {
        let ppu = 32.0f32;
        let y_scale = 0.707f32;
        let px = body.pivot_px[0];
        let py = body.pivot_px[1];
        let outline = Rgba([95, 245, 110, 255]);
        match col {
            Collider2D::Aabb { half_extents } => {
                let rx = (half_extents[0] * ppu).round().max(1.0) as i32;
                let ry = (half_extents[1] * ppu * y_scale).round().max(1.0) as i32;
                let x0 = (px.round() as i32 - rx).clamp(0, w as i32 - 1);
                let x1 = (px.round() as i32 + rx).clamp(0, w as i32 - 1);
                let y0 = (py.round() as i32 - ry).clamp(0, h as i32 - 1);
                let y1 = (py.round() as i32 + ry).clamp(0, h as i32 - 1);
                for x in x0..=x1 {
                    sheet.put_pixel(w * 3 + x as u32, y0 as u32, outline);
                    sheet.put_pixel(w * 3 + x as u32, y1 as u32, outline);
                }
                for y in y0..=y1 {
                    sheet.put_pixel(w * 3 + x0 as u32, y as u32, outline);
                    sheet.put_pixel(w * 3 + x1 as u32, y as u32, outline);
                }
            }
            Collider2D::Circle { radius } => {
                let rx = (radius * ppu).max(1.0);
                let ry = (radius * ppu * y_scale).max(1.0);
                for y in 0..h {
                    for x in 0..w {
                        let dx = (x as f32 - px) / rx;
                        let dy = (y as f32 - py) / ry;
                        let d = (dx * dx + dy * dy).sqrt();
                        if (d - 1.0).abs() <= 0.12 {
                            sheet.put_pixel(w * 3 + x, y, outline);
                        }
                    }
                }
            }
            Collider2D::None => {}
        }
    }
    sheet
}

#[derive(Debug, Clone)]
pub struct PreviewSpritePlacement<'a> {
    pub body: &'a RawSurface25D,
    pub canopy: Option<&'a RawSurface25D>,
    pub dst_x: i32,
    pub dst_y: i32,
    pub base_z: f32,
    pub is_hero: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct PreviewPointLight {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub color_rgb: [f32; 3],
    pub radius: f32,
    pub intensity: f32,
}

/// Zero-GPU deterministic CPU 2.5D relighting synthesizer for Gate 1 visual acceptance:
/// composites ground + harbor water SSR + baked building (`body` + `canopy` Bayer dither reveal)
/// + Aseprite hero sprite under identical continuous normal lighting & 12-step height-field shadows.
pub fn render_cpu_25d_relight_preview(
    stage_w: u32,
    stage_h: u32,
    water_start_y: u32,
    style: &StyleDnaV5,
    sprites: &[PreviewSpritePlacement<'_>],
    lights: &[PreviewPointLight],
) -> RgbaImage {
    let total = (stage_w as usize) * (stage_h as usize);
    let mut albedo = vec![[0u8; 4]; total];
    let mut normals = vec![Vec3::Z; total];
    let mut world_h = vec![0.0f32; total];
    let mut depth_key = vec![-1e6f32; total];
    let mut emissive = vec![0.0f32; total];
    let mut is_water = vec![false; total];

    // 1. Cobble ground & harbor water strip.
    for y in 0..stage_h {
        for x in 0..stage_w {
            let idx = (y as usize) * (stage_w as usize) + (x as usize);
            if y >= water_start_y {
                is_water[idx] = true;
                let wave = ((x as f32 * 0.22 + y as f32 * 0.35).sin() * 0.5 + 0.5) * 14.0;
                albedo[idx] = [
                    (20.0 + wave * 0.4) as u8,
                    (46.0 + wave * 0.8) as u8,
                    (68.0 + wave) as u8,
                    255,
                ];
                normals[idx] = Vec3::new(
                    (x as f32 * 0.31).sin() * 0.08,
                    (y as f32 * 0.43).cos() * 0.12,
                    0.99,
                )
                .normalize();
                world_h[idx] = 0.0;
                depth_key[idx] = -100.0;
            } else {
                let tile_x = (x / 16) as i32;
                let tile_y = (y / 16) as i32;
                let checker = ((tile_x + tile_y) & 1) as u8;
                let mortar = (x % 16 == 0 || y % 16 == 0) as u8;
                let base = 88u8 - checker * 8 - mortar * 18;
                albedo[idx] = [base + 8, base + 4, base.saturating_sub(4), 255];
                normals[idx] = Vec3::new(0.0, 0.0, 1.0);
                world_h[idx] = 0.08;
                depth_key[idx] = -50.0;
            }
        }
    }

    let hero_center = sprites
        .iter()
        .find(|s| s.is_hero)
        .map(|s| (s.dst_x as f32 + s.body.width as f32 * 0.5, s.dst_y as f32 + s.body.height as f32 * 0.5));

    // 2. Rasterize `body` submeshes into unified 2.5D G-Buffer.
    for sp in sprites {
        raster_submesh(
            sp.body,
            sp.dst_x,
            sp.dst_y,
            sp.base_z,
            false,
            None,
            stage_w,
            stage_h,
            &mut albedo,
            &mut normals,
            &mut world_h,
            &mut depth_key,
            &mut emissive,
        );
    }
    // 3. Rasterize `canopy` submeshes with Bayer 4x4 dither reveal around hero.
    for sp in sprites {
        if let Some(canopy) = sp.canopy {
            raster_submesh(
                canopy,
                sp.dst_x,
                sp.dst_y,
                sp.base_z,
                true,
                hero_center,
                stage_w,
                stage_h,
                &mut albedo,
                &mut normals,
                &mut world_h,
                &mut depth_key,
                &mut emissive,
            );
        }
    }

    // 4. Resolve directional sun + 12-step height-field soft shadow + point lights.
    let grade: &LightingGrade = style.active_grade();
    let sun_dir = Vec3::from_array(grade.sun_dir).normalize_or_zero();
    let mut lit = vec![[0u8; 4]; total];

    for y in 0..stage_h {
        for x in 0..stage_w {
            let idx = (y as usize) * (stage_w as usize) + (x as usize);
            let base = albedo[idx];
            let n = normals[idx];
            let h0 = world_h[idx];

            // 12-step screen-space height-field shadow march toward sun.
            let mut vis = 1.0f32;
            if !is_water[idx] {
                let step_x = sun_dir.x * 1.5;
                let step_y = sun_dir.y * 1.5;
                let step_z = sun_dir.z.max(0.15) * 0.14;
                for step in 1..=12 {
                    let sx = (x as f32 + step_x * step as f32).round() as i32;
                    let sy = (y as f32 + step_y * step as f32).round() as i32;
                    if sx < 0 || sy < 0 || sx >= stage_w as i32 || sy >= stage_h as i32 {
                        break;
                    }
                    let sh = world_h[(sy as usize) * (stage_w as usize) + (sx as usize)];
                    if sh > h0 + step_z * step as f32 + 0.06 {
                        vis = 0.28;
                        break;
                    }
                }
            }

            let ndotl = n.dot(sun_dir).max(0.0);
            let mut light_rgb = [
                grade.ambient_color[0] * grade.ambient_intensity
                    + grade.sun_color[0] * grade.sun_intensity * ndotl * vis,
                grade.ambient_color[1] * grade.ambient_intensity
                    + grade.sun_color[1] * grade.sun_intensity * ndotl * vis,
                grade.ambient_color[2] * grade.ambient_intensity
                    + grade.sun_color[2] * grade.sun_intensity * ndotl * vis,
            ];
            if vis < 0.5 {
                for c in 0..3 {
                    light_rgb[c] = light_rgb[c] * 0.72 + grade.shadow_tint[c] * 0.28;
                }
            }

            for pl in lights {
                let lv = Vec3::new(pl.x - x as f32, pl.y - y as f32, (pl.z - h0) * 18.0);
                let dist = lv.length();
                if dist < pl.radius {
                    let atten = (1.0 - dist / pl.radius).powi(2) * pl.intensity;
                    let p_ndotl = n.dot(lv.normalize_or_zero()).max(0.15);
                    for c in 0..3 {
                        light_rgb[c] += pl.color_rgb[c] * atten * p_ndotl;
                    }
                }
            }

            let em = emissive[idx];
            let out_r = ((base[0] as f32 / 255.0) * (light_rgb[0] + em * 1.4))
                .clamp(0.0, 1.0)
                * 255.0;
            let out_g = ((base[1] as f32 / 255.0) * (light_rgb[1] + em * 1.4))
                .clamp(0.0, 1.0)
                * 255.0;
            let out_b = ((base[2] as f32 / 255.0) * (light_rgb[2] + em * 1.4))
                .clamp(0.0, 1.0)
                * 255.0;
            lit[idx] = [out_r.round() as u8, out_g.round() as u8, out_b.round() as u8, 255];
        }
    }

    // 5. Simple generalized water SSR pass over `water_start_y..stage_h`.
    let mut out_img = RgbaImage::new(stage_w, stage_h);
    for y in 0..stage_h {
        for x in 0..stage_w {
            let idx = (y as usize) * (stage_w as usize) + (x as usize);
            if !is_water[idx] {
                out_img.put_pixel(x, y, Rgba(lit[idx]));
                continue;
            }
            let dy = (y - water_start_y) as i32;
            let ripple_dx = ((y as f32 * 0.45 + x as f32 * 0.12).sin() * 1.6).round() as i32;
            let src_y = (water_start_y as i32 - 1 - (dy as f32 * 0.85) as i32).clamp(0, stage_h as i32 - 1) as u32;
            let src_x = (x as i32 + ripple_dx).clamp(0, stage_w as i32 - 1) as u32;
            let refl = lit[(src_y as usize) * (stage_w as usize) + (src_x as usize)];
            let base = lit[idx];
            let fade = (1.0 - (dy as f32 / (stage_h - water_start_y).max(1) as f32)).clamp(0.15, 0.72);
            let blended = [
                ((base[0] as f32 * (1.0 - fade) + refl[0] as f32 * fade).round()) as u8,
                ((base[1] as f32 * (1.0 - fade) + refl[1] as f32 * fade).round()) as u8,
                ((base[2] as f32 * (1.0 - fade) + refl[2] as f32 * fade).round()) as u8,
                255,
            ];
            out_img.put_pixel(x, y, Rgba(blended));
        }
    }
    out_img
}

#[allow(clippy::too_many_arguments)]
fn raster_submesh(
    surf: &RawSurface25D,
    dst_x: i32,
    dst_y: i32,
    base_z: f32,
    is_canopy: bool,
    hero_center: Option<(f32, f32)>,
    stage_w: u32,
    stage_h: u32,
    albedo: &mut [[u8; 4]],
    normals: &mut [Vec3],
    world_h: &mut [f32],
    depth_key: &mut [f32],
    emissive: &mut [f32],
) {
    const BAYER4: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
    let foot_y = dst_y as f32 + surf.pivot_px[1];
    for sy in 0..surf.height {
        let gy = dst_y + sy as i32;
        if gy < 0 || gy >= stage_h as i32 {
            continue;
        }
        for sx in 0..surf.width {
            let gx = dst_x + sx as i32;
            if gx < 0 || gx >= stage_w as i32 {
                continue;
            }
            let s_idx = (sy as usize) * (surf.width as usize) + (sx as usize);
            let px = surf.albedo_rgba[s_idx];
            if px[3] < 128 {
                continue;
            }
            // Bayer 4x4 canopy dither reveal if hero stands near/behind canopy.
            if is_canopy {
                if let Some((hx, hy)) = hero_center {
                    let dist = ((gx as f32 - hx).hypot(gy as f32 - hy)) / 22.0;
                    if dist < 1.0 {
                        let b = BAYER4[((gy as usize & 3) * 4) + (gx as usize & 3)] as f32 / 16.0;
                        if b > dist * 0.75 {
                            continue;
                        }
                    }
                }
            }
            let wh = base_z + (surf.height_u8[s_idx] as f32 / 255.0) * surf.height_scale;
            let dk = foot_y + wh * 8.0 + if is_canopy { 6.0 } else { 0.0 };
            let g_idx = (gy as usize) * (stage_w as usize) + (gx as usize);
            if dk >= depth_key[g_idx] {
                depth_key[g_idx] = dk;
                albedo[g_idx] = px;
                normals[g_idx] = decode_oct_normal_rg8(surf.normal_rg[s_idx]);
                world_h[g_idx] = wh;
                emissive[g_idx] = surf.emissive_flags[s_idx] as f32 / 255.0;
            }
        }
    }
}
