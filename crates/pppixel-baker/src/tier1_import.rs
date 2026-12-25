use std::collections::BTreeMap;

use asefile::AsepriteFile;
use glam::Vec3;
use image::RgbaImage;
use pppixel_core::{
    encode_oct_normal_rg8, AnimAssetSet, AnimClip, AnimFrame, AnimFrameEvent, AtlasRect,
    Collider2D, EngineError, EngineResult, Facing8, FacingMode, MultiLayerTileMap, SemanticGroup,
    SocketDef, SocketPose, TileChunk, TileLayer,
};
use serde::Deserialize;

use crate::tier0_png::compute_normals_from_height;
use crate::RawSurface25D;

#[derive(Debug, Clone)]
pub struct SidecarInputs<'a> {
    pub albedo: &'a RgbaImage,
    pub normal: Option<&'a RgbaImage>,
    pub height: Option<&'a RgbaImage>,
    pub material: Option<&'a RgbaImage>,
    pub emissive: Option<&'a RgbaImage>,
    pub canopy_mask: Option<&'a RgbaImage>,
    /// Optional independent RGBA artwork layer for overhanging canopy (used by Aseprite `"canopy"` layers).
    pub canopy_artwork: Option<&'a RgbaImage>,
    pub alpha_threshold: u8,
    pub height_scale: f32,
    pub default_group: SemanticGroup,
}

/// Tier 1A: builds `body` (+ optional `canopy`) surfaces from `albedo.png` and optional sidecar masks.
pub fn build_tier1_sidecar(
    inputs: &SidecarInputs<'_>,
) -> EngineResult<(RawSurface25D, Option<RawSurface25D>)> {
    let (w, h) = inputs.albedo.dimensions();
    if w == 0 || h == 0 {
        return Err(EngineError::InvalidAssetInput {
            path: "<albedo>".to_string(),
            reason: format!("albedo image has zero dimension {w}x{h}"),
        });
    }
    for (name, opt) in [
        ("normal", inputs.normal),
        ("height", inputs.height),
        ("material", inputs.material),
        ("emissive", inputs.emissive),
        ("canopy_mask", inputs.canopy_mask),
        ("canopy_artwork", inputs.canopy_artwork),
    ] {
        if let Some(img) = opt {
            if img.dimensions() != (w, h) {
                return Err(EngineError::InvalidAssetInput {
                    path: name.to_string(),
                    reason: format!(
                        "sidecar '{}' dimensions {:?} do not match albedo {:?}",
                        name,
                        img.dimensions(),
                        (w, h)
                    ),
                });
            }
        }
    }

    let total = (w as usize) * (h as usize);
    let mut body_albedo = vec![[0u8; 4]; total];
    let mut body_height = vec![0u8; total];
    let mut body_mat = vec![0u8; total];
    let mut body_emissive = vec![0u8; total];
    let mut body_group = vec![inputs.default_group; total];
    let mut body_solid = vec![false; total];

    let mut has_canopy = false;
    let mut canopy_albedo = vec![[0u8; 4]; total];
    let mut canopy_height = vec![0u8; total];
    let mut canopy_mat = vec![0u8; total];
    let mut canopy_emissive = vec![0u8; total];
    let mut canopy_group = vec![inputs.default_group; total];
    let mut canopy_solid = vec![false; total];

    let mut min_x = w;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut any_solid = false;

    for y in 0..h {
        for x in 0..w {
            let idx = (y as usize) * (w as usize) + (x as usize);
            let px = inputs.albedo.get_pixel(x, y).0;
            let h_val = inputs
                .height
                .map(|m| m.get_pixel(x, y).0[0])
                .unwrap_or_else(|| {
                    let t = 1.0 - (y as f32 / h.max(1) as f32);
                    (t * 200.0 + 32.0).clamp(1.0, 255.0).round() as u8
                });
            let mat_val = inputs.material.map(|m| m.get_pixel(x, y).0[0]).unwrap_or(0);
            let group_val = inputs
                .material
                .map(|m| SemanticGroup::from_u8(m.get_pixel(x, y).0[1]))
                .unwrap_or(inputs.default_group);
            let em_val = inputs.emissive.map(|m| m.get_pixel(x, y).0[0]).unwrap_or(0);

            // Independent canopy artwork layer (e.g., Aseprite `"canopy"`): preserves overhanging
            // canopy pixels even where `"albedo"` is transparent and preserves dark canopy RGB.
            if let Some(c_art) = inputs.canopy_artwork {
                let cpx = c_art.get_pixel(x, y).0;
                if cpx[3] > 0 && cpx[3] >= inputs.alpha_threshold {
                    has_canopy = true;
                    canopy_albedo[idx] = [cpx[0], cpx[1], cpx[2], 255];
                    canopy_height[idx] = h_val.max(1);
                    canopy_mat[idx] = mat_val;
                    canopy_emissive[idx] = em_val;
                    canopy_group[idx] = group_val;
                    canopy_solid[idx] = true;
                }
            }

            if px[3] == 0 || px[3] < inputs.alpha_threshold {
                continue;
            }
            any_solid = true;
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            max_y = max_y.max(y);

            let is_canopy = inputs
                .canopy_mask
                .is_some_and(|m| m.get_pixel(x, y).0[0] >= 128 && m.get_pixel(x, y).0[3] >= 128);

            if is_canopy {
                has_canopy = true;
                canopy_albedo[idx] = [px[0], px[1], px[2], 255];
                canopy_height[idx] = h_val.max(1);
                canopy_mat[idx] = mat_val;
                canopy_emissive[idx] = em_val;
                canopy_group[idx] = group_val;
                canopy_solid[idx] = true;
            } else {
                body_albedo[idx] = [px[0], px[1], px[2], 255];
                body_height[idx] = h_val.max(1);
                body_mat[idx] = mat_val;
                body_emissive[idx] = em_val;
                body_group[idx] = group_val;
                body_solid[idx] = true;
            }
        }
    }

    let smooth_body_h = bilateral_smooth_height(w, h, &body_height, &body_solid);
    let mut body_normal = compute_normals_from_height(w, h, &smooth_body_h, &body_solid, 2.8);
    if let Some(norm_img) = inputs.normal {
        apply_rgb_normal_override(w, h, norm_img, &body_solid, inputs.alpha_threshold, &mut body_normal);
    }
    let pivot_px = if any_solid {
        [(min_x + max_x) as f32 * 0.5, max_y as f32]
    } else {
        [w as f32 * 0.5, h as f32]
    };

    let body = RawSurface25D {
        width: w,
        height: h,
        albedo_rgba: body_albedo,
        normal_rg: body_normal,
        mat_id: body_mat,
        emissive_flags: body_emissive,
        height_u8: body_height,
        semantic_group: body_group,
        pivot_px,
        height_scale: inputs.height_scale,
    };

    let canopy = if has_canopy {
        let smooth_c_h = bilateral_smooth_height(w, h, &canopy_height, &canopy_solid);
        let mut canopy_normal = compute_normals_from_height(w, h, &smooth_c_h, &canopy_solid, 2.8);
        if let Some(norm_img) = inputs.normal {
            apply_rgb_normal_override(
                w,
                h,
                norm_img,
                &canopy_solid,
                inputs.alpha_threshold,
                &mut canopy_normal,
            );
        }
        Some(RawSurface25D {
            width: w,
            height: h,
            albedo_rgba: canopy_albedo,
            normal_rg: canopy_normal,
            mat_id: canopy_mat,
            emissive_flags: canopy_emissive,
            height_u8: canopy_height,
            semantic_group: canopy_group,
            pivot_px,
            height_scale: inputs.height_scale,
        })
    } else {
        None
    };

    Ok((body, canopy))
}

fn apply_rgb_normal_override(
    w: u32,
    h: u32,
    normal_img: &RgbaImage,
    solid: &[bool],
    alpha_threshold: u8,
    dst: &mut [[u8; 2]],
) {
    for y in 0..h {
        for x in 0..w {
            let idx = (y as usize) * (w as usize) + (x as usize);
            if !solid[idx] {
                continue;
            }
            let px = normal_img.get_pixel(x, y).0;
            if px[3] == 0 || px[3] < alpha_threshold {
                continue;
            }
            let n = Vec3::new(
                (px[0] as f32 / 255.0) * 2.0 - 1.0,
                (px[1] as f32 / 255.0) * 2.0 - 1.0,
                (px[2] as f32 / 255.0) * 2.0 - 1.0,
            );
            if n.length_squared() > 1e-6 {
                dst[idx] = encode_oct_normal_rg8(n.normalize());
            }
        }
    }
}

fn bilateral_smooth_height(w: u32, h: u32, height: &[u8], solid: &[bool]) -> Vec<u8> {
    let wi = w as i32;
    let hi = h as i32;
    let mut out = height.to_vec();
    for y in 0..hi {
        for x in 0..wi {
            let idx = (y as usize) * (w as usize) + (x as usize);
            if !solid[idx] {
                continue;
            }
            let center = height[idx] as f32;
            let mut acc = 0.0f32;
            let mut wsum = 0.0f32;
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let nx = (x + dx).clamp(0, wi - 1) as usize;
                    let ny = (y + dy).clamp(0, hi - 1) as usize;
                    let nidx = ny * (w as usize) + nx;
                    if !solid[nidx] {
                        continue;
                    }
                    let val = height[nidx] as f32;
                    let spatial = if dx == 0 && dy == 0 {
                        2.0
                    } else if dx == 0 || dy == 0 {
                        1.0
                    } else {
                        0.7
                    };
                    let range = (-((val - center) / 28.0).powi(2)).exp();
                    let wt = spatial * range;
                    acc += val * wt;
                    wsum += wt;
                }
            }
            if wsum > 0.0 {
                out[idx] = (acc / wsum).clamp(0.0, 255.0).round() as u8;
            }
        }
    }
    out
}

/// Tier 1B: multi-layer relief stack (`layers[0]` = bottom, `layers[last]` = top)
/// with genuine 26-neighbor continuous normal baking (matching Feed-the-Kraken `bake.mjs` kernel).
/// Layers with index `>= canopy_start_layer` are split into the `canopy` submesh.
pub fn build_tier1_layered_relief(
    layers: &[RgbaImage],
    canopy_start_layer: Option<usize>,
    alpha_threshold: u8,
    height_scale: f32,
    default_group: SemanticGroup,
) -> EngineResult<(RawSurface25D, Option<RawSurface25D>)> {
    if layers.is_empty() {
        return Err(EngineError::InvalidAssetInput {
            path: "<layered_relief>".to_string(),
            reason: "layered relief stack must contain at least 1 layer".to_string(),
        });
    }
    let (w, h) = layers[0].dimensions();
    if w == 0 || h == 0 {
        return Err(EngineError::InvalidAssetInput {
            path: "<layered_relief>".to_string(),
            reason: format!("layered relief has zero dimension {w}x{h}"),
        });
    }
    for (idx, layer) in layers.iter().enumerate() {
        if layer.dimensions() != (w, h) {
            return Err(EngineError::InvalidAssetInput {
                path: format!("layer_{idx}"),
                reason: format!(
                    "layer {idx} dimensions {:?} do not match base {:?}",
                    layer.dimensions(),
                    (w, h)
                ),
            });
        }
    }

    let depth = layers.len();
    let plane = (w as usize) * (h as usize);
    let mut occupied = vec![false; depth * plane];
    for (z, img) in layers.iter().enumerate() {
        for y in 0..h {
            for x in 0..w {
                let a = img.get_pixel(x, y).0[3];
                if a > 0 && a >= alpha_threshold {
                    occupied[z * plane + (y as usize) * (w as usize) + (x as usize)] = true;
                }
            }
        }
    }

    // Precompute deterministic 26-neighbor outward normal kernel: empty neighbor pushes normal outward.
    let mut kernel = Vec::with_capacity(26);
    for dz in -1i32..=1 {
        for dy in -1i32..=1 {
            for dx in -1i32..=1 {
                if dx == 0 && dy == 0 && dz == 0 {
                    continue;
                }
                let v = Vec3::new(dx as f32, dy as f32, dz as f32);
                let len = v.length();
                kernel.push((dx, dy, dz, v / (len * len)));
            }
        }
    }

    let is_occ = |x: i32, y: i32, z: i32| -> bool {
        if x < 0 || y < 0 || z < 0 || x >= w as i32 || y >= h as i32 || z >= depth as i32 {
            return false;
        }
        occupied[(z as usize) * plane + (y as usize) * (w as usize) + (x as usize)]
    };

    let bake_normal_26 = |x: i32, y: i32, z: i32| -> [u8; 2] {
        let mut acc = Vec3::ZERO;
        for &(dx, dy, dz, weight_vec) in &kernel {
            if !is_occ(x + dx, y + dy, z + dz) {
                acc += weight_vec;
            }
        }
        let n = if acc.length_squared() > 1e-6 {
            acc.normalize()
        } else {
            Vec3::Z
        };
        encode_oct_normal_rg8(n)
    };

    let split_z = canopy_start_layer.unwrap_or(depth);
    let mut body_albedo = vec![[0u8; 4]; plane];
    let mut body_normal = vec![encode_oct_normal_rg8(Vec3::Z); plane];
    let mut body_height = vec![0u8; plane];

    let mut has_canopy = false;
    let mut canopy_albedo = vec![[0u8; 4]; plane];
    let mut canopy_normal = vec![encode_oct_normal_rg8(Vec3::Z); plane];
    let mut canopy_height = vec![0u8; plane];

    let denom = (depth.max(1) as f32).max(1.0);
    for y in 0..h {
        for x in 0..w {
            let p_idx = (y as usize) * (w as usize) + (x as usize);
            // Top-most visible voxel in body range [0, split_z).
            for z in (0..split_z.min(depth)).rev() {
                if occupied[z * plane + p_idx] {
                    let px = layers[z].get_pixel(x, y).0;
                    body_albedo[p_idx] = [px[0], px[1], px[2], 255];
                    body_normal[p_idx] = bake_normal_26(x as i32, y as i32, z as i32);
                    body_height[p_idx] = (((z + 1) as f32 / denom) * 255.0).round().clamp(1.0, 255.0) as u8;
                    break;
                }
            }
            // Top-most visible voxel in canopy range [split_z, depth).
            if split_z < depth {
                for z in (split_z..depth).rev() {
                    if occupied[z * plane + p_idx] {
                        has_canopy = true;
                        let px = layers[z].get_pixel(x, y).0;
                        canopy_albedo[p_idx] = [px[0], px[1], px[2], 255];
                        canopy_normal[p_idx] = bake_normal_26(x as i32, y as i32, z as i32);
                        canopy_height[p_idx] =
                            (((z + 1) as f32 / denom) * 255.0).round().clamp(1.0, 255.0) as u8;
                        break;
                    }
                }
            }
        }
    }

    let pivot_px = [w as f32 * 0.5, h as f32];
    let body = RawSurface25D {
        width: w,
        height: h,
        albedo_rgba: body_albedo,
        normal_rg: body_normal,
        mat_id: vec![0; plane],
        emissive_flags: vec![0; plane],
        height_u8: body_height,
        semantic_group: vec![default_group; plane],
        pivot_px,
        height_scale,
    };
    let canopy = if has_canopy {
        Some(RawSurface25D {
            width: w,
            height: h,
            albedo_rgba: canopy_albedo,
            normal_rg: canopy_normal,
            mat_id: vec![0; plane],
            emissive_flags: vec![0; plane],
            height_u8: canopy_height,
            semantic_group: vec![default_group; plane],
            pivot_px,
            height_scale,
        })
    } else {
        None
    };
    Ok((body, canopy))
}

#[derive(Debug, Clone)]
pub struct RawAsepriteImport {
    pub frames: Vec<RawSurface25D>,
    pub canopy_frames: Vec<Option<RawSurface25D>>,
    pub anim_set: AnimAssetSet,
    pub sockets: Vec<SocketDef>,
}

/// Tier 1C: imports a binary `.ase` / `.aseprite` file using `asefile`.
/// Maps named layers (`albedo`, `height`, `material`, `emissive`, `canopy`), extracts animation
/// tags + per-frame durations, and converts Aseprite slices into Paper-doll sockets.
pub fn import_aseprite_bytes(
    key: impl Into<String>,
    bytes: &[u8],
    alpha_threshold: u8,
    height_scale: f32,
    default_group: SemanticGroup,
) -> EngineResult<RawAsepriteImport> {
    let key = key.into();
    let ase = AsepriteFile::read(bytes).map_err(|err| EngineError::InvalidAssetInput {
        path: key.clone(),
        reason: format!("failed to parse Aseprite file: {err}"),
    })?;

    let w = ase.width() as u32;
    let h = ase.height() as u32;
    let num_frames = ase.num_frames();
    if w == 0 || h == 0 || num_frames == 0 {
        return Err(EngineError::InvalidAssetInput {
            path: key,
            reason: format!("Aseprite file has invalid dimensions {w}x{h} or {num_frames} frames"),
        });
    }

    let find_layer = |target: &str| -> Option<u32> {
        for l in ase.layers() {
            if l.name().eq_ignore_ascii_case(target) {
                return Some(l.id());
            }
        }
        None
    };
    let albedo_layer = find_layer("albedo");
    let normal_layer = find_layer("normal");
    let height_layer = find_layer("height");
    let mat_layer = find_layer("material");
    let emissive_layer = find_layer("emissive");
    let canopy_layer = find_layer("canopy");
    let hitbox_layer = find_layer("hitbox");

    let mut frames = Vec::with_capacity(num_frames as usize);
    let mut canopy_frames = Vec::with_capacity(num_frames as usize);
    let mut frame_durations = Vec::with_capacity(num_frames as usize);
    let mut raw_hitboxes: Vec<Option<AnimFrameEvent>> = Vec::with_capacity(num_frames as usize);

    for fi in 0..num_frames {
        let frame = ase.frame(fi);
        frame_durations.push(frame.duration().max(1));

        let raw_albedo = match albedo_layer {
            Some(lid) => ase.layer(lid).frame(fi).image(),
            None => frame.image(),
        };
        let albedo_img = into_rgba25(raw_albedo.dimensions(), raw_albedo.into_raw())?;
        let normal_img = match normal_layer {
            Some(lid) => {
                let img = ase.layer(lid).frame(fi).image();
                Some(into_rgba25(img.dimensions(), img.into_raw())?)
            }
            None => None,
        };
        let height_img = match height_layer {
            Some(lid) => {
                let img = ase.layer(lid).frame(fi).image();
                Some(into_rgba25(img.dimensions(), img.into_raw())?)
            }
            None => None,
        };
        let mat_img = match mat_layer {
            Some(lid) => {
                let img = ase.layer(lid).frame(fi).image();
                Some(into_rgba25(img.dimensions(), img.into_raw())?)
            }
            None => None,
        };
        let emissive_img = match emissive_layer {
            Some(lid) => {
                let img = ase.layer(lid).frame(fi).image();
                Some(into_rgba25(img.dimensions(), img.into_raw())?)
            }
            None => None,
        };
        let canopy_img = match canopy_layer {
            Some(lid) => {
                let img = ase.layer(lid).frame(fi).image();
                Some(into_rgba25(img.dimensions(), img.into_raw())?)
            }
            None => None,
        };

        let (body, canopy) = build_tier1_sidecar(&SidecarInputs {
            albedo: &albedo_img,
            normal: normal_img.as_ref(),
            height: height_img.as_ref(),
            material: mat_img.as_ref(),
            emissive: emissive_img.as_ref(),
            canopy_mask: None,
            canopy_artwork: canopy_img.as_ref(),
            alpha_threshold,
            height_scale,
            default_group,
        })?;

        let hitbox_ev = if let Some(lid) = hitbox_layer {
            let hb_raw = ase.layer(lid).frame(fi).image();
            let hb_img = into_rgba25(hb_raw.dimensions(), hb_raw.into_raw())?;
            extract_hitbox_event(&hb_img, body.pivot_px, alpha_threshold)
        } else {
            None
        };
        raw_hitboxes.push(hitbox_ev);
        frames.push(body);
        canopy_frames.push(canopy);
    }

    let mut sockets = Vec::new();
    let mut per_frame_sockets: Vec<BTreeMap<String, SocketPose>> =
        vec![BTreeMap::new(); num_frames as usize];
    for slice in ase.slices() {
        if let Some(skey) = slice.keys.first() {
            let cx = skey.origin.0 as f32 + skey.size.0 as f32 * 0.5;
            let cy = skey.origin.1 as f32 + skey.size.1 as f32 * 0.5;
            sockets.push(SocketDef {
                name: slice.name.clone(),
                offset_px: [cx - w as f32 * 0.5, cy - h as f32],
                z_offset: 0.0,
            });
        }
        for fi in 0..num_frames {
            // Resolve active SliceKey for frame `fi` (latest key with `from_frame <= fi`).
            let active_key = slice
                .keys
                .iter()
                .filter(|k| k.from_frame <= fi)
                .max_by_key(|k| k.from_frame)
                .or_else(|| slice.keys.first());
            if let Some(skey) = active_key {
                let cx = skey.origin.0 as f32 + skey.size.0 as f32 * 0.5;
                let cy = skey.origin.1 as f32 + skey.size.1 as f32 * 0.5;
                per_frame_sockets[fi as usize].insert(
                    slice.name.clone(),
                    SocketPose {
                        offset_px: [cx - w as f32 * 0.5, cy - h as f32],
                        z_order: 1,
                    },
                );
            }
        }
    }

    let mut clips = BTreeMap::new();
    let build_clip_frames = |from: u32, to: u32, looping: bool| -> Vec<AnimFrame> {
        let mut prev_active = false;
        let mut clip_frames = Vec::with_capacity((to - from + 1) as usize);
        for fi in from..=to {
            let mut events = Vec::new();
            if let Some(ev) = &raw_hitboxes[fi as usize] {
                events.push(ev.clone());
                prev_active = true;
            } else if prev_active {
                events.push(AnimFrameEvent::DisableHitbox);
                prev_active = false;
            }
            clip_frames.push(AnimFrame {
                atlas_rect: AtlasRect {
                    page: 0,
                    x: fi * w,
                    y: 0,
                    width: w,
                    height: h,
                },
                duration_ms: frame_durations[fi as usize],
                pivot_px: frames[fi as usize].pivot_px,
                flip_x: false,
                events,
                sockets: per_frame_sockets[fi as usize].clone(),
            });
        }
        if looping && prev_active && raw_hitboxes[from as usize].is_none() {
            if let Some(first) = clip_frames.first_mut() {
                first.events.push(AnimFrameEvent::DisableHitbox);
            }
        }
        clip_frames
    };

    if ase.num_tags() == 0 {
        let mut tracks = BTreeMap::new();
        let all = build_clip_frames(0, num_frames - 1, true);
        tracks.insert(Facing8::South, all);
        clips.insert(
            "idle".to_string(),
            AnimClip {
                name: "idle".to_string(),
                looping: true,
                facing_mode: FacingMode::Single,
                tracks,
            },
        );
    } else {
        for ti in 0..ase.num_tags() {
            let tag = ase.tag(ti);
            let raw_from = tag.from_frame();
            let raw_to = tag.to_frame();
            if raw_from > raw_to || raw_from >= num_frames {
                return Err(EngineError::InvalidAssetInput {
                    path: key,
                    reason: format!(
                        "invalid Aseprite tag '{}' range {}..={} (total frames: {})",
                        tag.name(),
                        raw_from,
                        raw_to,
                        num_frames
                    ),
                });
            }
            let from = raw_from;
            let to = raw_to.min(num_frames - 1);
            let tag_frames = build_clip_frames(from, to, true);
            let mut tracks = BTreeMap::new();
            tracks.insert(Facing8::South, tag_frames);
            clips.insert(
                tag.name().to_string(),
                AnimClip {
                    name: tag.name().to_string(),
                    looping: true,
                    facing_mode: FacingMode::Single,
                    tracks,
                },
            );
        }
    }

    Ok(RawAsepriteImport {
        frames,
        canopy_frames,
        anim_set: AnimAssetSet { key, clips },
        sockets,
    })
}

fn extract_hitbox_event(
    hb_img: &RgbaImage,
    pivot_px: [f32; 2],
    alpha_threshold: u8,
) -> Option<AnimFrameEvent> {
    let (w, h) = hb_img.dimensions();
    let mut min_x = w;
    let mut min_y = h;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut found = false;
    for y in 0..h {
        for x in 0..w {
            let a = hb_img.get_pixel(x, y).0[3];
            if a > 0 && a >= alpha_threshold {
                found = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    if !found {
        return None;
    }
    let half_w = ((max_x - min_x + 1) as f32 * 0.5).max(0.5);
    let half_h = ((max_y - min_y + 1) as f32 * 0.5).max(0.5);
    let cx = (min_x + max_x) as f32 * 0.5 - pivot_px[0];
    let cy = (min_y + max_y) as f32 * 0.5 - pivot_px[1];
    Some(AnimFrameEvent::EnableHitbox {
        shape: Collider2D::Aabb {
            half_extents: [half_w, half_h],
        },
        offset: [cx, cy],
        damage_tag: "attack".to_string(),
    })
}
/// Zero-overhead bridge from `asefile`'s `image 0.24` buffer to workspace `image 0.25`.
fn into_rgba25((w, h): (u32, u32), raw: Vec<u8>) -> EngineResult<RgbaImage> {
    RgbaImage::from_raw(w, h, raw).ok_or_else(|| EngineError::InvalidAssetInput {
        path: "<aseprite_frame>".to_string(),
        reason: format!("invalid RGBA buffer dimensions {w}x{h}"),
    })
}

#[derive(Debug, Deserialize)]
struct TiledMapJson {
    width: u32,
    height: u32,
    #[serde(default)]
    layers: Vec<TiledLayerJson>,
}

#[derive(Debug, Deserialize)]
struct TiledLayerJson {
    name: String,
    #[serde(default)]
    data: Vec<u32>,
}

/// Tier 1D: imports a Tiled JSON (`.tmj`) map into a chunked `MultiLayerTileMap`.
pub fn import_tiled_json(
    raw_json: &str,
    tileset_key: impl Into<String>,
    tile_world_size: f32,
) -> EngineResult<MultiLayerTileMap> {
    let parsed: TiledMapJson = serde_json::from_str(raw_json)?;
    if parsed.width == 0 || parsed.height == 0 {
        return Err(EngineError::InvalidAssetInput {
            path: "<tiled>".to_string(),
            reason: format!(
                "Tiled map has zero dimensions {}x{}",
                parsed.width, parsed.height
            ),
        });
    }
    let mut map = MultiLayerTileMap::new(parsed.width, parsed.height, tile_world_size, tileset_key);

    for layer in parsed.layers {
        let lname = layer.name.to_ascii_lowercase();
        let expected = (parsed.width as usize) * (parsed.height as usize);
        if layer.data.len() != expected {
            return Err(EngineError::InvalidAssetInput {
                path: layer.name,
                reason: format!(
                    "Tiled layer data length {} does not match map {}x{} ({expected})",
                    layer.data.len(),
                    parsed.width,
                    parsed.height
                ),
            });
        }
        for ty in 0..parsed.height as i32 {
            for tx in 0..parsed.width as i32 {
                let raw_gid = layer.data[(ty as usize) * (parsed.width as usize) + (tx as usize)];
                // Clear Tiled flip flag bits (top 3 bits).
                let tile_id = (raw_gid & 0x1FFF_FFFF).min(u16::MAX as u32) as u16;
                if tile_id == 0 {
                    continue;
                }
                if lname.contains("collision") {
                    let prev = map.get_collision_flags(tx, ty);
                    map.set_collision_flags(tx, ty, prev | TileChunk::FLAG_BLOCKED);
                } else if lname.contains("overhang") || lname.contains("canopy") {
                    map.set_tile(TileLayer::Overhang, tx, ty, tile_id);
                } else if lname.contains("body") || lname.contains("wall") {
                    map.set_tile(TileLayer::Body, tx, ty, tile_id);
                } else if lname.contains("decal") {
                    map.set_tile(TileLayer::Decal, tx, ty, tile_id);
                } else {
                    map.set_tile(TileLayer::Ground, tx, ty, tile_id);
                }
            }
        }
    }
    Ok(map)
}

#[derive(Debug, Deserialize)]
struct LdtkRootJson {
    levels: Vec<LdtkLevelJson>,
}

#[derive(Debug, Deserialize)]
struct LdtkLevelJson {
    #[serde(rename = "layerInstances", default)]
    layer_instances: Vec<LdtkLayerInstance>,
}

#[derive(Debug, Deserialize)]
struct LdtkLayerInstance {
    #[serde(rename = "__identifier")]
    identifier: String,
    #[serde(rename = "__cWid")]
    c_wid: u32,
    #[serde(rename = "__cHei")]
    c_hei: u32,
    #[serde(rename = "__gridSize")]
    grid_size: u32,
    #[serde(rename = "gridTiles", default)]
    grid_tiles: Vec<LdtkTile>,
    #[serde(rename = "autoLayerTiles", default)]
    auto_layer_tiles: Vec<LdtkTile>,
    #[serde(rename = "intGridCsv", default)]
    int_grid_csv: Vec<i32>,
}

#[derive(Debug, Deserialize)]
struct LdtkTile {
    px: [i32; 2],
    t: u16,
}

/// Tier 1E: imports an LDtk JSON (`.ldtk`) level into a chunked `MultiLayerTileMap`.
pub fn import_ldtk_json(
    raw_json: &str,
    level_index: usize,
    tileset_key: impl Into<String>,
    tile_world_size: f32,
) -> EngineResult<MultiLayerTileMap> {
    let root: LdtkRootJson = serde_json::from_str(raw_json)?;
    let level = root
        .levels
        .get(level_index)
        .ok_or_else(|| EngineError::InvalidAssetInput {
            path: "<ldtk>".to_string(),
            reason: format!("level index {level_index} out of bounds"),
        })?;
    let (w, h) = level
        .layer_instances
        .iter()
        .filter(|l| l.c_wid > 0 && l.c_hei > 0)
        .fold((0u32, 0u32), |(mw, mh), l| (mw.max(l.c_wid), mh.max(l.c_hei)));
    let (w, h) = if w == 0 || h == 0 { (16, 16) } else { (w, h) };
    let mut map = MultiLayerTileMap::new(w, h, tile_world_size, tileset_key);

    for layer in &level.layer_instances {
        let lname = layer.identifier.to_ascii_lowercase();
        if !layer.int_grid_csv.is_empty() && lname.contains("collision") {
            let cw = layer.c_wid.max(1);
            for (idx, &val) in layer.int_grid_csv.iter().enumerate() {
                if val > 0 {
                    let tx = (idx as u32 % cw) as i32;
                    let ty = (idx as u32 / cw) as i32;
                    let prev = map.get_collision_flags(tx, ty);
                    map.set_collision_flags(tx, ty, prev | TileChunk::FLAG_BLOCKED);
                }
            }
        }
        let gs = layer.grid_size.max(1) as i32;
        for tile in layer.grid_tiles.iter().chain(&layer.auto_layer_tiles) {
            let tx = tile.px[0].div_euclid(gs);
            let ty = tile.px[1].div_euclid(gs);
            let tile_id = tile.t.saturating_add(1);
            if lname.contains("overhang") || lname.contains("canopy") {
                map.set_tile(TileLayer::Overhang, tx, ty, tile_id);
            } else if lname.contains("body") || lname.contains("wall") {
                map.set_tile(TileLayer::Body, tx, ty, tile_id);
            } else if lname.contains("decal") {
                map.set_tile(TileLayer::Decal, tx, ty, tile_id);
            } else {
                map.set_tile(TileLayer::Ground, tx, ty, tile_id);
            }
        }
    }
    Ok(map)
}
