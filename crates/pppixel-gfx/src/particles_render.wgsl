struct GpuParticle {
    pos_age: vec4<f32>,
    vel_life: vec4<f32>,
    euler_state: vec4<f32>,
    size_drag: vec4<f32>,
};

struct ParticleRenderUniforms {
    view_proj: mat4x4<f32>,
    screen_tod: vec4<f32>, // x = virtual_w, y = virtual_h, z = effective_time_of_day, w = sun_weight
    sun_dir_pad: vec4<f32>,// xyz = sun_dir, w = night
};

@group(0) @binding(0)
var<uniform> pr: ParticleRenderUniforms;
@group(0) @binding(1)
var<storage, read> particles: array<GpuParticle>;
@group(0) @binding(2)
var palette_lut: texture_2d_array<f32>;
@group(0) @binding(3)
var nearest_sampler: sampler;

struct ParticleVsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) @interpolate(flat) ramp_id: u32,
    @location(1) @interpolate(flat) base_shade: f32,
    @location(2) @interpolate(flat) backface_delta: f32,
};

fn euler_yxz_basis(e: vec3<f32>) -> mat3x3<f32> {
    let cy = cos(e.x);
    let sy = sin(e.x);
    let cx = cos(e.y);
    let sx = sin(e.y);
    let cz = cos(e.z);
    let sz = sin(e.z);
    let col0 = vec3<f32>(cy * cz + sy * sx * sz, cx * sz, -sy * cz + cy * sx * sz);
    let col1 = vec3<f32>(-cy * sz + sy * sx * cz, cx * cz, sy * sz + cy * sx * cz);
    let col2 = vec3<f32>(sy * cx, -sx, cy * cx);
    return mat3x3<f32>(col0, col1, col2);
}

fn sample_particle_lut(ramp_id: u32, shade_01: f32) -> vec3<f32> {
    let u = clamp(shade_01, 0.0, 1.0);
    let v = (f32(min(ramp_id, 255u)) + 0.5) / 256.0;
    let tod = clamp(pr.screen_tod.z, 0.0, 1.0);
    if (tod <= 0.5) {
        let c0 = textureSampleLevel(palette_lut, nearest_sampler, vec2<f32>(u, v), 0, 0.0).rgb;
        let c1 = textureSampleLevel(palette_lut, nearest_sampler, vec2<f32>(u, v), 1, 0.0).rgb;
        return mix(c0, c1, tod * 2.0);
    }
    let c1 = textureSampleLevel(palette_lut, nearest_sampler, vec2<f32>(u, v), 1, 0.0).rgb;
    let c2 = textureSampleLevel(palette_lut, nearest_sampler, vec2<f32>(u, v), 2, 0.0).rgb;
    return mix(c1, c2, (tod - 0.5) * 2.0);
}

@vertex
fn vs_particle(
    @builtin(vertex_index) vid: u32,
    @builtin(instance_index) iid: u32,
) -> ParticleVsOut {
    var out: ParticleVsOut;
    out.ramp_id = 1u;
    out.base_shade = 0.5;
    out.backface_delta = 0.0;

    if (iid >= arrayLength(&particles)) {
        out.clip_pos = vec4<f32>(2.0, 2.0, 2.0, 1.0);
        return out;
    }
    let p = particles[iid];
    if (p.pos_age.w < 0.0 || p.pos_age.w >= p.vel_life.w || p.size_drag.x <= 0.001) {
        out.clip_pos = vec4<f32>(2.0, 2.0, 2.0, 1.0);
        return out;
    }

    let basis = euler_yxz_basis(p.euler_state.xyz);
    let right_v = basis[0] * p.size_drag.x;
    let up_v = basis[1] * (p.size_drag.x * 0.72);
    let nrm = normalize(basis[2]);

    // Sub-pixel grazing-angle cull (< 0.35 px short axis)
    let c_clip = pr.view_proj * vec4<f32>(p.pos_age.xyz, 1.0);
    let rx_clip = pr.view_proj * vec4<f32>(p.pos_age.xyz + right_v, 1.0);
    let uy_clip = pr.view_proj * vec4<f32>(p.pos_age.xyz + up_v, 1.0);
    let inv_w0 = 1.0 / max(abs(c_clip.w), 1e-4);
    let inv_wx = 1.0 / max(abs(rx_clip.w), 1e-4);
    let inv_wy = 1.0 / max(abs(uy_clip.w), 1e-4);
    let scr = pr.screen_tod.xy * 0.5;
    let px_r = length((rx_clip.xy * inv_wx - c_clip.xy * inv_w0) * scr) * 2.0;
    let px_u = length((uy_clip.xy * inv_wy - c_clip.xy * inv_w0) * scr) * 2.0;
    if (min(px_r, px_u) < 0.35) {
        out.clip_pos = vec4<f32>(2.0, 2.0, 2.0, 1.0);
        return out;
    }

    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 1.0, -1.0),
        vec2<f32>( 1.0,  1.0),
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 1.0,  1.0),
        vec2<f32>(-1.0,  1.0),
    );
    let corner = corners[vid % 6u];
    let world_p = p.pos_age.xyz + right_v * corner.x + up_v * corner.y;

    let state_u32 = bitcast<u32>(p.euler_state.w);
    let ramp_id = (state_u32 >> 16u) & 0xFFu;
    let sun_dir = normalize(pr.sun_dir_pad.xyz);
    let ndl = abs(dot(nrm, sun_dir));
    let night = pr.sun_dir_pad.w;
    let hemi = mix(0.32, 0.54, abs(nrm.y)) * mix(1.0, 0.42, night);

    out.clip_pos = pr.view_proj * vec4<f32>(world_p, 1.0);
    out.ramp_id = max(ramp_id, 1u);
    out.base_shade = clamp(hemi + ndl * pr.screen_tod.w, 0.08, 0.98);
    out.backface_delta = p.size_drag.w;
    return out;
}

@fragment
fn fs_particle(
    input: ParticleVsOut,
    @builtin(front_facing) is_front: bool,
) -> @location(0) vec4<f32> {
    let delta = select(input.backface_delta, 0.0, is_front);
    let shade = clamp(input.base_shade + delta, 0.0, 1.0);
    let rgb = sample_particle_lut(input.ramp_id, shade);
    return vec4<f32>(rgb, 1.0);
}
