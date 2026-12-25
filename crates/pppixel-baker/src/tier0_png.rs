use glam::Vec3;
use image::RgbaImage;
use pppixel_core::{
    encode_oct_normal_rg8, Collider2D, EngineError, EngineResult, SemanticGroup,
};

use crate::RawSurface25D;

/// Tier 0 deterministic single-PNG baker:
/// derives bevel `height_u8` from silhouette distance field, computes continuous octahedral `RG8`
/// normals, extracts bottom-center foot pivot, and computes a tight AABB 2D collider.
pub fn build_tier0_surface(
    img: &RgbaImage,
    alpha_threshold: u8,
    group: SemanticGroup,
    mat_id: u8,
    height_scale: f32,
    pixels_per_unit: f32,
) -> EngineResult<(RawSurface25D, Collider2D)> {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return Err(EngineError::InvalidAssetInput {
            path: "<tier0_png>".to_string(),
            reason: "image dimensions must be non-zero".to_string(),
        });
    }
    let total = (w as usize) * (h as usize);
    let mut albedo_rgba = Vec::with_capacity(total);
    let mut solid = vec![false; total];

    let mut min_x = w;
    let mut max_x = 0u32;
    let mut min_y = h;
    let mut max_y = 0u32;
    let mut any_solid = false;

    for y in 0..h {
        for x in 0..w {
            let px = img.get_pixel(x, y).0;
            let idx = (y as usize) * (w as usize) + (x as usize);
            if px[3] > 0 && px[3] >= alpha_threshold {
                solid[idx] = true;
                albedo_rgba.push([px[0], px[1], px[2], 255]);
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
                any_solid = true;
            } else {
                albedo_rgba.push([0, 0, 0, 0]);
            }
        }
    }

    // Two-pass deterministic Chamfer distance transform from silhouette boundary.
    let mut dist = vec![0.0f32; total];
    let inf = (w + h) as f32;
    for i in 0..total {
        dist[i] = if solid[i] { inf } else { 0.0 };
    }
    for y in 0..h as usize {
        for x in 0..w as usize {
            let idx = y * (w as usize) + x;
            if !solid[idx] {
                continue;
            }
            let mut d = if x == 0 || y == 0 || x + 1 == w as usize || y + 1 == h as usize {
                1.0
            } else {
                dist[idx]
            };
            if x > 0 {
                d = d.min(dist[idx - 1] + 1.0);
            }
            if y > 0 {
                d = d.min(dist[idx - w as usize] + 1.0);
            }
            if x > 0 && y > 0 {
                d = d.min(dist[idx - w as usize - 1] + std::f32::consts::SQRT_2);
            }
            if x + 1 < w as usize && y > 0 {
                d = d.min(dist[idx - w as usize + 1] + std::f32::consts::SQRT_2);
            }
            dist[idx] = d;
        }
    }
    for y in (0..h as usize).rev() {
        for x in (0..w as usize).rev() {
            let idx = y * (w as usize) + x;
            if !solid[idx] {
                continue;
            }
            let mut d = dist[idx];
            if x + 1 < w as usize {
                d = d.min(dist[idx + 1] + 1.0);
            }
            if y + 1 < h as usize {
                d = d.min(dist[idx + w as usize] + 1.0);
            }
            if x + 1 < w as usize && y + 1 < h as usize {
                d = d.min(dist[idx + w as usize + 1] + std::f32::consts::SQRT_2);
            }
            if x > 0 && y + 1 < h as usize {
                d = d.min(dist[idx + w as usize - 1] + std::f32::consts::SQRT_2);
            }
            dist[idx] = d;
        }
    }

    let max_dist = dist
        .iter()
        .copied()
        .fold(1.0f32, f32::max)
        .clamp(1.0, 12.0);
    let mut height_u8 = vec![0u8; total];
    for y in 0..h as usize {
        for x in 0..w as usize {
            let idx = y * (w as usize) + x;
            if !solid[idx] {
                continue;
            }
            // Combine rounded silhouette bevel with gentle vertical ramp (higher near top of sprite).
            let bevel = (dist[idx] / max_dist).clamp(0.0, 1.0).sqrt();
            let vertical_ramp = if any_solid && max_y > min_y {
                1.0 - ((y as f32 - min_y as f32) / (max_y - min_y) as f32).clamp(0.0, 1.0)
            } else {
                0.5
            };
            let combined = (bevel * 0.45 + vertical_ramp * 0.55).clamp(0.02, 1.0);
            height_u8[idx] = (combined * 255.0).round() as u8;
        }
    }

    let normal_rg = compute_normals_from_height(w, h, &height_u8, &solid, 2.2);

    let pivot_px = if any_solid {
        [(min_x + max_x) as f32 * 0.5, max_y as f32]
    } else {
        [w as f32 * 0.5, h as f32]
    };
    let collider = if any_solid {
        let half_w = ((max_x - min_x + 1) as f32 * 0.5 / pixels_per_unit.max(1.0)).max(0.15);
        let half_h = (half_w * 0.55).max(0.15);
        Collider2D::Aabb {
            half_extents: [half_w, half_h],
        }
    } else {
        Collider2D::None
    };

    let surface = RawSurface25D {
        width: w,
        height: h,
        albedo_rgba,
        normal_rg,
        mat_id: vec![mat_id; total],
        emissive_flags: vec![0; total],
        height_u8,
        semantic_group: vec![group; total],
        pivot_px,
        height_scale,
    };
    Ok((surface, collider))
}

/// Computes continuous octahedral `RG8` normals from a 2D height field via Sobel gradients.
pub fn compute_normals_from_height(
    w: u32,
    h: u32,
    height_u8: &[u8],
    solid: &[bool],
    strength: f32,
) -> Vec<[u8; 2]> {
    let wi = w as i32;
    let hi = h as i32;
    let sample_h = |x: i32, y: i32| -> f32 {
        let cx = x.clamp(0, wi - 1) as usize;
        let cy = y.clamp(0, hi - 1) as usize;
        height_u8[cy * (w as usize) + cx] as f32 / 255.0
    };

    let mut out = Vec::with_capacity((w as usize) * (h as usize));
    for y in 0..hi {
        for x in 0..wi {
            let idx = (y as usize) * (w as usize) + (x as usize);
            if !solid[idx] {
                out.push(encode_oct_normal_rg8(Vec3::Z));
                continue;
            }
            let tl = sample_h(x - 1, y - 1);
            let tc = sample_h(x, y - 1);
            let tr = sample_h(x + 1, y - 1);
            let ml = sample_h(x - 1, y);
            let mr = sample_h(x + 1, y);
            let bl = sample_h(x - 1, y + 1);
            let bc = sample_h(x, y + 1);
            let br = sample_h(x + 1, y + 1);

            let dx = (tr + 2.0 * mr + br) - (tl + 2.0 * ml + bl);
            let dy = (bl + 2.0 * bc + br) - (tl + 2.0 * tc + tr);
            let n = Vec3::new(-dx * strength, -dy * strength, 1.0).normalize_or_zero();
            out.push(encode_oct_normal_rg8(n));
        }
    }
    out
}
