struct SceneUniforms {
    view_proj: mat4x4<f32>,
    sun_dir_night: vec4<f32>,
    params0: vec4<f32>, // time, dither_strength, palette_steps, debug_view
    params1: vec4<f32>, // show_grid, light_count, virtual_w, virtual_h
    light_pos_rad: array<vec4<f32>, 16>,
    light_col_int: array<vec4<f32>, 16>,
    wind_params0: vec4<f32>, // dir_x, dir_z, base_strength * scale, wave_speed
    wind_params1: vec4<f32>, // origin_x, origin_z, gust_amp * scale, gust_freq
};

@group(0) @binding(0)
var<uniform> scene: SceneUniforms;

// ---------------- PASS 1: 2x SUPERSAMPLED COMPACT VOXEL G-BUFFER ----------------

struct GbufOut {
    @location(0) rt0: vec4<f32>, // ramp_id | (mat:2 | ground:1 | emissive:5) | cavity_ao | (normal_idx:3 | flags:5)
    @location(1) rt1: vec4<f32>, // object_id_lo, object_id_hi, part_id_lo, part_id_hi
};

fn unpack_u32_to_rgba8(bits: u32) -> vec4<f32> {
    let r = f32(bits & 0xFFu) / 255.0;
    let g = f32((bits >> 8u) & 0xFFu) / 255.0;
    let b = f32((bits >> 16u) & 0xFFu) / 255.0;
    let a = f32((bits >> 24u) & 0xFFu) / 255.0;
    return vec4<f32>(r, g, b, a);
}

fn decode_canonical_normal(idx: u32) -> vec3<f32> {
    switch (idx) {
        case 0u: { return vec3<f32>( 1.0,  0.0,  0.0); }
        case 1u: { return vec3<f32>(-1.0,  0.0,  0.0); }
        case 2u: { return vec3<f32>( 0.0,  1.0,  0.0); }
        case 3u: { return vec3<f32>( 0.0, -1.0,  0.0); }
        case 4u: { return vec3<f32>( 0.0,  0.0,  1.0); }
        default: { return vec3<f32>( 0.0,  0.0, -1.0); }
    }
}

fn encode_canonical_normal(n: vec3<f32>) -> u32 {
    let ax = abs(n.x);
    let ay = abs(n.y);
    let az = abs(n.z);
    if (ax >= ay && ax >= az) {
        return select(1u, 0u, n.x >= 0.0);
    }
    if (ay >= ax && ay >= az) {
        return select(3u, 2u, n.y >= 0.0);
    }
    return select(5u, 4u, n.z >= 0.0);
}

struct GbufSceneVsIn {
    @location(0) pos: vec3<f32>,
    @location(1) packed_rt0: u32,
    @location(2) packed_rt1: u32,
};

struct GbufSceneVsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) @interpolate(flat) packed_rt0: u32,
    @location(1) @interpolate(flat) packed_rt1: u32,
};

@vertex
fn vs_gbuffer_scene(input: GbufSceneVsIn) -> GbufSceneVsOut {
    var out: GbufSceneVsOut;
    out.clip_pos = scene.view_proj * vec4<f32>(input.pos, 1.0);
    out.packed_rt0 = input.packed_rt0;
    out.packed_rt1 = input.packed_rt1;
    return out;
}

@fragment
fn fs_gbuffer_scene(input: GbufSceneVsOut) -> GbufOut {
    var out: GbufOut;
    out.rt0 = unpack_u32_to_rgba8(input.packed_rt0);
    out.rt1 = unpack_u32_to_rgba8(input.packed_rt1);
    return out;
}

// Greedy + Face-Atlas Instanced Voxel G-Buffer Pass
@group(1) @binding(0)
var vox_face_atlas: texture_2d<f32>;
@group(1) @binding(1)
var vox_face_sampler: sampler;

struct VoxGreedyVsIn {
    @location(0) pos: vec3<f32>,
    @location(1) atlas_uv: vec2<f32>,
    @location(2) packed_meta: u32, // normal:3 | mat:2 | emissive:5 | part_id:16 | flags:6
};

struct VoxInstanceIn {
    @location(3) pos_scale: vec4<f32>, // xyz = world pos, w = uniform scale
    @location(4) rot_quat: vec4<f32>,  // xyzw = normalized Quat(YXZ)
    @location(5) meta_sway: vec4<f32>, // x = hit_flash, y = object_id, z = emissive_override, w = sway_strength
    @location(6) bounds_y: vec4<f32>,  // x = model_min_y, y = model_height, z = 0, w = 0
};

fn quat_rotate(q: vec4<f32>, v: vec3<f32>) -> vec3<f32> {
    let t = 2.0 * cross(q.xyz, v);
    return v + q.w * t + cross(q.xyz, t);
}

struct VoxGreedyVsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) atlas_uv: vec2<f32>,
    @location(1) @interpolate(flat) packed_g_a: u32, // lo8 = rt0.g, hi8 = rt0.a
    @location(2) @interpolate(flat) packed_rt1: u32, // object_id_16b | (part_id_16b << 16)
};

@vertex
fn vs_gbuffer_vox(input: VoxGreedyVsIn, inst: VoxInstanceIn) -> VoxGreedyVsOut {
    let q = inst.rot_quat;
    let lp = input.pos * inst.pos_scale.w;
    var world_p = quat_rotate(q, lp) + inst.pos_scale.xyz;

    if (inst.meta_sway.w > 0.001) {
        let h_ratio = clamp((input.pos.y - inst.bounds_y.x) / max(inst.bounds_y.y, 0.01), 0.0, 1.0);
        let bend = h_ratio * h_ratio * inst.meta_sway.w;
        let wdir = scene.wind_params0.xy;
        let ws = max(scene.wind_params0.w, 0.25);
        let phase = scene.params0.x - dot(inst.pos_scale.xz - scene.wind_params1.xy, wdir) / ws;
        let gust = scene.wind_params1.z * (
            0.65 * sin(phase * scene.wind_params1.w)
            + 0.35 * sin(phase * scene.wind_params1.w * 1.73 + 1.7)
        );
        let mag = scene.wind_params0.z + gust;
        world_p.x = world_p.x + wdir.x * mag * bend * 0.14;
        world_p.z = world_p.z + wdir.y * mag * bend * 0.14;
    }

    let local_n_idx = input.packed_meta & 0x07u;
    let ln = decode_canonical_normal(local_n_idx);
    let wn = quat_rotate(q, ln);
    let world_n_idx = encode_canonical_normal(wn);

    let mat_type = (input.packed_meta >> 3u) & 0x03u;
    var em_5b = (input.packed_meta >> 5u) & 0x1Fu;
    if (inst.meta_sway.z > 0.5) {
        em_5b = max(em_5b, 28u);
    }
    let part_id = (input.packed_meta >> 10u) & 0xFFFFu;
    let layer_ground = (input.packed_meta >> 26u) & 0x01u;

    var flags = 0u;
    if (inst.meta_sway.x > 0.35) {
        flags = flags | 0x08u;
    }
    let g_byte = (mat_type & 0x03u) | ((layer_ground & 0x01u) << 2u) | ((em_5b & 0x1Fu) << 3u);
    let a_byte = (world_n_idx & 0x07u) | ((flags & 0x1Fu) << 3u);
    let obj_id = u32(max(inst.meta_sway.y, 0.0)) & 0xFFFFu;

    var out: VoxGreedyVsOut;
    out.clip_pos = scene.view_proj * vec4<f32>(world_p, 1.0);
    out.atlas_uv = input.atlas_uv;
    out.packed_g_a = (g_byte & 0xFFu) | ((a_byte & 0xFFu) << 8u);
    out.packed_rt1 = obj_id | (part_id << 16u);
    return out;
}

@fragment
fn fs_gbuffer_vox(input: VoxGreedyVsOut) -> GbufOut {
    let rg = textureSampleLevel(vox_face_atlas, vox_face_sampler, input.atlas_uv, 0.0).rg;
    let g_byte = f32(input.packed_g_a & 0xFFu) / 255.0;
    let a_byte = f32((input.packed_g_a >> 8u) & 0xFFu) / 255.0;
    var out: GbufOut;
    out.rt0 = vec4<f32>(rg.r, g_byte, rg.g, a_byte);
    out.rt1 = unpack_u32_to_rgba8(input.packed_rt1);
    return out;
}

// ---------------- PASS 3: FORWARD TRANSLUCENT, 2D SPRITES & 3D GIZMOS ----------------

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color_mat: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color_mat: vec4<f32>,
};

@vertex
fn vs_scene(input: VsIn) -> VsOut {
    var out: VsOut;
    out.clip_pos = scene.view_proj * vec4<f32>(input.pos, 1.0);
    out.world_pos = input.pos;
    out.normal = input.normal;
    out.color_mat = input.color_mat;
    return out;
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

fn shade_pixel_lit(
    world_pos: vec3<f32>,
    nrm_in: vec3<f32>,
    base_rgb: vec3<f32>,
    mat_id: f32,
    clip_xy: vec2<f32>,
) -> vec4<f32> {
    let nrm = normalize(nrm_in);
    let debug_view = i32(scene.params0.w + 0.5);

    if (mat_id > 3.5) {
        return vec4<f32>(base_rgb, 1.0);
    }
    var extra_emissive = 0.0;
    if (mat_id > 2.5 && mat_id < 3.5) {
        extra_emissive = 0.92;
    }

    if (debug_view == 1) {
        return vec4<f32>(nrm * 0.5 + 0.5, 1.0);
    }
    if (debug_view == 2) {
        let h = clamp(world_pos.y / 4.2, 0.0, 1.0);
        let d = mix(vec3<f32>(0.06, 0.12, 0.22), vec3<f32>(0.42, 0.95, 0.78), h);
        return vec4<f32>(d, 1.0);
    }
    if (debug_view == 3) {
        return vec4<f32>(base_rgb, 1.0);
    }

    let night = scene.sun_dir_night.w;
    let sun_dir = normalize(scene.sun_dir_night.xyz);
    let day_amb = vec3<f32>(0.34, 0.40, 0.50);
    let night_amb = vec3<f32>(0.08, 0.12, 0.24);
    let ambient = mix(day_amb, night_amb, night);
    let day_key = vec3<f32>(1.05, 0.96, 0.84);
    let night_key = vec3<f32>(0.24, 0.36, 0.62);
    let key_col = mix(day_key, night_key, night);

    let ndl = max(dot(nrm, sun_dir), 0.0);
    let stepped_ndl = floor(ndl * 4.5 + 0.2) / 4.5;
    let hemi = mix(0.84, 1.08, clamp(nrm.y * 0.5 + 0.5, 0.0, 1.0));
    var lit = base_rgb * (ambient * hemi + key_col * stepped_ndl * 0.92);

    let light_count = min(i32(scene.params1.y + 0.5), 16);
    for (var i: i32 = 0; i < 16; i = i + 1) {
        if (i >= light_count) {
            break;
        }
        let lp = scene.light_pos_rad[i];
        let lc = scene.light_col_int[i];
        let to_light = lp.xyz - world_pos;
        let dist = length(to_light);
        if (dist < lp.w) {
            let ldir = to_light / max(dist, 0.001);
            let atten = 1.0 - (dist / lp.w);
            let smooth_atten = atten * atten;
            let p_ndl = max(dot(nrm, ldir), 0.15);
            lit = lit + base_rgb * lc.rgb * lc.w * smooth_atten * p_ndl * (0.65 + night * 0.75);
        }
    }

    lit = lit + base_rgb * extra_emissive * 1.15;
    let steps = scene.params0.z;
    if (steps >= 4.0) {
        let d = (bayer4(vec2<i32>(clip_xy)) - 0.5) * (scene.params0.y / steps);
        lit = floor(clamp(lit + vec3<f32>(d), vec3<f32>(0.0), vec3<f32>(1.0)) * steps + 0.5) / steps;
    }

    return vec4<f32>(clamp(lit, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}

@fragment
fn fs_scene(input: VsOut) -> @location(0) vec4<f32> {
    return shade_pixel_lit(
        input.world_pos,
        input.normal,
        input.color_mat.rgb,
        input.color_mat.a,
        input.clip_pos.xy,
    );
}

@fragment
fn fs_alpha(input: VsOut) -> @location(0) vec4<f32> {
    let alpha = clamp(input.color_mat.w, 0.08, 0.95);
    let col = clamp(input.color_mat.xyz, vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(col, alpha);
}

// ---------------- 2D SPRITE TEXTURE ATLAS + AUTO-BEVEL NORMAL PASS ----------------

@group(1) @binding(0)
var sprite_atlas_tex: texture_2d<f32>;
@group(1) @binding(1)
var sprite_normal_tex: texture_2d<f32>;
@group(1) @binding(2)
var sprite_sampler: sampler;

struct SpriteVsIn {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) right_vec: vec3<f32>,
    @location(3) fwd_vec: vec3<f32>,
    @location(4) tint_flash: vec4<f32>, // rgb = tint, w = hit_flash
};

struct SpriteVsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) right_vec: vec3<f32>,
    @location(3) fwd_vec: vec3<f32>,
    @location(4) tint_flash: vec4<f32>,
};

@vertex
fn vs_sprite(input: SpriteVsIn) -> SpriteVsOut {
    var out: SpriteVsOut;
    out.clip_pos = scene.view_proj * vec4<f32>(input.pos, 1.0);
    out.world_pos = input.pos;
    out.uv = input.uv;
    out.right_vec = input.right_vec;
    out.fwd_vec = input.fwd_vec;
    out.tint_flash = input.tint_flash;
    return out;
}

@fragment
fn fs_sprite(input: SpriteVsOut) -> @location(0) vec4<f32> {
    let texel = textureSampleLevel(sprite_atlas_tex, sprite_sampler, input.uv, 0.0);
    let n_sample = textureSampleLevel(sprite_normal_tex, sprite_sampler, input.uv, 0.0).xyz * 2.0 - vec3<f32>(1.0);
    if (texel.a < 0.5) {
        discard;
    }
    let world_nrm = normalize(
        input.right_vec * n_sample.x +
        vec3<f32>(0.0, 1.0, 0.0) * n_sample.y +
        input.fwd_vec * n_sample.z
    );
    let flash = clamp(input.tint_flash.w, 0.0, 1.0);
    let rgb = mix(texel.rgb * input.tint_flash.rgb, vec3<f32>(1.0, 0.96, 0.92), flash * 0.78);
    let bright = (rgb.r + rgb.g + rgb.b) / 3.0;
    let mat_id = select(0.0, 3.0, bright > 0.86);
    return shade_pixel_lit(input.world_pos, world_nrm, rgb, mat_id, input.clip_pos.xy);
}

// ---------------- PASS 5: INTEGER NEAREST-NEIGHBOR PIXEL PRESENT ----------------

struct PresentUniforms {
    // xy = scale factor, zw = center offset
    fit: vec4<f32>,
};

@group(0) @binding(0)
var pixel_tex: texture_2d<f32>;
@group(0) @binding(1)
var pixel_sampler: sampler;
@group(0) @binding(2)
var<uniform> present: PresentUniforms;

struct PresentOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_present(@builtin(vertex_index) vid: u32) -> PresentOut {
    var pos = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 3.0, -1.0),
        vec2<f32>(-1.0,  3.0),
    );
    var out: PresentOut;
    let p = pos[vid];
    out.clip_pos = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return out;
}

@fragment
fn fs_present(input: PresentOut) -> @location(0) vec4<f32> {
    // Integer-scaled nearest-neighbor presentation (integer_letterbox / integer_crop)
    let centered = (input.uv - vec2<f32>(0.5, 0.5)) * present.fit.xy + vec2<f32>(0.5, 0.5) + present.fit.zw;
    if (centered.x < 0.0 || centered.x > 1.0 || centered.y < 0.0 || centered.y > 1.0) {
        return vec4<f32>(0.03, 0.05, 0.09, 1.0);
    }
    return textureSample(pixel_tex, pixel_sampler, centered);
}
