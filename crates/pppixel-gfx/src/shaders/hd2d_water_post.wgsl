struct Water3DUniforms {
    inv_view_proj: mat4x4<f32>,
    view_proj: mat4x4<f32>,
    cam_eye_time: vec4<f32>,     // xyz = camera eye, w = time_sec
    sun_dir_bloom: vec4<f32>,    // xyz = sun dir (Y-up), w = bloom strength
    sun_color_pad: vec4<f32>,
    sky_ambient_pad: vec4<f32>,
    semantic_outline_pad: vec4<f32>,
    counts: vec4<u32>,           // x = num_zones, y = num_ripples
};

struct MaterialOutlineTableGpu {
    mats: array<vec4<f32>, 256>, // rgb = linear outline_color, w = edge_highlight
};

struct GerstnerWaveGpu {
    dir_amp_len: vec4<f32>,
    steep_speed: vec4<f32>,
};

struct WaterZoneGpu {
    bounds_xy: vec4<f32>,
    deep_color_z: vec4<f32>,
    shallow_refl: vec4<f32>,
    params: vec4<f32>,
    waves: array<GerstnerWaveGpu, 4>,
};

struct WaterRippleGpu {
    origin_birth_amp: vec4<f32>,
    wavelength_speed: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u_water: Water3DUniforms;
@group(0) @binding(1) var<storage, read> water_zones: array<WaterZoneGpu>;
@group(0) @binding(2) var<storage, read> water_ripples: array<WaterRippleGpu>;
@group(0) @binding(3) var<uniform> u_mat_outlines: MaterialOutlineTableGpu;

@group(1) @binding(0) var tex_lit: texture_2d<f32>;
@group(1) @binding(1) var tex_depth: texture_depth_2d;
@group(1) @binding(2) var tex_normal_mat: texture_2d<f32>;
@group(1) @binding(3) var tex_entity_id: texture_2d<u32>;

const TAU: f32 = 6.28318530718;

fn decode_oct_normal(rg: vec2<f32>) -> vec3<f32> {
    let f = rg * 2.0 - vec2<f32>(1.0);
    var n = vec3<f32>(f.x, f.y, 1.0 - abs(f.x) - abs(f.y));
    if (n.z < 0.0) {
        let sx = select(-1.0, 1.0, n.x >= 0.0);
        let sy = select(-1.0, 1.0, n.y >= 0.0);
        n = vec3<f32>((1.0 - abs(n.y)) * sx, (1.0 - abs(n.x)) * sy, n.z);
    }
    return normalize(n);
}

fn unproject_world(ndc: vec2<f32>, depth: f32) -> vec3<f32> {
    let h = u_water.inv_view_proj * vec4<f32>(ndc, depth, 1.0);
    let inv_w = select(1.0 / h.w, 1.0, abs(h.w) < 1e-6);
    return h.xyz * inv_w;
}

fn eval_water_normal_3d(zone: WaterZoneGpu, pos_xz: vec2<f32>, time_sec: f32) -> vec3<f32> {
    var dh_dx = 0.0;
    var dh_dz = 0.0;
    let wave_count = min(u32(zone.params.z), 4u);
    for (var wi = 0u; wi < wave_count; wi = wi + 1u) {
        let w = zone.waves[wi];
        let dlen = length(w.dir_amp_len.xy);
        if (dlen < 1e-4) {
            continue;
        }
        let dir = w.dir_amp_len.xy / dlen;
        let amp = w.dir_amp_len.z;
        let k = TAU / max(w.dir_amp_len.w, 0.25);
        let phase = k * (dot(dir, pos_xz) - w.steep_speed.y * time_sec);
        let deriv = amp * k * cos(phase);
        dh_dx += deriv * dir.x;
        dh_dz += deriv * dir.y;
    }

    let ripple_count = min(u_water.counts.y, 32u);
    for (var ri = 0u; ri < ripple_count; ri = ri + 1u) {
        let r = water_ripples[ri];
        let age = time_sec - r.origin_birth_amp.z;
        if (age < 0.0 || age > 4.0) {
            continue;
        }
        let delta = pos_xz - r.origin_birth_amp.xy;
        let dist = length(delta);
        if (dist < 1e-4) {
            continue;
        }
        let ring_front = age * r.wavelength_speed.y;
        let band = abs(dist - ring_front);
        let env = exp(-band * 2.2) * exp(-age * 0.85);
        let k = TAU / max(r.wavelength_speed.x, 0.2);
        let deriv = -r.origin_birth_amp.w * env * k * sin(k * (dist - ring_front));
        dh_dx += deriv * (delta.x / dist);
        dh_dz += deriv * (delta.y / dist);
    }

    return normalize(vec3<f32>(-dh_dx, 1.0, -dh_dz));
}

fn sample_emissive_bloom(px: vec2<i32>, dims: vec2<i32>) -> vec3<f32> {
    var bloom = vec3<f32>(0.0);
    var offsets = array<vec2<i32>, 8>(
        vec2<i32>(-1, 0), vec2<i32>(1, 0), vec2<i32>(0, -1), vec2<i32>(0, 1),
        vec2<i32>(-2, -1), vec2<i32>(2, -1), vec2<i32>(-1, 2), vec2<i32>(1, 2),
    );
    for (var i = 0; i < 8; i = i + 1) {
        let sp = clamp(px + offsets[i], vec2<i32>(0), dims - vec2<i32>(1));
        let lit = textureLoad(tex_lit, sp, 0).rgb;
        let em = textureLoad(tex_normal_mat, sp, 0).w;
        let excess = max(lit - vec3<f32>(0.85), vec3<f32>(0.0));
        let weight = select(0.055, 0.135, i < 4) * (0.35 + 0.65 * em);
        bloom += excess * weight;
    }
    return bloom * u_water.sun_dir_bloom.w;
}

fn filmic_tonemap(x: vec3<f32>) -> vec3<f32> {
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    return clamp((x * (a * x + b)) / (x * (c * x + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}

@vertex
fn vs_fullscreen(@builtin(vertex_index) vid: u32) -> @builtin(position) vec4<f32> {
    var pos = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -3.0),
        vec2<f32>(3.0, 1.0),
        vec2<f32>(-1.0, 1.0),
    );
    return vec4<f32>(pos[vid], 0.0, 1.0);
}

@fragment
fn fs_water_post_3d(@builtin(position) clip_pos: vec4<f32>) -> @location(0) vec4<f32> {
    let dims = vec2<i32>(textureDimensions(tex_lit, 0));
    let dims_f = vec2<f32>(dims);
    let px = clamp(vec2<i32>(clip_pos.xy), vec2<i32>(0), dims - vec2<i32>(1));

    var color = textureLoad(tex_lit, px, 0).rgb;
    let depth = textureLoad(tex_depth, px, 0);
    let uv = (vec2<f32>(px) + vec2<f32>(0.5)) / dims_f;
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);

    let ray_origin = u_water.cam_eye_time.xyz;
    let far_world = unproject_world(ndc, 1.0);
    let ray_dir = normalize(far_world - ray_origin);
    let opaque_pos = unproject_world(ndc, depth);
    let opaque_dist = select(length(opaque_pos - ray_origin), 1e6, depth >= 0.9999);

    let time_sec = u_water.cam_eye_time.w;
    let num_zones = min(u_water.counts.x, 16u);
    var is_water_px = false;
    var water_level = -1e5;
    if (num_zones > 0u) {
        water_level = water_zones[0].deep_color_z.w;
    }

    for (var zi = 0u; zi < num_zones; zi = zi + 1u) {
        let z = water_zones[zi];
        let wz = z.deep_color_z.w;
        if (ray_dir.y < -0.005) {
            let t_hit = (wz - ray_origin.y) / ray_dir.y;
            if (t_hit > 0.0 && t_hit < opaque_dist) {
                let hit = ray_origin + ray_dir * t_hit;
                // Extend slightly beyond zone bounds along the open harbor horizon (+Z / +/-X)
                if (hit.x >= z.bounds_xy.x - 16.0 && hit.x <= z.bounds_xy.z + 16.0
                    && hit.z >= z.bounds_xy.y && hit.z <= z.bounds_xy.w + 16.0)
                {
                    let water_n = eval_water_normal_3d(z, hit.xz, time_sec);
                    let sub_depth = max(wz - opaque_pos.y, 0.0);
                    let shallow_t = exp(-sub_depth * 1.85);
                    // Richer dusk harbor navy-teal depth absorption
                    let deep_dusk = z.deep_color_z.rgb * vec3<f32>(0.78, 0.84, 0.96);
                    let shallow_dusk = z.shallow_refl.rgb * vec3<f32>(0.72, 0.84, 0.90);
                    let water_tint = mix(deep_dusk, shallow_dusk, shallow_t);

                    // Refracted seabed / submerged pilings softly visible through shallow water
                    let refracted = mix(water_tint, color * vec3<f32>(0.42, 0.64, 0.74), shallow_t * 0.34);

                    // 3D Screen-Space Planar Reflection raymarch (reflects pier, boats, lanterns & tavern!)
                    let refl_dir = normalize(reflect(ray_dir, normalize(mix(vec3<f32>(0.0, 1.0, 0.0), water_n, 0.35))));
                    var refl_col = mix(u_water.sky_ambient_pad.rgb * 0.55, u_water.sun_color_pad.rgb * 0.45, 0.35);
                    var refl_hit = 0.0;
                    for (var step_i = 1; step_i <= 16; step_i = step_i + 1) {
                        let step_d = f32(step_i) * 0.42;
                        let sp_w = hit + refl_dir * step_d;
                        let sp_clip = u_water.view_proj * vec4<f32>(sp_w, 1.0);
                        if (sp_clip.w <= 0.05) {
                            continue;
                        }
                        let sp_ndc = sp_clip.xyz / sp_clip.w;
                        let sp_uv = vec2<f32>(sp_ndc.x * 0.5 + 0.5, 0.5 - sp_ndc.y * 0.5);
                        if (sp_uv.x < 0.01 || sp_uv.x > 0.99 || sp_uv.y < 0.01 || sp_uv.y > 0.99) {
                            break;
                        }
                        let sp_px = clamp(vec2<i32>(sp_uv * dims_f), vec2<i32>(0), dims - vec2<i32>(1));
                        let scene_d = textureLoad(tex_depth, sp_px, 0);
                        if (scene_d < sp_ndc.z && scene_d < 0.999) {
                            let wave_shift = i32(round(sin(hit.z * 9.0 + time_sec * 3.0) * 1.4));
                            let sample_px = clamp(sp_px + vec2<i32>(wave_shift, 0), vec2<i32>(0), dims - vec2<i32>(1));
                            refl_col = textureLoad(tex_lit, sample_px, 0).rgb;
                            refl_hit = clamp(1.0 - f32(step_i) / 18.0, 0.25, 0.92);
                            break;
                        }
                    }

                    let view_dir = -ray_dir;
                    let fresnel = clamp(0.28 + 0.62 * pow(1.0 - max(dot(water_n, view_dir), 0.0), 2.5), 0.25, 0.90);
                    let refl_w = clamp(z.shallow_refl.w * fresnel * max(refl_hit, 0.22), 0.0, 0.78);

                    // Crisp pixel-art wave crests & dusk sunset glints
                    let band_a = sin(hit.z * 9.2 + sin(hit.x * 1.9 + time_sec * 1.4) * 1.5 - time_sec * 2.1);
                    let band_b = sin(hit.x * 4.2 - hit.z * 5.8 + time_sec * 1.8);
                    let crest = step(0.84, band_a * 0.65 + band_b * 0.35);
                    let sun_dir = normalize(u_water.sun_dir_bloom.xyz);
                    let half_v = normalize(sun_dir + view_dir);
                    let sun_glint = pow(max(dot(water_n, half_v), 0.0), 64.0) * 0.95;

                    var water_col = mix(refracted * (0.92 + band_a * 0.07 + crest * 0.12), refl_col, refl_w);
                    water_col += u_water.sun_color_pad.rgb * (sun_glint + crest * 0.06);

                    // Organic 3D shoreline foam automatically hugging the sea-wall, pier pilings & boats!
                    let foam_w = min(max(z.params.y * 0.72, 0.10), 0.22);
                    let wave_mod = 0.72 + 0.28 * sin(hit.x * 6.5 + hit.z * 5.0 + time_sec * 2.2);
                    let foam_t = clamp(1.0 - sub_depth / (foam_w * wave_mod), 0.0, 1.0);
                    let dither = step(0.20, fract(sin(dot(vec2<f32>(f32(px.x), f32(px.y)), vec2<f32>(12.9898, 78.233))) * 43758.5453));
                    let foam = smoothstep(0.18, 0.88, foam_t) * (0.38 + 0.30 * dither);
                    water_col = mix(water_col, vec3<f32>(0.84, 0.92, 0.96), foam);

                    color = water_col;
                    is_water_px = true;
                    break;
                }
            }
        }
    }

    // Crisp 1px per-material silhouettes, normal-slope depth thresholds, concave creases & lit convex highlights
    let outline_strength = clamp(u_water.sky_ambient_pad.w, 0.0, 1.0);
    if (outline_strength > 0.01 && !is_water_px && depth < 0.9995) {
        let nm0 = textureLoad(tex_normal_mat, px, 0);
        let em0 = nm0.w;
        if (em0 < 0.30) {
            let eid0 = textureLoad(tex_entity_id, px, 0).x;
            let layer0 = (eid0 >> 24u) & 127u;
            let is_semantic = (eid0 & 0x80000000u) != 0u;
            let is_body = (layer0 != 0u);
            let n0 = decode_oct_normal(nm0.xy);
            let mat_idx = min(u32(round(nm0.z * 255.0)), 255u);
            let mat_out = u_mat_outlines.mats[mat_idx];
            let mat_ink_col = mix(mat_out.rgb, color * 0.14, 0.35);
            let mat_crease_col = mix(mat_out.rgb * 1.45, color * 0.36, 0.45);
            let mat_edge_hl = clamp(mat_out.w, 0.0, 0.5);

            // Normal-slope-compensated depth threshold prevents false outlines on oblique ground/roofs
            let ndotv = max(dot(n0, -ray_dir), 0.18);
            let dist_scale = clamp(opaque_dist / 18.0, 0.55, 2.2);
            let slope_thresh = (0.14 + 0.16 / ndotv) * dist_scale;
            let sun_dir = normalize(u_water.sun_dir_bloom.xyz);

            var semantic_edge = false;
            var outer_ink = false;
            var inner_crease = false;
            var convex_hl = 0.0;
            var dirs = array<vec2<i32>, 4>(
                vec2<i32>(-1, 0),
                vec2<i32>(1, 0),
                vec2<i32>(0, -1),
                vec2<i32>(0, 1),
            );
            for (var di = 0; di < 4; di = di + 1) {
                let np = clamp(px + dirs[di], vec2<i32>(0), dims - vec2<i32>(1));
                let nd = textureLoad(tex_depth, np, 0);
                let n_eid = textureLoad(tex_entity_id, np, 0).x;
                if (is_semantic && n_eid != eid0) {
                    semantic_edge = true;
                }
                if (nd >= 0.9995) {
                    if (is_body) {
                        outer_ink = true;
                    }
                    continue;
                }
                let n_uv = (vec2<f32>(np) + vec2<f32>(0.5)) / dims_f;
                let n_ndc = vec2<f32>(n_uv.x * 2.0 - 1.0, 1.0 - n_uv.y * 2.0);
                let n_pos = unproject_world(n_ndc, nd);
                let n_dist = length(n_pos - ray_origin);
                let depth_jump = n_dist - opaque_dist;

                if (is_body && n_pos.y < water_level - 0.02 && opaque_pos.y > water_level + 0.02) {
                    outer_ink = true;
                } else if (is_body && depth_jump > slope_thresh * 2.1) {
                    outer_ink = true;
                } else if (is_body && n_eid != eid0 && depth_jump > slope_thresh * 0.90) {
                    outer_ink = true;
                } else if (depth_jump > slope_thresh * 0.72) {
                    inner_crease = true;
                } else if (abs(depth_jump) < slope_thresh * 0.85) {
                    let nn = decode_oct_normal(textureLoad(tex_normal_mat, np, 0).xy);
                    let ndotn = dot(n0, nn);
                    let delta_p = n_pos - opaque_pos;
                    let bend = dot(n0, delta_p);
                    if (ndotn < 0.56 && bend > 0.012) {
                        inner_crease = true;
                    } else if (ndotn < 0.76 && bend < -0.010 && mat_edge_hl > 0.01) {
                        let sun_n0 = dot(n0, sun_dir);
                        let sun_nn = dot(nn, sun_dir);
                        if (sun_n0 > 0.12 && sun_n0 >= sun_nn - 0.06) {
                            let catch_f = clamp(sun_n0 * 0.65 + max(sun_n0 - sun_nn, 0.0) * 0.75, 0.0, 1.0);
                            convex_hl = max(convex_hl, catch_f * (1.0 - ndotn));
                        }
                    }
                }
            }

            if (semantic_edge) {
                color = mix(color, u_water.semantic_outline_pad.rgb * 1.4, 0.92);
            } else if (outer_ink) {
                color = mix(color, mat_ink_col, 0.68 * outline_strength);
            } else if (inner_crease) {
                color = mix(color, mat_crease_col, 0.40 * outline_strength);
            } else if (convex_hl > 0.02) {
                let hl = clamp(convex_hl * mat_edge_hl * (0.55 + 0.45 * outline_strength), 0.0, 0.36);
                color = color * (1.0 + hl * 1.15) + u_water.sun_color_pad.rgb * (hl * 0.16);
            }
        }
    }

    color += sample_emissive_bloom(px, dims);
    let mapped = filmic_tonemap(color);
    return vec4<f32>(mapped, 1.0);
}
