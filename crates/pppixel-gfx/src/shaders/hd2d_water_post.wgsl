struct Water3DUniforms {
    inv_view_proj: mat4x4<f32>,
    view_proj: mat4x4<f32>,
    cam_eye_time: vec4<f32>,     // xyz = camera eye, w = time_sec
    sun_dir_bloom: vec4<f32>,    // xyz = sun dir (Y-up), w = bloom strength
    sun_color_pad: vec4<f32>,
    sky_ambient_pad: vec4<f32>,
    semantic_outline_pad: vec4<f32>,
    mood_params: vec4<f32>,      // x = night (0..1), y = dusk (0..1), z = wave_scale, w = num_lights
    counts: vec4<u32>,           // x = num_zones, y = num_ripples, z = num_lights
};

struct MaterialOutlineTableGpu {
    mats: array<vec4<f32>, 256>, // rgb = linear outline_color, w = edge_highlight
};

struct PointLight3DGpu {
    pos_radius: vec4<f32>,
    color_intensity: vec4<f32>,
};

struct PointLights3DUniforms {
    lights: array<PointLight3DGpu, 32>,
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
    ocean_pixel: vec4<f32>,      // x = pixel_grid_size, y = dither_strength, z = palette_steps, w = bathy_steps
    ocean_surf: vec4<f32>,       // x = wave_period, y = wave_cycle_sec, z = shore_crash_strength, w = wall_splash_height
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
@group(0) @binding(4) var<uniform> u_lights: PointLights3DUniforms;

@group(1) @binding(0) var tex_lit: texture_2d<f32>;
@group(1) @binding(1) var tex_depth: texture_depth_2d;
@group(1) @binding(2) var tex_normal_mat: texture_2d<f32>;
@group(1) @binding(3) var tex_entity_id: texture_2d<u32>;
@group(1) @binding(4) var tex_ocean_currents: texture_2d<f32>;
@group(1) @binding(5) var samp_ocean: sampler;

const TAU: f32 = 6.28318530718;

fn ocean_field(point: vec2<f32>) -> vec4<f32> {
    let s = textureSampleLevel(tex_ocean_currents, samp_ocean, point / 512.0, 0.0);
    return s * vec4<f32>(2.0, 2.0, 2.0, 1.0) - vec4<f32>(1.0, 1.0, 1.0, 0.0);
}

fn lagoon_srgb(level: f32) -> vec3<f32> {
    let deep = mix(
        vec3<f32>(0.014, 0.075, 0.235),
        vec3<f32>(0.018, 0.205, 0.455),
        smoothstep(-0.10, 0.32, level),
    );
    let coast = mix(
        vec3<f32>(0.014, 0.320, 0.540),
        vec3<f32>(0.028, 0.565, 0.640),
        smoothstep(0.36, 0.74, level),
    );
    let shoal = mix(
        vec3<f32>(0.095, 0.745, 0.695),
        vec3<f32>(0.675, 0.860, 0.695),
        smoothstep(0.80, 1.12, level),
    );
    return mix(
        mix(deep, coast, smoothstep(0.22, 0.50, level)),
        shoal,
        smoothstep(0.72, 0.95, level),
    );
}

fn linear_to_srgb_vec(c: vec3<f32>) -> vec3<f32> {
    let clamped = max(c, vec3<f32>(0.0));
    let lo = clamped * 12.92;
    let hi = pow(clamped, vec3<f32>(1.0 / 2.4)) * 1.055 - vec3<f32>(0.055);
    return select(hi, lo, clamped <= vec3<f32>(0.0031308));
}

fn srgb_to_linear_vec(c: vec3<f32>) -> vec3<f32> {
    let clamped = max(c, vec3<f32>(0.0));
    let lo = clamped / 12.92;
    let hi = pow((clamped + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(hi, lo, clamped <= vec3<f32>(0.04045));
}

/// Estimates distance (in water-edge pixel units, ~0..22) to the nearest emerged 3D geometry
/// (quay sea-wall, pier pilings, ship hulls, rocks) so surging foam collars & wave rings hug all 3D shapes!
fn estimate_shore_dist(
    px: vec2<i32>,
    dims: vec2<i32>,
    dims_f: vec2<f32>,
    hit_xz: vec2<f32>,
    water_z: f32,
    sub_depth: f32,
) -> vec2<f32> {
    var min_dist = 28.0;
    var hit_body = 0.0;
    var dirs = array<vec2<f32>, 8>(
        vec2<f32>(1.0, 0.0),
        vec2<f32>(-1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, -1.0),
        vec2<f32>(0.707, 0.707),
        vec2<f32>(-0.707, 0.707),
        vec2<f32>(0.707, -0.707),
        vec2<f32>(-0.707, -0.707),
    );
    let scale = max(dims_f.y / 720.0, 0.65);
    var radii = array<f32, 6>(1.6, 4.2, 8.0, 13.0, 19.0, 26.0);
    for (var ri = 0; ri < 6; ri = ri + 1) {
        let r = radii[ri];
        if (r >= min_dist) {
            break;
        }
        let r_px = r * scale;
        for (var di = 0; di < 8; di = di + 1) {
            let sp = clamp(px + vec2<i32>(round(dirs[di] * r_px)), vec2<i32>(0), dims - vec2<i32>(1));
            let sd = textureLoad(tex_depth, sp, 0);
            if (sd >= 0.9995) {
                continue;
            }
            let s_uv = (vec2<f32>(sp) + vec2<f32>(0.5)) / dims_f;
            let s_ndc = vec2<f32>(s_uv.x * 2.0 - 1.0, 1.0 - s_uv.y * 2.0);
            let s_pos = unproject_world(s_ndc, sd);
            if (s_pos.y > water_z - 0.04 && s_pos.y < water_z + 0.98 && length(s_pos.xz - hit_xz) <= r * 0.095 + 0.42) {
                min_dist = min(min_dist, r);
                let seid = textureLoad(tex_entity_id, sp, 0).x;
                let slayer = (seid >> 24u) & 127u;
                if (slayer != 0u) {
                    hit_body = 1.0;
                }
            }
        }
    }
    let depth_shore = clamp(sub_depth * 28.0, 0.0, 28.0);
    return vec2<f32>(min(min_dist, depth_shore), hit_body);
}

fn bayer4x4(cell: vec2<i32>) -> f32 {
    let x = ((cell.x % 4) + 4) % 4;
    let y = ((cell.y % 4) + 4) % 4;
    let idx = y * 4 + x;
    var m = array<f32, 16>(
         0.0,  8.0,  2.0, 10.0,
        12.0,  4.0, 14.0,  6.0,
         3.0, 11.0,  1.0,  9.0,
        15.0,  7.0, 13.0,  5.0,
    );
    return (m[idx] + 0.5) / 16.0;
}

fn hash21(p: vec2<f32>) -> f32 {
    let h = dot(p, vec2<f32>(127.1, 311.7));
    return fract(sin(h) * 43758.5453);
}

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
    var water_srgb_out = vec3<f32>(0.0);
    var water_level = -1e5;
    if (num_zones > 0u) {
        water_level = water_zones[0].deep_color_z.w;
    }
    let night = clamp(u_water.mood_params.x, 0.0, 1.0);
    let dusk = clamp(u_water.mood_params.y, 0.0, 1.0);

    for (var zi = 0u; zi < num_zones; zi = zi + 1u) {
        let z = water_zones[zi];
        let wz = z.deep_color_z.w;
        if (ray_dir.y < -0.005) {
            let t_hit = (wz - ray_origin.y) / ray_dir.y;
            if (t_hit > 0.0 && t_hit < opaque_dist) {
                let hit = ray_origin + ray_dir * t_hit;
                // Extend slightly beyond zone bounds along the open harbor horizon (+Z / +/-X)
                if (hit.x >= z.bounds_xy.x - 24.0 && hit.x <= z.bounds_xy.z + 24.0
                    && hit.z >= z.bounds_xy.y - 2.0 && hit.z <= z.bounds_xy.w + 24.0)
                {
                    // Snap ocean surface evaluation to WaterZone-configured 3D world texels (0.0 = continuous)
                    // while keeping per-pixel depth/silhouette occlusion razor-sharp against hulls & seawalls!
                    let water_texel = z.ocean_pixel.x;
                    let dither_amt = clamp(z.ocean_pixel.y, 0.0, 1.5);
                    let palette_steps = z.ocean_pixel.z;
                    let bathy_steps = z.ocean_pixel.w;
                    let snap_enabled = water_texel > 0.001;
                    let eff_texel = max(water_texel, 0.048);
                    let w_cell = vec2<i32>(floor(hit.xz / eff_texel));
                    let hit_q = select(hit.xz, (vec2<f32>(w_cell) + vec2<f32>(0.5)) * eff_texel, snap_enabled);
                    let bayer = mix(0.5, bayer4x4(w_cell), dither_amt);
                    let water_n = eval_water_normal_3d(z, hit_q, time_sec);
                    let sub_depth = max(wz - opaque_pos.y, 0.0);

                    // 1) Multi-octave domain-warped ocean currents field (Breakwater sea.js / harbor-vox.js parity!)
                    let pos = hit_q * 14.5;
                    let drift = time_sec * vec2<f32>(4.2, -2.8);
                    let roll = ocean_field(pos * 1.12 + drift);
                    let cross_sea = ocean_field(pos * vec2<f32>(1.46, 1.22) - drift.yx * 1.38 + vec2<f32>(118.0, 224.0));
                    let bend = vec2<f32>(cross_sea.x, roll.x) * 5.8 + vec2<f32>(roll.y, cross_sea.y) * 1.05;
                    let wind = vec2<f32>(pos.x - pos.y * 0.17, pos.y + pos.x * 0.25);
                    let chop = ocean_field(wind * 1.92 + vec2<f32>(5.4, 3.5) * time_sec + bend);
                    let fine = ocean_field(wind * vec2<f32>(4.8, 3.7) - drift * 1.20 + bend * 1.8);
                    let capillary = ocean_field(wind * vec2<f32>(9.3, 7.2) + drift * 1.60 + bend * 2.1);

                    let low = roll.y * 0.51 + cross_sea.y * 0.36 + chop.y * 0.31;
                    let high = fine.y * 0.57 + fine.z * 0.44 + capillary.z * 0.34;
                    let swell = low + 0.31 * high;
                    let deflect = bend * 0.30 + vec2<f32>(low + 0.14 * chop.z, cross_sea.z * 0.20 - roll.y) * 1.12;

                    // 2) True 3D shoreline & ship waterline distance field
                    let shore_info = estimate_shore_dist(px, dims, dims_f, hit.xz, wz, sub_depth);
                    let shore = shore_info.x;
                    let near_body = shore_info.y;

                    // 3) 3D Bathymetry -> turquoise lagoon shallows, sapphire bay, cobalt outer sea
                    let warped_z = (hit_q.y - z.bounds_xy.y) + 1.45 * roll.x + 0.62 * cross_sea.y;
                    let cove_slope = exp(-max(warped_z, 0.0) * 0.19);
                    let raw_depth_norm = exp(-sub_depth * 0.88);
                    let depth_norm = mix(cove_slope, raw_depth_norm, 0.50);
                    let outer_sea = smoothstep(5.2, 18.5, warped_z);
                    let coast_lift = 1.0 - smoothstep(1.5, 14.0, shore);
                    let bathy = clamp(
                        0.10 + depth_norm * 0.78 + coast_lift * 0.14 - outer_sea * 0.42 + 0.055 * roll.x,
                        -0.08,
                        1.08,
                    );
                    let shallow = smoothstep(0.36, 0.88, bathy);
                    let shelf = smoothstep(0.24, 0.64, bathy);
                    // Bayer-dithered stepped bathymetry contours driven by WaterZone ocean.bathy_steps
                    let bathy_in = bathy + 0.065 * roll.x + 0.045 * low;
                    let bathy_q = select(
                        bathy_in,
                        floor(bathy_in * bathy_steps + bayer * 0.65) / bathy_steps,
                        bathy_steps >= 1.0,
                    );
                    var wcol = lagoon_srgb(bathy_q);

                    // 4) Wave-refracted seabed / submerged pilings & sand ripples visible through clear shallow water
                    let px_snap = select(1, 2, dims.y >= 500);
                    let refr_px = clamp(
                        (px / px_snap) * px_snap + vec2<i32>(round(deflect * 0.95 + vec2<f32>(chop.x, fine.z) * 1.15)),
                        vec2<i32>(0),
                        dims - vec2<i32>(1),
                    );
                    let refr_d = textureLoad(tex_depth, refr_px, 0);
                    if (refr_d < 0.9995) {
                        let r_uv = (vec2<f32>(refr_px) + vec2<f32>(0.5)) / dims_f;
                        let r_ndc = vec2<f32>(r_uv.x * 2.0 - 1.0, 1.0 - r_uv.y * 2.0);
                        let r_pos = unproject_world(r_ndc, refr_d);
                        if (r_pos.y < wz + 0.05) {
                            let bed_srgb = linear_to_srgb_vec(filmic_tonemap(textureLoad(tex_lit, refr_px, 0).rgb));
                            let sand_ripple = sin(pos.y * 0.34 + pos.x * 0.08 + roll.x * 4.5);
                            let seafloor = bed_srgb * vec3<f32>(0.90, 0.98, 0.94)
                                + vec3<f32>(0.0, 0.032, 0.085)
                                + vec3<f32>(0.045, 0.038, 0.018) * (sand_ripple + 0.2) * shallow;
                            let bed_vis = exp(-max(wz - r_pos.y, 0.0) * 1.35) * (0.55 + 0.45 * cove_slope) * (0.72 + 0.14 * chop.x);
                            wcol = mix(wcol, seafloor, clamp(bed_vis * (0.36 + 0.48 * shallow), 0.0, 0.82));
                        }
                    }

                    // 5) Dual-layer animated Voronoi sun caustics shimmering across sunlit shallow water & bay shelf
                    let caustic_mask = smoothstep(0.32, 0.78, bathy);
                    if (caustic_mask > 0.005) {
                        let light_pos = pos + deflect * 0.72 + vec2<f32>(chop.y, roll.y) * 1.25 + vec2<f32>(roll.x, cross_sea.y) * 2.4;
                        let rays = ocean_field(light_pos * 2.15 + drift * 0.45);
                        let prism = ocean_field(light_pos.yx * 2.95 - drift * 0.74 + 2.8 * vec2<f32>(roll.x, cross_sea.x));
                        let caustic = 1.0 - smoothstep(0.008, 0.115, rays.a);
                        let glimmer = 1.0 - smoothstep(0.0, 0.078, prism.a);
                        let network = caustic * (0.54 + 0.48 * prism.x) + glimmer * (0.26 + 0.36 * rays.x);
                        let lens = smoothstep(0.05, 0.88, shallow * 0.74 + shelf * 0.26 + rays.x * 0.42 + 0.20 * roll.x);
                        // Crisp 2-level pixel-art caustic filaments (world-locked Bayer dithered)
                        let c_raw = (network + max(0.0, 0.20 - rays.a) * 0.42) * lens * caustic_mask;
                        let c_step = floor(clamp(c_raw * 3.6 + bayer * 0.42, 0.0, 3.0)) / 3.0;
                        wcol += vec3<f32>(0.17, 0.16, 0.095) * c_step * (0.54 + 0.46 * shallow);
                    }

                    // 6) Crisp pixel-art stepped wave facets, sharp wave rims & sunpath glints
                    let w_shadow = smoothstep(0.13, 0.50, -swell);
                    let w_slope = smoothstep(0.14, 0.56, swell);
                    let rim_raw = smoothstep(0.34, 0.58, swell + 0.14 * fine.z + 0.12 * capillary.y);
                    let rim = step(0.28 + 0.34 * bayer, rim_raw);
                    let facets = floor(5.0 * (w_slope - w_shadow) + bayer * 0.55) / 5.0;
                    wcol += vec3<f32>(0.040, 0.088, 0.098) * facets + vec3<f32>(0.012, 0.034, 0.042) * floor(high * 3.0 + 0.5) / 3.0;
                    wcol += vec3<f32>(0.18, 0.25, 0.27) * rim * (0.58 + 0.50 * step(0.35, chop.x));

                    let sun_axis = uv.x - 0.68 + (uv.y - 0.28) * 0.30 + 0.09 * roll.x;
                    let sunpath = exp(-sun_axis * sun_axis * 13.0) * (1.0 - smoothstep(0.15, 0.96, uv.y));
                    let shimmer = 0.52 * high + 0.37 * low + 0.35 * capillary.y + 0.16 * chop.z;
                    let spark = step(0.60 + 0.18 * bayer, shimmer + 0.22 * sunpath);
                    let sun_tint = mix(vec3<f32>(1.0, 0.96, 0.78), vec3<f32>(1.0, 0.68, 0.38), dusk);
                    wcol += sunpath * mix(vec3<f32>(0.10, 0.12, 0.09), vec3<f32>(0.18, 0.09, 0.04), dusk) * (0.78 + high);
                    wcol += sun_tint * (spark * (0.20 + 0.72 * sunpath) + 0.18 * rim * sunpath);

                    // 7) Crisp Pixel-Art Rolling Ocean Swell Breakers (approaching right into the breakwater & harbor!)
                    let foam_col = mix(
                        vec3<f32>(0.94, 0.99, 0.98),
                        vec3<f32>(0.74, 0.86, 0.96),
                        night * 0.85,
                    );
                    let aerated_col = mix(vec3<f32>(0.18, 0.84, 0.88), vec3<f32>(0.10, 0.28, 0.44), night);
                    let wave_period = max(z.ocean_surf.x, 1.0);
                    let wave_cycle = max(z.ocean_surf.y, 0.5);
                    let wave_omega = TAU / wave_cycle;
                    let wave_speed = wave_period / wave_cycle;
                    let shore_crash = max(z.ocean_surf.z, 0.0);
                    let shore_width_scale = clamp(z.params.y / 0.24, 0.25, 3.0);
                    let wave_curve = hit_q.x * 0.17 + 0.85 * sin(hit_q.x * 0.38 + time_sec * wave_omega) + 0.32 * cos(hit_q.x * 0.82 - time_sec * wave_omega);
                    let wave_phase = fract((hit_q.y - wave_curve + time_sec * wave_speed + 1.2) / wave_period) * wave_period - wave_period * 0.5;
                    let wave_dist = wave_phase * 14.0 + 5.2 * roll.x + 3.4 * low + 2.0 * chop.z;
                    let open_mask = smoothstep(1.2, 5.2, shore) * smoothstep(1.6, 5.6, warped_z);
                    let surge_denom = select(30.0, 18.0, wave_dist > 0.0);
                    let surge = exp(-abs(wave_dist) / surge_denom) * (1.0 - smoothstep(24.0, 42.0, abs(wave_dist))) * open_mask;
                    var wave_foam_amt = 0.0;
                    if (surge > 0.02) {
                        let crest = wave_dist + 4.0 * roll.x + 3.2 * low + 2.4 * chop.z;
                        let rough = high + 0.48 * capillary.x + 0.52 * chop.x;
                        // Stepped pixel-art wave face (deep trough shadow -> emerald swell -> crisp cyan foam -> pixel whitecap!)
                        let swell_band = floor(smoothstep(-0.85, 0.35, -crest * 0.11 + 0.16 * rough) * 5.0 + bayer * 0.50) / 5.0;
                        let breaker = mix(
                            vec3<f32>(0.008, 0.21, 0.39),
                            vec3<f32>(0.020, 0.72, 0.80),
                            swell_band,
                        ) + vec3<f32>(0.042, 0.082, 0.096) * facets;
                        let surge_mask = 0.5 * (step(0.14 + 0.28 * bayer, surge * 1.12) + step(0.42 + 0.30 * bayer, surge * 1.12));
                        wcol = mix(wcol, breaker, surge_mask * 0.66);

                        let b_foam = smoothstep(0.50, 0.92, 0.74 - abs(crest) * 0.062 + 0.62 * rough);
                        let curl = (1.0 - smoothstep(0.8, 5.6, abs(crest - 0.8))) * (0.72 + 0.58 * high);
                        let spray_dots = step(0.68, capillary.z + 0.28 * high) * smoothstep(0.16, 0.55, surge);
                        let foam_density = clamp(max(curl, b_foam) * surge * 1.38 + spray_dots * 0.45, 0.0, 1.0);
                        // 2-tier crisp pixel-art foam: aerated cyan collar + Bayer-dithered whitecap pixels (zero blurry haze!)
                        let cyan_px = step(0.24 + 0.26 * bayer, foam_density);
                        let white_px = step(0.46 + 0.30 * bayer, foam_density);
                        wcol = mix(wcol, aerated_col, cyan_px * 0.62);
                        wave_foam_amt = white_px * 0.92;
                        wcol = mix(wcol, foam_col, wave_foam_amt);
                    }

                    // 8) Contact shadow under ship hulls & stone seawalls
                    let shadow_edge = shore - 1.8 * roll.x - 1.2 * low;
                    let contact_shadow = mix(
                        vec3<f32>(0.54, 0.68, 0.78),
                        vec3<f32>(1.0),
                        smoothstep(0.5, 6.5, shadow_edge),
                    );
                    wcol *= contact_shadow;

                    // 9) Wave-warped 3D Screen-Space Planar Reflection (reflects guildhall, lighthouse, boats & lanterns!)
                    let refl_dir = normalize(reflect(ray_dir, normalize(mix(vec3<f32>(0.0, 1.0, 0.0), water_n, 0.28))));
                    var refl_col = vec3<f32>(0.0);
                    var refl_hit = 0.0;
                    var refl_em = 0.0;
                    for (var step_i = 1; step_i <= 20; step_i = step_i + 1) {
                        let step_d = f32(step_i) * 0.40;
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
                            let warp_x = round((swell * 2.4 + 1.5 * high + 1.4 * sin(pos.y * 0.32 + time_sec * 2.3)) * (0.4 + f32(step_i) * 0.10));
                            let warp_y = round((chop.y * 1.0 + fine.z * 0.85) * (0.3 + f32(step_i) * 0.06));
                            let sample_px = clamp(sp_px + vec2<i32>(i32(warp_x), i32(warp_y)), vec2<i32>(0), dims - vec2<i32>(1));
                            refl_col = linear_to_srgb_vec(filmic_tonemap(textureLoad(tex_lit, sample_px, 0).rgb));
                            refl_em = textureLoad(tex_normal_mat, sample_px, 0).w;
                            refl_hit = clamp(1.0 - f32(step_i) / 22.0, 0.18, 0.88);
                            break;
                        }
                    }
                    if (refl_hit > 0.01) {
                        let refl_tint = select(
                            refl_col * vec3<f32>(0.48, 0.60, 0.70),
                            refl_col * mix(1.08, 1.55, night),
                            refl_em > 0.35,
                        );
                        let refl_fade = select(refl_hit * (0.48 + 0.18 * high), 0.82, refl_em > 0.35);
                        wcol = mix(wcol, refl_tint, clamp(refl_fade * z.shallow_refl.w, 0.0, 0.72));
                    }

                    // 10) Dynamic Shore-Crashing Waves synced to incoming ocean swell phase + Pixel-Art Receding Lace Foam!
                    let swash_theta = TAU * ((hit_q.y - wave_curve + time_sec * wave_speed + 1.2) / wave_period) + roll.x * 1.15;
                    let swash_in = pow(0.5 + 0.5 * cos(swash_theta), 1.9);
                    let swash_ebb = pow(0.5 + 0.5 * sin(swash_theta - 0.65), 1.4);
                    let collar_boost = mix(1.0, 1.18, near_body);
                    var collar_foam_amt = 0.0;
                    if (shore_crash > 0.001) {
                        let surf_reach = mix(3.2, 14.5, swash_in) * collar_boost * clamp(shore_crash, 0.35, 2.2) * shore_width_scale;
                        let wash = shore + 1.65 * low + 0.72 * high - 3.2 * swash_in * clamp(shore_crash, 0.35, 1.8);
                        let fizz = 0.54 * fine.y + 0.64 * capillary.z + 0.46 * capillary.y;

                        let crash_tongue = (1.0 - smoothstep(0.0, surf_reach, max(wash, 0.0))) * (0.52 + 0.68 * fizz + 0.35 * swash_in);
                        let recoil_u = fract((shore - time_sec * 4.6 + 1.9 * low) / 7.4);
                        let ring_band = 1.0 - smoothstep(0.05, 0.24, abs(recoil_u - 0.32));
                        let ring_fade = (1.0 - smoothstep(2.0, 22.0 * collar_boost * shore_width_scale, shore)) * (0.45 + 0.55 * swash_ebb);
                        let lace_ring = ring_band * ring_fade * (0.54 + 0.72 * fizz);
                        let splash_spark = step(0.58, hash21(vec2<f32>(w_cell) + vec2<f32>(floor(time_sec * 8.0) * 13.7, 0.0)) * 0.45 + capillary.z * 0.75)
                            * smoothstep(0.45, 0.88, swash_in)
                            * (1.0 - smoothstep(1.5, 12.5 * shore_width_scale, shore));

                        let spume = clamp((crash_tongue + lace_ring + splash_spark * 0.85) * shore_crash, 0.0, 1.6);
                        let shore_cyan_px = step(0.20 + 0.28 * bayer, clamp(spume + (1.0 - smoothstep(1.0, (9.5 + 4.0 * swash_in) * shore_width_scale, shore)) * 0.45 * clamp(shore_crash, 0.0, 1.2), 0.0, 1.0));
                        let shore_white_px = step(0.42 + 0.34 * bayer, clamp(spume, 0.0, 1.0));
                        wcol = mix(wcol, aerated_col, shore_cyan_px * 0.54 * clamp(shore_crash, 0.0, 1.0));
                        collar_foam_amt = shore_white_px * 0.95 * clamp(shore_crash, 0.0, 1.0);
                        wcol = mix(wcol, foam_col, collar_foam_amt);
                    }

                    // 11) Day / Dusk / Night ocean physical grading
                    if (dusk > 0.01) {
                        let dusk_sea = wcol * vec3<f32>(0.88, 0.72, 0.76)
                            + vec3<f32>(0.06, 0.025, 0.035) * (0.45 + 0.55 * rim);
                        wcol = mix(wcol, dusk_sea, dusk * 0.58);
                    }
                    if (night > 0.01) {
                        var night_sea = wcol * vec3<f32>(0.19, 0.255, 0.385) + vec3<f32>(0.008, 0.028, 0.072);
                        night_sea += vec3<f32>(0.058, 0.098, 0.138) * (cross_sea.x * 0.55 + 0.45 * facets + rim * 0.88);
                        night_sea += vec3<f32>(0.17, 0.24, 0.32) * smoothstep(0.46, 0.84, shimmer + 0.28 * low);
                        // Soft moonlit silver-blue highlight on shoreline collars & curling wave foam
                        night_sea += vec3<f32>(0.16, 0.23, 0.32) * max(collar_foam_amt * 0.75, wave_foam_amt * 0.55);
                        wcol = mix(wcol, night_sea, night);
                    }

                    // 12) Shimmering broken-gold water light columns cast by 3D lighthouse & harbor lanterns!
                    let glow_power = mix(0.14, 0.98, max(night, dusk * 0.78));
                    let num_lights = min(u_water.counts.z, 32u);
                    for (var li = 0u; li < num_lights; li = li + 1u) {
                        let l = u_lights.lights[li];
                        if (l.color_intensity.w <= 0.05) {
                            continue;
                        }
                        let l_clip = u_water.view_proj * vec4<f32>(l.pos_radius.x, wz + 0.18, l.pos_radius.z, 1.0);
                        if (l_clip.w <= 0.05) {
                            continue;
                        }
                        let l_ndc = l_clip.xyz / l_clip.w;
                        let l_uv = vec2<f32>(l_ndc.x * 0.5 + 0.5, 0.5 - l_ndc.y * 0.5);
                        let delta = (uv - l_uv) * dims_f;
                        let d_scale = max(dims_f.y / 600.0, 0.65);
                        let max_reach = clamp(l.pos_radius.w * 16.5, 85.0, 205.0) * d_scale;
                        let strength = clamp(l.color_intensity.w * 0.34, 0.14, 0.88);
                        // Compact warm ripple pool right around waterfront lamps
                        let l_xz_dist = length(hit.xz - vec2<f32>(l.pos_radius.x, l.pos_radius.z));
                        let pool = exp(-(l_xz_dist * l_xz_dist) / max(l.pos_radius.w * l.pos_radius.w * 0.09, 1.6));
                        if (pool > 0.01) {
                            let pool_rip = smoothstep(0.18, 0.74, 0.36 + 0.50 * high + 0.38 * chop.y);
                            wcol += l.color_intensity.rgb * vec3<f32>(0.48, 0.32, 0.12) * pool * pool_rip * glow_power * strength * 0.22;
                        }
                        if (delta.y > -2.0 * d_scale && delta.y < max_reach && abs(delta.x) < 58.0 * d_scale) {
                            let dy = max(delta.y, 0.0);
                            let spread = (5.2 + (dy / d_scale) * 0.14) * d_scale;
                            let stagger = 0.54 * sin(dy * 0.26 + time_sec * 3.1) + 0.72 * fine.z + 0.52 * high;
                            let strand = (delta.x + spread * stagger) / spread;
                            let heat = exp(-strand * strand * 1.65) * (1.0 - smoothstep(10.0 * d_scale, max_reach, dy));
                            let broken = 0.54 * chop.y + 0.58 * capillary.z + 0.48 * fine.y + 0.36 * sin(dy * 0.52 - time_sec * 5.2);
                            let bars = step(0.32 + 0.26 * bayer, smoothstep(0.18, 0.68, broken));
                            let amber = mix(
                                vec3<f32>(0.16, 0.055, 0.012),
                                l.color_intensity.rgb * vec3<f32>(1.52, 1.18, 0.64),
                                bars,
                            );
                            wcol += amber * heat * (0.18 + 0.92 * bars) * glow_power * strength * (0.90 + 0.10 * sin(time_sec * 3.4 + f32(li) * 1.7));
                        }
                    }

                    // Cohesive voxel-matched pixel-art palette quantization driven by WaterZone ocean.palette_steps
                    let clamped_wcol = clamp(wcol, vec3<f32>(0.0), vec3<f32>(1.0));
                    water_srgb_out = select(
                        clamped_wcol,
                        floor(clamped_wcol * palette_steps + bayer * 0.72) / palette_steps,
                        palette_steps >= 1.0,
                    );
                    is_water_px = true;
                    break;
                }
            }
        }
    }

    // Wet waterline darkening + dynamic crashing wave spray climbing stone quay walls, breakwater & pilings!
    if (!is_water_px && num_zones > 0u && depth < 0.9995) {
        let wz0 = water_zones[0];
        let wall_splash_max = clamp(wz0.ocean_surf.w, 0.0, 1.2);
        let wall_crash = max(wz0.ocean_surf.z, 0.0);
        let h_above = opaque_pos.y - water_level;
        if (h_above > -0.05 && h_above < max(0.45, wall_splash_max + 0.28)) {
            let nm_w = textureLoad(tex_normal_mat, px, 0);
            if (nm_w.w < 0.30) {
                let wall_n = decode_oct_normal(nm_w.xy);
                let wall_texel = max(wz0.ocean_pixel.x, 0.048);
                let wall_dither = clamp(wz0.ocean_pixel.y, 0.0, 1.5);
                let wall_q = floor(opaque_pos / wall_texel) * wall_texel;
                let wall_cell = vec2<i32>(i32(floor((opaque_pos.x + opaque_pos.z) / wall_texel)), i32(floor(opaque_pos.y / wall_texel)));
                let wall_bayer = mix(0.5, bayer4x4(wall_cell), wall_dither);
                let w_period = max(wz0.ocean_surf.x, 1.0);
                let w_cycle = max(wz0.ocean_surf.y, 0.5);
                let w_omega = TAU / w_cycle;
                let w_speed = w_period / w_cycle;
                let w_curve = wall_q.x * 0.17 + 0.85 * sin(wall_q.x * 0.38 + time_sec * w_omega) + 0.32 * cos(wall_q.x * 0.82 - time_sec * w_omega);
                let wall_swash_theta = TAU * ((wall_q.z - w_curve + time_sec * w_speed + 1.2) / w_period);
                let wall_surge = pow(0.5 + 0.5 * cos(wall_swash_theta), 1.9);
                let wet_h = h_above - (0.06 + 0.18 * wall_surge);
                let wet_dark = mix(vec3<f32>(0.50, 0.66, 0.76), vec3<f32>(1.0), smoothstep(0.0, 0.32, wet_h));
                color *= wet_dark;

                let is_wall_face = 1.0 - smoothstep(0.55, 0.82, wall_n.y);
                if (is_wall_face > 0.05 && wall_splash_max > 0.01 && wall_crash > 0.01) {
                    let splash_h = 0.06 + wall_splash_max * wall_surge + 0.06 * sin(wall_q.x * 5.2 + time_sec * 3.6);
                    let splash_mask = (1.0 - smoothstep(0.0, splash_h, max(h_above, 0.0)))
                        * smoothstep(0.22, 0.82, wall_surge) * is_wall_face * clamp(wall_crash, 0.0, 1.4);
                    let wall_spray_noise = hash21(vec2<f32>(wall_cell) + vec2<f32>(floor(time_sec * 8.0) * 7.3, 1.9));
                    let wall_foam_px = step(0.34 + 0.36 * wall_bayer, splash_mask * (0.85 + 0.55 * wall_spray_noise));
                    let spray_dots = step(0.84, wall_spray_noise) * smoothstep(0.45, 0.90, wall_surge)
                        * (1.0 - smoothstep(splash_h * 0.7, splash_h + 0.18, max(h_above, 0.0))) * is_wall_face;
                    if (max(wall_foam_px, spray_dots) > 0.5) {
                        let wall_foam_srgb = mix(vec3<f32>(0.90, 0.97, 0.97), vec3<f32>(0.34, 0.48, 0.62), night);
                        color = mix(color, srgb_to_linear_vec(wall_foam_srgb), 0.88 * clamp(wall_crash, 0.0, 1.0));
                    }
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
    var mapped = filmic_tonemap(color);
    if (is_water_px) {
        let bloom_srgb = linear_to_srgb_vec(sample_emissive_bloom(px, dims) * 0.45);
        mapped = srgb_to_linear_vec(clamp(water_srgb_out + bloom_srgb, vec3<f32>(0.0), vec3<f32>(1.0)));
    }
    return vec4<f32>(mapped, 1.0);
}
