struct WaterUniforms {
    // x = virtual_w, y = virtual_h, z = cam_snap_x, w = cam_snap_y
    cam_params0: vec4<f32>,
    // x = ppu, y = foreshorten_y, z = height_scale_y, w = time_sec
    cam_params1: vec4<f32>,
    sun_dir_bloom: vec4<f32>,
    sun_color_pad: vec4<f32>,
    sky_ambient_pad: vec4<f32>,
    counts: vec4<u32>, // x = num_zones, y = num_ripples
};

struct GerstnerWaveGpu {
    dir_amp_len: vec4<f32>, // xy = dir, z = amplitude, w = wavelength
    steep_speed: vec4<f32>, // x = steepness, y = speed
};

struct WaterZoneGpu {
    bounds_xy: vec4<f32>,   // min_x, min_y, max_x, max_y
    deep_color_z: vec4<f32>, // rgb = deep_color, w = water_z
    shallow_refl: vec4<f32>, // rgb = shallow_color, w = reflection_intensity
    params: vec4<f32>,       // x = refl_vertical_scale, y = foam_shore_width, z = wave_count
    waves: array<GerstnerWaveGpu, 4>,
};

struct WaterRippleGpu {
    origin_birth_amp: vec4<f32>,
    wavelength_speed: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u_water: WaterUniforms;
@group(0) @binding(1) var<storage, read> water_zones: array<WaterZoneGpu>;
@group(0) @binding(2) var<storage, read> water_ripples: array<WaterRippleGpu>;

@group(1) @binding(0) var tex_lit: texture_2d<f32>;
@group(1) @binding(1) var tex_world_height: texture_2d<f32>;
@group(1) @binding(2) var tex_normal_mat: texture_2d<f32>;

const TAU: f32 = 6.28318530718;

fn stage_px_to_world_xy(stage_px: vec2<f32>, ground_z: f32) -> vec2<f32> {
    let half_w = u_water.cam_params0.x * 0.5 + 1.0;
    let half_h = u_water.cam_params0.y * 0.5 + 1.0;
    let world_px_x = stage_px.x - half_w + u_water.cam_params0.z;
    let world_px_y = stage_px.y - half_h + u_water.cam_params0.w;
    let ppu = max(u_water.cam_params1.x, 1.0);
    let foreshorten = max(u_water.cam_params1.y, 0.25);
    let h_scale = u_water.cam_params1.z;
    let x = world_px_x / ppu;
    let y = (world_px_y / ppu + ground_z * h_scale) / foreshorten;
    return vec2<f32>(x, y);
}

fn eval_zone_water_normal(zone: WaterZoneGpu, pos_xy: vec2<f32>, time_sec: f32) -> vec3<f32> {
    var dh_dx = 0.0;
    var dh_dy = 0.0;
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
        let phase = k * (dot(dir, pos_xy) - w.steep_speed.y * time_sec);
        let deriv = amp * k * cos(phase);
        dh_dx += deriv * dir.x;
        dh_dy += deriv * dir.y;
    }

    let ripple_count = min(u_water.counts.y, 32u);
    for (var ri = 0u; ri < ripple_count; ri = ri + 1u) {
        let r = water_ripples[ri];
        let age = time_sec - r.origin_birth_amp.z;
        if (age < 0.0 || age > 4.0) {
            continue;
        }
        let delta = pos_xy - r.origin_birth_amp.xy;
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
        dh_dy += deriv * (delta.y / dist);
    }

    return normalize(vec3<f32>(-dh_dx, -dh_dy, 1.0));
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
        let weight = select(0.06, 0.14, i < 4) * (0.4 + 0.6 * em);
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
fn fs_water_ssr(@builtin(position) clip_pos: vec4<f32>) -> @location(0) vec4<f32> {
    let dims = vec2<i32>(textureDimensions(tex_lit, 0));
    let px = clamp(vec2<i32>(clip_pos.xy), vec2<i32>(0), dims - vec2<i32>(1));

    var color = textureLoad(tex_lit, px, 0).rgb;
    let world_h = textureLoad(tex_world_height, px, 0).x;
    let time_sec = u_water.cam_params1.w;
    let num_zones = min(u_water.counts.x, 16u);

    var in_water = false;
    var active_zone: WaterZoneGpu;
    var world_xy = vec2<f32>(0.0);

    for (var zi = 0u; zi < num_zones; zi = zi + 1u) {
        let z = water_zones[zi];
        let wz = z.deep_color_z.w;
        if (world_h <= wz + 0.01) {
            let pxy = stage_px_to_world_xy(clip_pos.xy, wz);
            if (pxy.x >= z.bounds_xy.x && pxy.x <= z.bounds_xy.z
                && pxy.y >= z.bounds_xy.y && pxy.y <= z.bounds_xy.w) {
                in_water = true;
                active_zone = z;
                world_xy = pxy;
                break;
            }
        }
    }

    if (in_water) {
        let water_z = active_zone.deep_color_z.w;
        let water_n = eval_zone_water_normal(active_zone, world_xy, time_sec);
        let depth_below = max(water_z - world_h, 0.0);

        // Detect vertical quay/dock shoreline proximity by scanning upward up to 72 stage pixels.
        var shore_px = 99.0;
        for (var sd = 1; sd <= 72; sd = sd + 1) {
            let sy = px.y - sd;
            if (sy < 0) {
                break;
            }
            let sh = textureLoad(tex_world_height, vec2<i32>(px.x, sy), 0).x;
            if (sh > water_z + 0.0005) {
                shore_px = f32(sd);
                break;
            }
        }
        let bed_shallow = select(0.0, clamp(1.0 - depth_below * 1.6, 0.0, 1.0), world_h > -3.5);
        let edge_shallow = clamp(1.0 - (shore_px - 1.0) / 18.0, 0.0, 1.0);
        let shallow_t = max(bed_shallow, edge_shallow * 0.72);
        let water_tint = mix(active_zone.deep_color_z.rgb, active_zone.shallow_refl.rgb, shallow_t);
        let dock_ao = mix(0.56, 1.0, clamp((shore_px - 1.0) / 6.0, 0.0, 1.0));

        // 2.5D Planar + Relief Screen-Space Reflection (SSR) mirroring above-water geometry
        // across the shoreline with horizontal pixel-wave scanline ripple distortion.
        let refl_scale = max(active_zone.params.x, 0.2);
        let wave_row = sin(f32(px.y) * 0.95 + world_xy.x * 2.4 + time_sec * 3.1);
        let perturb_x = i32(round(wave_row * 1.4 + water_n.x * 2.5));
        var refl_color = u_water.sky_ambient_pad.rgb * 0.35;
        var refl_hit = 0.0;

        if (shore_px <= 72.0) {
            let shore_y = px.y - i32(shore_px);
            let mirror_offset = i32(round(shore_px * refl_scale));
            let mirror_y = shore_y - mirror_offset;
            if (mirror_y >= 0 && mirror_y < dims.y) {
                let sx = clamp(px.x + perturb_x, 0, dims.x - 1);
                let sp = vec2<i32>(sx, mirror_y);
                let sampled = textureLoad(tex_lit, sp, 0).rgb;
                let uv_y = f32(mirror_y) / max(f32(dims.y), 1.0);
                let top_edge_fade = smoothstep(0.0, 0.12, uv_y);
                let dist_fade = clamp(1.0 - shore_px / 76.0, 0.24, 0.92);
                let luma = dot(sampled, vec3<f32>(0.299, 0.587, 0.114));
                let bright_boost = 1.0 + smoothstep(0.55, 1.15, luma) * 0.45;
                refl_color = mix(
                    u_water.sky_ambient_pad.rgb * 0.35,
                    sampled * bright_boost,
                    top_edge_fade,
                );
                refl_hit = dist_fade * top_edge_fade;
            }
        }

        let view_dir = normalize(vec3<f32>(0.0, 0.42, 0.90));
        let fresnel = clamp(0.46 + 0.44 * pow(1.0 - max(dot(water_n, view_dir), 0.0), 2.2), 0.38, 0.92);
        let refl_weight = clamp(active_zone.shallow_refl.w * fresnel * max(refl_hit, 0.08), 0.0, 0.78);

        // Crisp pixel-art horizontal wave bands & fine glints (zero blurry polka-dot blobs).
        let band_a = sin(world_xy.y * 10.5 + sin(world_xy.x * 2.1 + time_sec * 1.4) * 1.6 - time_sec * 2.2);
        let band_b = sin(world_xy.x * 4.8 - world_xy.y * 6.2 + time_sec * 1.9);
        let crest = step(0.84, band_a * 0.65 + band_b * 0.35);
        let glint_mask = step(0.93, band_a * 0.55 + band_b * 0.45 + water_n.y * 0.25);
        let wave_luma = clamp(0.90 + (band_a * 0.08) + crest * 0.12, 0.76, 1.18);

        var water_col = mix(water_tint * wave_luma * dock_ao, refl_color, refl_weight);
        water_col += u_water.sun_color_pad.rgb * (glint_mask * 0.24 + crest * 0.05);

        // Organic pixel-broken shoreline foam instead of a harsh solid white horizontal seam.
        let shore_break = sin(world_xy.x * 7.5 + time_sec * 2.1) * 0.5 + sin(world_xy.x * 13.0 - time_sec * 1.4) * 0.5;
        let foam_reach = 1.6 + shore_break * 1.1;
        let dock_foam = select(0.0, 1.0 - clamp((shore_px - 1.0) / max(foam_reach, 0.6), 0.0, 1.0), shore_px <= foam_reach + 1.0);
        let foam_dither = step(0.15, fract(sin(dot(vec2<f32>(f32(px.x), f32(px.y)), vec2<f32>(12.9898, 78.233))) * 43758.5453));
        let foam = dock_foam * (0.26 + 0.16 * foam_dither);
        water_col = mix(water_col, vec3<f32>(0.76, 0.88, 0.94), foam);
        color = water_col;
    }

    color += sample_emissive_bloom(px, dims);
    let mapped = filmic_tonemap(color);
    return vec4<f32>(mapped, 1.0);
}
