struct ResolveUniforms {
    inv_view_proj: mat4x4<f32>,
    sun_dir_night: vec4<f32>,       // xyz = sun_dir, w = night
    gi_origin_voxel: vec4<f32>,     // xyz = gi_origin, w = gi_voxel_size
    gi_dims_enabled: vec4<f32>,     // xyz = gi_dims, w = gi_enabled (0/1)
    silhouette_rgba: vec4<f32>,     // rgb = silhouette_color, w = silhouette_mode (0=TintDarkCool, 1=SolidColor, 2=Off)
    compression0: vec4<f32>,        // x = outline_px, y = ground_outline, z = convex_steps, w = concave_steps
    compression1: vec4<f32>,        // x = preserve_emissive, y = dither_strength, z = ramp_steps, w = debug_view
    screen_params: vec4<f32>,       // x = virtual_w, y = virtual_h, z = light_count, w = time
    bg_color_grid: vec4<f32>,       // rgb = background color, w = show_grid
    light_pos_rad: array<vec4<f32>, 16>,
    light_col_int: array<vec4<f32>, 16>,
    light_dir_inner: array<vec4<f32>, 16>,
    light_outer_wet: array<vec4<f32>, 16>,
    atmosphere_params: vec4<f32>,   // x = effective_time_of_day (0..1), y = fog_density, z = global_wetness, w = water_enabled
    fog_color_pad: vec4<f32>,       // rgb = fog_color, w = water_level_y
    tilemap_bounds: vec4<f32>,      // x = origin_x, y = origin_z, z = width_f32, w = height_f32
    water_params: vec4<f32>,        // x = wave_count, y = caustic_intensity, z = reflection_vertical_scale, w = reflection_intensity
    gerstner_waves: array<vec4<f32>, 4>, // x = dir_x, y = dir_z, z = amplitude, w = wavelength
    gerstner_extra: array<vec4<f32>, 4>, // x = speed, y = steepness, z = foam_shore_width, w = 0
    ripples_pos_age: array<vec4<f32>, 16>, // x = pos_x, y = pos_z, z = age, w = active (0/1)
    ripples_meta: array<vec4<f32>, 16>,    // x = amplitude, y = radius, z = speed, w = decay
};

@group(0) @binding(0)
var<uniform> res: ResolveUniforms;
@group(0) @binding(1)
var gbuf_rt0: texture_2d<f32>;
@group(0) @binding(2)
var gbuf_rt1: texture_2d<f32>;
@group(0) @binding(3)
var gbuf_depth: texture_depth_2d;
@group(0) @binding(4)
var palette_lut: texture_2d_array<f32>;
@group(0) @binding(5)
var voxel_gi_tex: texture_3d<f32>;
@group(0) @binding(6)
var nearest_sampler: sampler;
@group(0) @binding(7)
var linear_sampler: sampler;
@group(0) @binding(8)
var tile_surface_tex: texture_2d<f32>;

struct FullscreenOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_resolve(@builtin(vertex_index) vid: u32) -> FullscreenOut {
    var pos = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 3.0, -1.0),
        vec2<f32>(-1.0,  3.0),
    );
    var out: FullscreenOut;
    let p = pos[vid];
    out.clip_pos = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return out;
}

struct ResolveFragOut {
    @location(0) color: vec4<f32>,
    @builtin(frag_depth) depth: f32,
};

struct UnpackedGbuf {
    ramp_id: u32,
    mat_type: u32,
    layer_ground: bool,
    emissive_5b: u32,
    cavity_ao: f32,
    normal_idx: u32,
    flags: u32,
    object_id: u32,
    part_id: u32,
    depth: f32,
};

fn load_subpixel(coord: vec2<i32>, max_coord: vec2<i32>) -> UnpackedGbuf {
    let c = clamp(coord, vec2<i32>(0), max_coord);
    let rt0 = textureLoad(gbuf_rt0, c, 0);
    let rt1 = textureLoad(gbuf_rt1, c, 0);
    let d = textureLoad(gbuf_depth, c, 0);

    let r0 = u32(round(rt0.r * 255.0));
    let g0 = u32(round(rt0.g * 255.0));
    let a0 = u32(round(rt0.a * 255.0));

    let r1 = u32(round(rt1.r * 255.0));
    let g1 = u32(round(rt1.g * 255.0));
    let b1 = u32(round(rt1.b * 255.0));
    let a1 = u32(round(rt1.a * 255.0));

    var out: UnpackedGbuf;
    out.ramp_id = r0;
    out.mat_type = g0 & 0x03u;
    out.layer_ground = ((g0 >> 2u) & 0x01u) != 0u;
    out.emissive_5b = (g0 >> 3u) & 0x1Fu;
    out.cavity_ao = rt0.b;
    out.normal_idx = a0 & 0x07u;
    out.flags = (a0 >> 3u) & 0x1Fu;
    out.object_id = r1 | (g1 << 8u);
    out.part_id = b1 | (a1 << 8u);
    out.depth = d;
    return out;
}

fn decode_normal(idx: u32) -> vec3<f32> {
    switch (idx) {
        case 0u: { return vec3<f32>( 1.0,  0.0,  0.0); }
        case 1u: { return vec3<f32>(-1.0,  0.0,  0.0); }
        case 2u: { return vec3<f32>( 0.0,  1.0,  0.0); }
        case 3u: { return vec3<f32>( 0.0, -1.0,  0.0); }
        case 4u: { return vec3<f32>( 0.0,  0.0,  1.0); }
        default: { return vec3<f32>( 0.0,  0.0, -1.0); }
    }
}

fn bayer4(px: vec2<i32>) -> f32 {
    let x = ((px.x % 4) + 4) % 4;
    let y = ((px.y % 4) + 4) % 4;
    let idx = y * 4 + x;
    if (idx == 0) { return 0.0 / 16.0; }
    if (idx == 1) { return 8.0 / 16.0; }
    if (idx == 2) { return 2.0 / 16.0; }
    if (idx == 3) { return 10.0 / 16.0; }
    if (idx == 4) { return 12.0 / 16.0; }
    if (idx == 5) { return 4.0 / 16.0; }
    if (idx == 6) { return 14.0 / 16.0; }
    if (idx == 7) { return 6.0 / 16.0; }
    if (idx == 8) { return 3.0 / 16.0; }
    if (idx == 9) { return 11.0 / 16.0; }
    if (idx == 10) { return 1.0 / 16.0; }
    if (idx == 11) { return 9.0 / 16.0; }
    if (idx == 12) { return 15.0 / 16.0; }
    if (idx == 13) { return 7.0 / 16.0; }
    if (idx == 14) { return 13.0 / 16.0; }
    return 5.0 / 16.0;
}

fn sample_palette_lut(ramp_id: u32, shade_01: f32) -> vec3<f32> {
    let u = clamp(shade_01, 0.0, 1.0);
    let v = (f32(min(ramp_id, 255u)) + 0.5) / 256.0;
    let tod = clamp(res.atmosphere_params.x, 0.0, 1.0);
    if (tod <= 0.5) {
        let c0 = textureSampleLevel(palette_lut, nearest_sampler, vec2<f32>(u, v), 0, 0.0).rgb;
        let c1 = textureSampleLevel(palette_lut, nearest_sampler, vec2<f32>(u, v), 1, 0.0).rgb;
        return mix(c0, c1, tod * 2.0);
    }
    let c1 = textureSampleLevel(palette_lut, nearest_sampler, vec2<f32>(u, v), 1, 0.0).rgb;
    let c2 = textureSampleLevel(palette_lut, nearest_sampler, vec2<f32>(u, v), 2, 0.0).rgb;
    return mix(c1, c2, (tod - 0.5) * 2.0);
}

fn hash21(p: vec2<f32>) -> f32 {
    return fract(sin(dot(p, vec2<f32>(127.1, 311.7))) * 43758.5453);
}

fn hash22(p: vec2<f32>) -> vec2<f32> {
    let a = fract(sin(dot(p, vec2<f32>(127.1, 311.7))) * 43758.5453);
    let b = fract(sin(dot(p, vec2<f32>(269.5, 183.3))) * 43758.5453);
    return vec2<f32>(a, b);
}

fn eval_water_height_wgsl(x: f32, z: f32, t: f32) -> f32 {
    let tau = 6.28318530718;
    var h = res.fog_color_pad.w;
    let wave_count = min(i32(res.water_params.x + 0.5), 4);
    for (var wi: i32 = 0; wi < 4; wi = wi + 1) {
        if (wi >= wave_count) {
            break;
        }
        let w = res.gerstner_waves[wi];
        let ex = res.gerstner_extra[wi];
        let raw_dir = vec2<f32>(w.x, w.y);
        let dlen = length(raw_dir);
        let dir = select(vec2<f32>(1.0, 0.0), raw_dir / max(dlen, 1e-4), dlen > 1e-4);
        let k = tau / max(w.w, 0.25);
        let theta = k * (dir.x * x + dir.y * z) - ex.x * k * t;
        h = h + w.z * sin(theta);
    }
    for (var ri: i32 = 0; ri < 16; ri = ri + 1) {
        let rp = res.ripples_pos_age[ri];
        if (rp.w < 0.5) {
            continue;
        }
        let rm = res.ripples_meta[ri];
        let dist = length(vec2<f32>(x - rp.x, z - rp.y));
        let front = rp.z * rm.z;
        let rad = max(rm.y, 0.15);
        let delta = dist - front;
        let d_norm = delta / rad;
        let env = exp(-rp.z * max(rm.w, 0.25)) * exp(-(d_norm * d_norm));
        h = h + rm.x * env * cos(delta * tau / rad);
    }
    return h;
}

fn voronoi_caustics(p: vec2<f32>, t: f32) -> f32 {
    let g = floor(p);
    let f = fract(p);
    var min_d = 2.0;
    for (var oy: i32 = -1; oy <= 1; oy = oy + 1) {
        for (var ox: i32 = -1; ox <= 1; ox = ox + 1) {
            let cell = g + vec2<f32>(f32(ox), f32(oy));
            let rnd = hash22(cell);
            let pt = vec2<f32>(f32(ox), f32(oy)) + 0.5 + 0.35 * sin(t * 1.4 + rnd * 6.2831853);
            min_d = min(min_d, length(pt - f));
        }
    }
    return smoothstep(0.32, 0.78, min_d);
}

fn resolve_2x2_block(px: vec2<i32>, max_sub: vec2<i32>, preserve_emissive: bool) -> UnpackedGbuf {
    let base = px * 2;
    let s0 = load_subpixel(base + vec2<i32>(0, 0), max_sub);
    let s1 = load_subpixel(base + vec2<i32>(1, 0), max_sub);
    let s2 = load_subpixel(base + vec2<i32>(0, 1), max_sub);
    let s3 = load_subpixel(base + vec2<i32>(1, 1), max_sub);

    // Primary surface arbitration by minimum depth
    var primary = s0;
    if (s1.depth < primary.depth) { primary = s1; }
    if (s2.depth < primary.depth) { primary = s2; }
    if (s3.depth < primary.depth) { primary = s3; }

    // Nonlinear 2x2 emissive peak preservation via max()
    if (preserve_emissive) {
        var peak_em = primary.emissive_5b;
        var peak_ramp = primary.ramp_id;
        var peak_mat = primary.mat_type;
        if (s0.emissive_5b > peak_em) { peak_em = s0.emissive_5b; peak_ramp = s0.ramp_id; peak_mat = s0.mat_type; }
        if (s1.emissive_5b > peak_em) { peak_em = s1.emissive_5b; peak_ramp = s1.ramp_id; peak_mat = s1.mat_type; }
        if (s2.emissive_5b > peak_em) { peak_em = s2.emissive_5b; peak_ramp = s2.ramp_id; peak_mat = s2.mat_type; }
        if (s3.emissive_5b > peak_em) { peak_em = s3.emissive_5b; peak_ramp = s3.ramp_id; peak_mat = s3.mat_type; }
        if (peak_em > primary.emissive_5b) {
            primary.emissive_5b = peak_em;
            primary.ramp_id = peak_ramp;
            primary.mat_type = peak_mat;
        }
    }
    return primary;
}

@fragment
fn fs_resolve(input: FullscreenOut) -> ResolveFragOut {
    var out: ResolveFragOut;
    let vw = i32(max(res.screen_params.x, 1.0));
    let vh = i32(max(res.screen_params.y, 1.0));
    let max_sub = vec2<i32>(vw * 2 - 1, vh * 2 - 1);
    let px = clamp(vec2<i32>(input.clip_pos.xy), vec2<i32>(0), vec2<i32>(vw - 1, vh - 1));
    let preserve_em = res.compression1.x > 0.5;

    let primary = resolve_2x2_block(px, max_sub, preserve_em);
    if (primary.depth >= 0.9999 || primary.ramp_id == 0u) {
        out.color = vec4<f32>(res.bg_color_grid.rgb, 1.0);
        out.depth = 1.0;
        return out;
    }

    out.depth = primary.depth;
    let nrm = decode_normal(primary.normal_idx);
    let debug_view = i32(res.compression1.w + 0.5);

    // Reconstruct world position from depth
    let uv_center = (vec2<f32>(px) + vec2<f32>(0.5)) / vec2<f32>(f32(vw), f32(vh));
    let ndc = vec4<f32>(uv_center.x * 2.0 - 1.0, 1.0 - uv_center.y * 2.0, primary.depth, 1.0);
    let world_h = res.inv_view_proj * ndc;
    let world_pos = world_h.xyz / max(abs(world_h.w), 1e-5);
    let near_h = res.inv_view_proj * vec4<f32>(ndc.x, ndc.y, 0.0, 1.0);
    let near_pos = near_h.xyz / max(abs(near_h.w), 1e-5);
    let view_vec = near_pos - world_pos;
    let cam_dist = length(view_vec);
    let view_dir = view_vec / max(cam_dist, 1e-4);

    let tm_size = max(res.tilemap_bounds.zw, vec2<f32>(1.0));
    let tm_uv = (world_pos.xz - res.tilemap_bounds.xy) / tm_size;
    let in_tm = all(tm_uv >= vec2<f32>(0.0)) && all(tm_uv <= vec2<f32>(1.0));
    let surf_sample = textureSampleLevel(
        tile_surface_tex,
        nearest_sampler,
        clamp(tm_uv, vec2<f32>(0.0), vec2<f32>(1.0)),
        0.0
    );
    let tile_wetness = select(0.0, surf_sample.g, in_tm);
    let shore_dist = select(1.0, surf_sample.b, in_tm);
    let wetness = clamp(max(tile_wetness, res.atmosphere_params.z), 0.0, 1.0);

    if (debug_view == 1) {
        out.color = vec4<f32>(nrm * 0.5 + vec3<f32>(0.5), 1.0);
        return out;
    }
    if (debug_view == 2) {
        let h = clamp(world_pos.y / 4.2, 0.0, 1.0);
        out.color = vec4<f32>(mix(vec3<f32>(0.06, 0.12, 0.22), vec3<f32>(0.42, 0.95, 0.78), h), 1.0);
        return out;
    }
    if (debug_view == 3) {
        out.color = vec4<f32>(sample_palette_lut(primary.ramp_id, 0.62), 1.0);
        return out;
    }
    if (debug_view == 4) {
        out.color = vec4<f32>(vec3<f32>(wetness), 1.0);
        return out;
    }

    // Cardinal neighbors for silhouette outline & convex/concave feature detection
    let nb_l = resolve_2x2_block(px + vec2<i32>(-1, 0), max_sub, false);
    let nb_r = resolve_2x2_block(px + vec2<i32>( 1, 0), max_sub, false);
    let nb_u = resolve_2x2_block(px + vec2<i32>( 0,-1), max_sub, false);
    let nb_d = resolve_2x2_block(px + vec2<i32>( 0, 1), max_sub, false);

    let outline_px = res.compression0.x;
    let ground_outline = res.compression0.y > 0.5;
    let silhouette_mode = i32(res.silhouette_rgba.w + 0.5);
    var is_silhouette = false;
    if (outline_px > 0.5 && silhouette_mode != 2 && (ground_outline || !primary.layer_ground)) {
        let depth_eps = 0.0025;
        if ((nb_l.object_id != primary.object_id && nb_l.depth > primary.depth + depth_eps) ||
            (nb_r.object_id != primary.object_id && nb_r.depth > primary.depth + depth_eps) ||
            (nb_u.object_id != primary.object_id && nb_u.depth > primary.depth + depth_eps) ||
            (nb_d.object_id != primary.object_id && nb_d.depth > primary.depth + depth_eps)) {
            is_silhouette = true;
        }
    }

    var is_convex = false;
    var is_concave = primary.cavity_ao < 0.82;
    if (nb_l.object_id == primary.object_id && (nb_l.normal_idx != primary.normal_idx || nb_l.part_id != primary.part_id)) {
        if (primary.depth < nb_l.depth) { is_convex = true; } else { is_concave = true; }
    }
    if (nb_r.object_id == primary.object_id && (nb_r.normal_idx != primary.normal_idx || nb_r.part_id != primary.part_id)) {
        if (primary.depth < nb_r.depth) { is_convex = true; } else { is_concave = true; }
    }
    if (nb_u.object_id == primary.object_id && (nb_u.normal_idx != primary.normal_idx || nb_u.part_id != primary.part_id)) {
        if (primary.depth < nb_u.depth) { is_convex = true; } else { is_concave = true; }
    }
    if (nb_d.object_id == primary.object_id && (nb_d.normal_idx != primary.normal_idx || nb_d.part_id != primary.part_id)) {
        if (primary.depth < nb_d.depth) { is_convex = true; } else { is_concave = true; }
    }

    // Pass 0 Voxel GI sampling (3D trilinear radiance + DDA soft shadow in .a)
    var gi_radiance = vec3<f32>(0.0);
    var dda_sun_vis = 1.0;
    if (res.gi_dims_enabled.w > 0.5) {
        let gi_origin = res.gi_origin_voxel.xyz;
        let gi_vox = max(res.gi_origin_voxel.w, 0.05);
        let gi_extent = max(res.gi_dims_enabled.xyz * gi_vox, vec3<f32>(1.0));
        let sample_wp = world_pos + nrm * (gi_vox * 0.65);
        let gi_uvw = (sample_wp - gi_origin) / gi_extent;
        if (all(gi_uvw >= vec3<f32>(0.01)) && all(gi_uvw <= vec3<f32>(0.99))) {
            let gi_val = textureSampleLevel(voxel_gi_tex, linear_sampler, gi_uvw, 0.0);
            gi_radiance = max(gi_val.rgb, vec3<f32>(0.0));
            dda_sun_vis = clamp(gi_val.a, 0.15, 1.0);
        }
    }

    // Direct directional lighting + dynamic point lights
    let night = res.sun_dir_night.w;
    let sun_dir = normalize(res.sun_dir_night.xyz);
    let ndl = max(dot(nrm, sun_dir), 0.0) * dda_sun_vis;
    let hemi = mix(0.28, 0.48, nrm.y * 0.5 + 0.5) * mix(1.0, 0.34, night);
    let sun_weight = mix(0.62, 0.22, night);

    var point_luma = 0.0;
    var point_tint = vec3<f32>(0.0);
    var wet_spec_luma = 0.0;
    var wet_spec_color = vec3<f32>(0.0);
    let is_liquid = ((primary.flags & 0x06u) != 0u);
    let micro_cell = floor(world_pos.xz * 16.0);
    let micro_rnd = hash22(micro_cell);
    let micro_n = normalize(nrm + vec3<f32>((micro_rnd.x - 0.5) * 0.32, 0.0, (micro_rnd.y - 0.5) * 0.32));
    let light_count = min(i32(res.screen_params.z + 0.5), 16);
    for (var i: i32 = 0; i < 16; i = i + 1) {
        if (i >= light_count) {
            break;
        }
        let lp = res.light_pos_rad[i];
        let lc = res.light_col_int[i];
        let ldir_in = res.light_dir_inner[i];
        let lout_wet = res.light_outer_wet[i];
        let to_l = lp.xyz - world_pos;
        let dist = length(to_l);
        if (dist < lp.w) {
            let ldir = to_l / max(dist, 0.001);
            var cone = 1.0;
            if (ldir_in.w > -1.5) {
                let cos_ang = dot(-ldir, normalize(ldir_in.xyz));
                cone = smoothstep(lout_wet.x, ldir_in.w, cos_ang);
            }
            let atten = 1.0 - dist / lp.w;
            let contrib = atten * atten * cone * lc.w * max(dot(nrm, ldir), 0.18) * (0.55 + night * 0.75);
            point_luma = point_luma + contrib * 0.42;
            point_tint = point_tint + lc.rgb * contrib;
            if (!is_liquid && wetness > 0.05 && cone > 0.001) {
                let half_v = normalize(ldir + view_dir);
                let ndh = max(dot(micro_n, half_v), 0.0);
                let spec_raw = pow(ndh, 16.0);
                let broken = step(0.28, spec_raw) * 0.6 + spec_raw * 0.4 + 0.18 * wetness * max(dot(nrm, ldir), 0.0);
                let wspec = broken * wetness * atten * cone * lc.w * max(lout_wet.y, 0.0);
                wet_spec_luma = wet_spec_luma + wspec * 0.45;
                wet_spec_color = wet_spec_color + lc.rgb * wspec * 0.72;
            }
        }
    }

    let gi_luma = dot(gi_radiance, vec3<f32>(0.299, 0.587, 0.114));
    let ao_factor = mix(0.55, 1.0, primary.cavity_ao);
    var shade = (hemi * ao_factor + ndl * sun_weight + gi_luma * 0.45 * ao_factor + point_luma + wet_spec_luma);

    // Feature emphasis (convex edge highlight / concave crease darken)
    let ramp_steps = max(res.compression1.z, 2.0);
    let step_delta = 1.0 / ramp_steps;
    if (is_convex && !is_concave) {
        shade = shade + res.compression0.z * step_delta * 0.65;
    }
    if (is_concave) {
        shade = shade - res.compression0.w * step_delta * 0.75;
    }

    // Metal specular accent
    if (primary.mat_type == 1u) {
        shade = shade + pow(max(ndl, 0.0), 3.0) * 0.25;
    }

    // Emissive shadow exemption
    let emissive_f = f32(primary.emissive_5b) / 31.0;
    if (emissive_f > 0.01 || primary.mat_type == 3u) {
        shade = max(shade, 0.78 + emissive_f * 0.22);
    }

    // Bayer 4x4 ordered dithering before LUT lookup
    let dither_strength = res.compression1.y;
    let d = (bayer4(px) - 0.5) * (dither_strength / ramp_steps);
    let final_shade = clamp(shade + d, 0.0, 1.0);

    var color = sample_palette_lut(primary.ramp_id, final_shade);

    // Apply subtle Voxel GI + point-light chromatic bleed on non-emissive surfaces
    if (emissive_f < 0.05 && primary.mat_type != 3u) {
        let bleed = gi_radiance * 0.28 + point_tint * 0.14;
        color = clamp(color + color * bleed, vec3<f32>(0.0), vec3<f32>(1.0));
        if (!is_liquid && wetness > 0.05) {
            color = clamp(color * mix(1.0, 0.88, wetness * 0.4) + wet_spec_color, vec3<f32>(0.0), vec3<f32>(1.0));
        }
    } else {
        color = clamp(color * (1.0 + emissive_f * 0.22), vec3<f32>(0.0), vec3<f32>(1.0));
    }

    // Water / lava shading: V4 analytic reactive surface when water_enabled > 0.5, else V3 legacy
    let t = res.screen_params.w;
    let water_enabled = res.atmosphere_params.w > 0.5;
    if ((primary.flags & 0x02u) != 0u) {
        if (water_enabled) {
            let eps = 0.08;
            let h_c = eval_water_height_wgsl(world_pos.x, world_pos.z, t);
            let h_xm = eval_water_height_wgsl(world_pos.x - eps, world_pos.z, t);
            let h_xp = eval_water_height_wgsl(world_pos.x + eps, world_pos.z, t);
            let h_zm = eval_water_height_wgsl(world_pos.x, world_pos.z - eps, t);
            let h_zp = eval_water_height_wgsl(world_pos.x, world_pos.z + eps, t);
            let n_water = normalize(vec3<f32>(h_xm - h_xp, 2.0 * eps, h_zm - h_zp));
            let wave_h = h_c - res.fog_color_pad.w;

            let shallow = clamp(1.0 - shore_dist * 1.4, 0.0, 1.0);
            let caust_p = floor(world_pos.xz * 6.0) / 6.0 + n_water.xz * 0.35;
            let caust = voronoi_caustics(caust_p * 2.4, t) * shallow * res.water_params.y;

            let foam_w = max(res.gerstner_extra[0].z, 0.08);
            let foam_mask = step(shore_dist, foam_w + wave_h * 0.45);
            let crest = smoothstep(0.02, 0.08, wave_h + max(dot(n_water, sun_dir) - 0.72, 0.0) * 0.15);

            var refl_col = vec3<f32>(0.0);
            let v_scale = max(res.water_params.z, 0.15);
            let refl_int = max(res.water_params.w, 0.0);
            for (var li: i32 = 0; li < 16; li = li + 1) {
                if (li >= light_count) {
                    break;
                }
                let lp = res.light_pos_rad[li];
                if (lp.y <= res.fog_color_pad.w) {
                    continue;
                }
                let lc = res.light_col_int[li];
                let rel_xz = world_pos.xz - lp.xz;
                let rx = rel_xz.x + n_water.x * 1.6;
                let rz = rel_xz.y * v_scale + n_water.z * 1.6;
                let r_dist = length(vec2<f32>(rx, rz));
                let col_w = max(lp.w * 0.22, 0.35);
                let beam = exp(-(rx * rx) / (col_w * col_w)) * max(1.0 - r_dist / max(lp.w * 1.5, 1.0), 0.0);
                let slice = step(0.25, hash21(vec2<f32>(floor(world_pos.z * 10.0), floor(n_water.x * 8.0 + t * 2.0)))) * 0.55 + 0.45;
                refl_col = refl_col + lc.rgb * lc.w * beam * slice * refl_int;
            }

            let w_shade = clamp(final_shade + wave_h * 3.5 + caust * 0.45 + crest * 0.18, 0.0, 1.0);
            let q_water = sample_palette_lut(primary.ramp_id, clamp(w_shade + (bayer4(px) - 0.5) / ramp_steps, 0.0, 1.0));
            color = mix(q_water, vec3<f32>(0.76, 0.96, 1.0), clamp(caust * 0.4 + crest * 0.25, 0.0, 0.65));
            color = mix(color, vec3<f32>(0.88, 0.96, 1.0), foam_mask * 0.55);
            color = clamp(color + refl_col, vec3<f32>(0.0), vec3<f32>(1.0));
        } else {
            let wp = floor(world_pos.xz * 8.0) / 8.0;
            let wave = 0.5 + 0.5 * sin(wp.x * 3.6 + t * 2.2 + cos(wp.y * 2.8 - t * 1.4));
            color = mix(color, vec3<f32>(0.72, 0.94, 1.0), smoothstep(0.75, 0.98, wave) * 0.35);
        }
    }
    if ((primary.flags & 0x04u) != 0u) {
        if (water_enabled) {
            let h_c = eval_water_height_wgsl(world_pos.x, world_pos.z, t * 0.55);
            let crust = smoothstep(-0.02, 0.05, h_c - res.fog_color_pad.w);
            let glow = mix(vec3<f32>(0.55, 0.12, 0.05), vec3<f32>(1.0, 0.78, 0.24), crust);
            color = mix(color, glow, 0.65);
        } else {
            let lp = floor(world_pos.xz * 8.0) / 8.0;
            let pulse = 0.5 + 0.5 * sin(lp.x * 4.0 + t * 2.4) * cos(lp.y * 4.0 - t * 1.7);
            color = mix(color, vec3<f32>(1.0, 0.72, 0.24), step(0.55, pulse) * 0.45);
        }
    }
    // Hit flash flag
    if ((primary.flags & 0x08u) != 0u) {
        color = mix(color, vec3<f32>(1.0, 0.96, 0.92), 0.75);
    }

    // Optional atmospheric distance fog
    if (res.atmosphere_params.y > 0.0001) {
        let fog_t = clamp(1.0 - exp(-cam_dist * res.atmosphere_params.y), 0.0, 0.85);
        color = mix(color, res.fog_color_pad.rgb, fog_t);
    }

    // Optional tile grid overlay on top ground faces
    if (res.bg_color_grid.w > 0.5 && primary.layer_ground && primary.normal_idx == 2u) {
        let fx = fract(world_pos.x);
        let fz = fract(world_pos.z);
        if (fx < 0.035 || fx > 0.965 || fz < 0.035 || fz > 0.965) {
            color = mix(color, vec3<f32>(0.92, 0.96, 1.0), 0.16);
        }
    }

    // Apply silhouette outline last so character/prop silhouettes stay crisp
    if (is_silhouette && emissive_f < 0.5) {
        if (silhouette_mode == 1) {
            color = res.silhouette_rgba.rgb;
        } else {
            let dark_sample = sample_palette_lut(primary.ramp_id, 0.0);
            color = mix(dark_sample * vec3<f32>(0.62, 0.66, 0.80), res.silhouette_rgba.rgb, 0.35);
        }
    }

    out.color = vec4<f32>(clamp(color, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
    return out;
}
