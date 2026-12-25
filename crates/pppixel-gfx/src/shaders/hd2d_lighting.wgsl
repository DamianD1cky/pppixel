struct Hd2DLightingUniforms {
    inv_view_proj: mat4x4<f32>,
    light_view_proj: mat4x4<f32>,
    cam_eye_fog: vec4<f32>,          // xyz = eye pos, w = fog density
    sun_dir_intensity: vec4<f32>,    // xyz = sun dir in Y-up render space, w = intensity
    sun_color_pad: vec4<f32>,        // rgb = sun color
    ambient_color_intensity: vec4<f32>,
    shadow_tint_pad: vec4<f32>,
    stage_size_lights: vec4<f32>,    // x = w, y = h, z = num_point_lights, w = shadow_tex_size
    shimmer_studio: vec4<f32>,       // x = shimmer_strength, y = shimmer_phase, z = studio_backdrop (0/1), w = time_sec
};

struct MaterialTableGpu {
    mats: array<vec4<f32>, 256>,
};

struct PointLight3DGpu {
    pos_radius: vec4<f32>,       // xyz = Y-up render pos, w = radius
    color_intensity: vec4<f32>,  // rgb = color, w = intensity
};

struct PointLights3DUniforms {
    lights: array<PointLight3DGpu, 32>,
};

@group(0) @binding(0) var<uniform> u_lit: Hd2DLightingUniforms;
@group(0) @binding(1) var<uniform> u_mats: MaterialTableGpu;
@group(0) @binding(2) var<uniform> u_lights: PointLights3DUniforms;

@group(1) @binding(0) var tex_albedo: texture_2d<f32>;
@group(1) @binding(1) var tex_normal_mat: texture_2d<f32>;
@group(1) @binding(2) var tex_world_height: texture_2d<f32>;
@group(1) @binding(3) var tex_depth: texture_depth_2d;
@group(1) @binding(4) var tex_shadow: texture_depth_2d;
@group(1) @binding(5) var samp_shadow: sampler_comparison;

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

fn reconstruct_world_pos(px: vec2<i32>, dims: vec2<f32>, depth: f32) -> vec3<f32> {
    let uv = (vec2<f32>(px) + vec2<f32>(0.5)) / dims;
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let h = u_lit.inv_view_proj * vec4<f32>(ndc, depth, 1.0);
    let inv_w = select(1.0 / h.w, 1.0, abs(h.w) < 1e-6);
    return h.xyz * inv_w;
}

fn sample_shadow_pcf(world_pos: vec3<f32>, world_n: vec3<f32>, sun_dir: vec3<f32>) -> f32 {
    let ndl = max(dot(world_n, sun_dir), 0.0);
    let bias_n = mix(0.065, 0.025, ndl);
    let p = world_pos + world_n * bias_n + sun_dir * 0.025;
    let lp = u_lit.light_view_proj * vec4<f32>(p, 1.0);
    let inv_w = select(1.0 / lp.w, 1.0, abs(lp.w) < 1e-6);
    let l_ndc = lp.xyz * inv_w;
    let s_uv = vec2<f32>(l_ndc.x * 0.5 + 0.5, 0.5 - l_ndc.y * 0.5);
    let s_z = clamp(l_ndc.z - 0.0006, 0.0, 1.0);
    let texel = 1.0 / max(u_lit.stage_size_lights.w, 512.0);

    var sum = 0.0;
    for (var dy = -1; dy <= 1; dy = dy + 1) {
        for (var dx = -1; dx <= 1; dx = dx + 1) {
            let uv = clamp(
                s_uv + vec2<f32>(f32(dx), f32(dy)) * texel * 1.15,
                vec2<f32>(0.0005),
                vec2<f32>(0.9995),
            );
            sum += textureSampleCompare(tex_shadow, samp_shadow, uv, s_z);
        }
    }
    let in_bounds = s_uv.x >= 0.0 && s_uv.x <= 1.0 && s_uv.y >= 0.0 && s_uv.y <= 1.0 && l_ndc.z >= 0.0 && l_ndc.z <= 1.0;
    return select(1.0, sum / 9.0, in_bounds);
}

fn compute_contact_ao(px: vec2<i32>, dims_i: vec2<i32>, dims_f: vec2<f32>, world_pos: vec3<f32>, world_n: vec3<f32>) -> f32 {
    var offsets = array<vec2<i32>, 8>(
        vec2<i32>(-2, 0), vec2<i32>(2, 0), vec2<i32>(0, -2), vec2<i32>(0, 2),
        vec2<i32>(-4, -3), vec2<i32>(4, -3), vec2<i32>(-4, 3), vec2<i32>(4, 3),
    );
    var occ = 0.0;
    for (var i = 0; i < 8; i = i + 1) {
        let sp = clamp(px + offsets[i], vec2<i32>(0), dims_i - vec2<i32>(1));
        let sd = textureLoad(tex_depth, sp, 0);
        if (sd >= 0.9998) {
            continue;
        }
        let sp_pos = reconstruct_world_pos(sp, dims_f, sd);
        let diff = sp_pos - world_pos;
        let dist = length(diff);
        if (dist > 0.04 && dist < 1.15) {
            let dir = diff / dist;
            let n_dot = max(dot(world_n, dir) - 0.14, 0.0);
            let range_w = 1.0 - smoothstep(0.18, 1.15, dist);
            occ += n_dot * range_w;
        }
    }
    return clamp(1.0 - occ * 0.24, 0.42, 1.0);
}

fn bayer4x4(px: vec2<i32>) -> f32 {
    let x = px.x & 3;
    let y = px.y & 3;
    let idx = y * 4 + x;
    var lut = array<f32, 16>(
        0.0,  8.0,  2.0, 10.0,
       12.0,  4.0, 14.0,  6.0,
        3.0, 11.0,  1.0,  9.0,
       15.0,  7.0, 13.0,  5.0,
    );
    return (lut[idx] + 0.5) / 16.0;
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
fn fs_lighting_3d(@builtin(position) clip_pos: vec4<f32>) -> @location(0) vec4<f32> {
    let dims_i = vec2<i32>(textureDimensions(tex_albedo, 0));
    let dims_f = vec2<f32>(dims_i);
    let px = clamp(vec2<i32>(clip_pos.xy), vec2<i32>(0), dims_i - vec2<i32>(1));

    let depth = textureLoad(tex_depth, px, 0);
    let albedo = textureLoad(tex_albedo, px, 0).rgb;
    let nm = textureLoad(tex_normal_mat, px, 0);
    let world_n = decode_oct_normal(nm.xy);
    let mat_idx = min(u32(round(nm.z * 255.0)), 255u);
    let emissive = nm.w;
    let mat = u_mats.mats[mat_idx];
    let roughness = clamp(mat.x, 0.12, 1.0);
    let spec_strength = mat.y;
    let posterize_steps = mat.z;
    let rim_strength = mat.w;

    let world_pos = reconstruct_world_pos(px, dims_f, depth);
    let sun_dir = normalize(u_lit.sun_dir_intensity.xyz);

    // Uniform control flow shadow evaluation (required by WGSL spec for textureSampleCompare)
    let shadow_vis = sample_shadow_pcf(world_pos, world_n, sun_dir);

    // Sky backdrop for far-plane pixels
    let v_y = 1.0 - (f32(px.y) / max(dims_f.y, 1.0));
    let uv_screen = (vec2<f32>(px) + vec2<f32>(0.5)) / max(dims_f, vec2<f32>(1.0));
    let amb_vis = u_lit.ambient_color_intensity.rgb * max(u_lit.ambient_color_intensity.w, 0.12);
    let sun_vis_sky = u_lit.sun_color_pad.rgb * min(u_lit.sun_dir_intensity.w, 1.2) * 0.52;
    let sky_horizon = mix(amb_vis * 1.15, sun_vis_sky, 0.38);
    let sky_zenith = amb_vis * 0.42;
    var sky_col = mix(sky_horizon, sky_zenith, smoothstep(0.0, 0.85, v_y));
    if (u_lit.shimmer_studio.z > 0.5) {
        let centered = uv_screen - vec2<f32>(0.5, 0.5);
        let vig = clamp(1.0 - dot(centered, centered) * 1.35, 0.25, 1.0);
        let wall_base = vec3<f32>(0.016, 0.015, 0.022) * (0.65 + 0.55 * vig);
        let ray = uv_screen - vec2<f32>(-0.18, -0.22);
        let ang = atan2(ray.y, ray.x);
        let r_len = length(ray);
        let t_s = u_lit.shimmer_studio.w;
        let shaft = 0.5 + 0.5 * sin(ang * 14.0 + t_s * 0.35) * cos(ang * 7.0 - t_s * 0.22);
        let beam = smoothstep(0.58, 0.08, abs(ang - 0.78)) * exp(-r_len * 1.35) * (0.35 + 0.65 * shaft);
        let shaft_col = mix(vec3<f32>(0.18, 0.13, 0.19), u_lit.sun_color_pad.rgb * 0.18, 0.45);
        sky_col = wall_base + shaft_col * beam * 0.55;
    }

    if (depth >= 0.9999) {
        return vec4<f32>(sky_col, 1.0);
    }

    let view_dir = normalize(u_lit.cam_eye_fog.xyz - world_pos);
    let ao = compute_contact_ao(px, dims_i, dims_f, world_pos, world_n);

    // Directional dusk sun + hemisphere ambient + shadow tint
    let ndl = max(dot(world_n, sun_dir), 0.0);
    let half_v = normalize(sun_dir + view_dir);
    let shininess = mix(48.0, 6.0, roughness);
    let spec = pow(max(dot(world_n, half_v), 0.0), shininess) * spec_strength * (0.25 + 0.75 * ndl);
    let fresnel_rim = pow(1.0 - max(dot(world_n, view_dir), 0.0), 2.8) * rim_strength * (0.35 + 0.65 * shadow_vis);

    let hemi = world_n.y * 0.5 + 0.5;
    let sky_bounce = u_lit.ambient_color_intensity.rgb * u_lit.ambient_color_intensity.w * 1.18;
    let ground_bounce = u_lit.shadow_tint_pad.rgb * 0.72 + vec3<f32>(0.08, 0.06, 0.05);
    let ambient = mix(ground_bounce, sky_bounce, hemi) * ao;

    let shadow_fill = mix(u_lit.shadow_tint_pad.rgb * 0.85, vec3<f32>(1.0), shadow_vis);
    var sun_factor = ndl * shadow_vis;
    var spec_factor = spec * shadow_vis;
    var ramp_tint = vec3<f32>(1.0);
    if (posterize_steps >= 2.0) {
        let steps = clamp(posterize_steps, 2.0, 12.0);
        let dither = (bayer4x4(px) - 0.5) * (0.28 / steps);
        sun_factor = clamp(floor((sun_factor + dither) * steps + 0.5) / steps, 0.0, 1.0);
        spec_factor = select(0.0, spec_factor * 1.15, spec_factor > 0.14);
        let cool_shadow = mix(u_lit.shadow_tint_pad.rgb * 1.25 + vec3<f32>(0.22, 0.24, 0.34), vec3<f32>(1.0), clamp(sun_factor * 1.4, 0.0, 1.0));
        let warm_hi = mix(vec3<f32>(1.0), vec3<f32>(1.07, 1.02, 0.92), smoothstep(0.45, 1.0, sun_factor));
        ramp_tint = cool_shadow * warm_hi;
    }
    let direct_sun = u_lit.sun_color_pad.rgb * u_lit.sun_dir_intensity.w * sun_factor;
    var lit = albedo * (ambient + direct_sun) * mix(vec3<f32>(1.0), shadow_fill, 0.25) * ramp_tint;
    lit += u_lit.sun_color_pad.rgb * (spec_factor * 0.65 + fresnel_rim * 0.22);

    // Real 3D point lights (harbor lanterns & tavern doorway/window warmth)
    let num_lights = min(u32(u_lit.stage_size_lights.z), 32u);
    for (var li = 0u; li < num_lights; li = li + 1u) {
        let l = u_lights.lights[li];
        let to_l = l.pos_radius.xyz - world_pos;
        let dist = length(to_l);
        let radius = max(l.pos_radius.w, 0.1);
        if (dist < radius) {
            let l_dir = to_l / max(dist, 0.001);
            let att = pow(clamp(1.0 - dist / radius, 0.0, 1.0), 1.85);
            // Slight wrap lighting so warm lantern glow gently hugs masonry & character silhouettes
            let wrap_ndl = clamp((dot(world_n, l_dir) + 0.25) / 1.25, 0.0, 1.0);
            let l_half = normalize(l_dir + view_dir);
            let l_spec = pow(max(dot(world_n, l_half), 0.0), shininess) * spec_strength * 0.45;
            let rad_col = l.color_intensity.rgb * (l.color_intensity.w * att);
            lit += (albedo * wrap_ndl + vec3<f32>(l_spec)) * rad_col;
        }
    }

    // Self-illuminated emissive windows & lantern glass
    lit += albedo * (emissive * 2.15);

    // Animated metallic blade/weapon shimmer comet sweep (core + leading hairline + trailing streaks)
    let shimmer_strength = u_lit.shimmer_studio.x;
    if (shimmer_strength > 0.01 && world_pos.y > 0.18) {
        let s_coord = world_pos.x * 0.70 + world_pos.y * 0.71 + world_pos.z * 0.16;
        let phase = fract(u_lit.shimmer_studio.y);
        let sweep_head = phase * 9.6 - 2.6;
        let dx = s_coord - sweep_head;
        let core = exp(-((dx / 0.13) * (dx / 0.13)));
        let lead = exp(-(((dx - 0.34) / 0.045) * ((dx - 0.34) / 0.045)));
        let tail_t = clamp(-dx / 1.75, 0.0, 1.0);
        let tail = select(0.0, pow(1.0 - tail_t, 1.85), dx <= 0.0 && dx > -1.75);
        let streak_a = exp(-(((tail_t - 0.32) / 0.045) * ((tail_t - 0.32) / 0.045))) * tail;
        let streak_b = exp(-(((tail_t - 0.58) / 0.032) * ((tail_t - 0.58) / 0.032))) * tail;
        let luma = dot(albedo, vec3<f32>(0.299, 0.587, 0.114));
        let view_glint = 0.45 + 0.55 * pow(max(dot(world_n, half_v), 0.0), 4.0);
        let surface_mask = smoothstep(0.02, 0.16, luma) * smoothstep(0.18, 0.55, world_pos.y);
        let glint_energy = (core * 1.15 + lead * 0.70 + tail * 0.24 + (streak_a + streak_b) * 0.55)
            * shimmer_strength * surface_mask * view_glint;
        let tint = mix(vec3<f32>(1.0, 0.88, 0.96), vec3<f32>(1.0, 0.98, 0.92), core);
        lit += tint * glint_energy;
    }

    // Subtle dusk atmospheric perspective fog for deep 3D separation
    let cam_dist = length(u_lit.cam_eye_fog.xyz - world_pos);
    let fog_t = clamp((cam_dist - 15.0) * u_lit.cam_eye_fog.w, 0.0, 0.48);
    let fog_col = mix(u_lit.ambient_color_intensity.rgb * 0.65, u_lit.sun_color_pad.rgb * 0.55, 0.35);
    lit = mix(lit, fog_col, fog_t);

    return vec4<f32>(max(lit, vec3<f32>(0.0)), 1.0);
}
