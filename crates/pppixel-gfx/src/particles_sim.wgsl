struct GpuParticle {
    pos_age: vec4<f32>,     // xyz = world_pos, w = age (<0 means uninitialized)
    vel_life: vec4<f32>,    // xyz = vel, w = max_life
    euler_state: vec4<f32>, // xyz = yaw/pitch/roll rad, w = bitcast<f32>(state_u32)
    size_drag: vec4<f32>,   // x = size, y = drag, z = wind_sensitivity, w = backface_shade_delta
};

struct EmitterDescGpu {
    pos_life: vec4<f32>,       // xyz = pos, w = lifetime
    area_spread: vec4<f32>,    // xyz = area, w = spread
    vel_grav: vec4<f32>,       // xyz = velocity, w = gravity
    size_phys: vec4<f32>,      // x = size_start, y = size_end, z = drag, w = wind_sensitivity
    bounce_tumble: vec4<f32>,  // x = restitution, y = lift_threshold, z = tumble_speed, w = backface_shade_delta
    burst_pos_count: vec4<f32>,// xyz = burst_pos, w = burst_count (>0 triggers burst respawn)
    slice_meta: vec4<u32>,     // x = slot_start, y = slot_count, z = packed_ramps (4x8b), w = flags
};

struct FieldKernelGpu {
    pos_radius: vec4<f32>,              // xyz = pos, w = radius
    fwd_kind: vec4<f32>,                // xyz = fwd, w = kind (0..3)
    strength_lift_swirl_spd: vec4<f32>, // x = strength, y = lift, z = swirl, w = speed_factor
};

struct ParticleSimUniforms {
    dt_time_pad: vec4<f32>,    // x = dt, y = time, z = tilemap_w, w = tilemap_h
    seed_counts: vec4<u32>,    // x = sim_seed, y = step_index, z = emitter_count, w = kernel_count
    wind_params0: vec4<f32>,   // dir_x, dir_z, base_strength * scale, wave_speed
    wind_params1: vec4<f32>,   // origin_x, origin_z, gust_amp * scale, gust_freq
    tilemap_bounds: vec4<f32>, // origin_x, origin_z, width_f32, height_f32
    gi_origin_voxel: vec4<f32>,// origin_x, origin_y, origin_z, voxel_size
    gi_dims_enabled: vec4<f32>,// dim_x, dim_y, dim_z, gi_enabled (0/1)
};

@group(0) @binding(0)
var<uniform> sim: ParticleSimUniforms;
@group(0) @binding(1)
var<storage, read_write> particles: array<GpuParticle>;
@group(0) @binding(2)
var<storage, read> emitters: array<EmitterDescGpu>;
@group(0) @binding(3)
var<storage, read> kernels: array<FieldKernelGpu>;
@group(0) @binding(4)
var tile_surface_tex: texture_2d<f32>;
@group(0) @binding(5)
var voxel_gi_occ: texture_3d<u32>;

fn pcg_hash(input: u32) -> u32 {
    let state = input * 747796405u + 2891336453u;
    let word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return (word >> 22u) ^ word;
}

fn rand01(seed: ptr<function, u32>) -> f32 {
    let next = pcg_hash(*seed);
    *seed = next;
    return f32(next & 0x00FFFFFFu) / 16777215.0;
}

fn eval_wind_wgsl(pos_xz: vec2<f32>, t: f32) -> vec3<f32> {
    let wdir = sim.wind_params0.xy;
    if (length(wdir) < 0.001) {
        return vec3<f32>(0.0);
    }
    let ws = max(sim.wind_params0.w, 0.25);
    let phase = t - dot(pos_xz - sim.wind_params1.xy, wdir) / ws;
    let gust = sim.wind_params1.z * (
        0.65 * sin(phase * sim.wind_params1.w)
        + 0.35 * sin(phase * sim.wind_params1.w * 1.73 + 1.7)
    );
    let mag = sim.wind_params0.z + gust;
    return vec3<f32>(wdir.x * mag, 0.0, wdir.y * mag);
}

fn eval_kernels_wgsl(pos: vec3<f32>, t: f32) -> vec3<f32> {
    var total = vec3<f32>(0.0);
    let k_count = min(sim.seed_counts.w, 16u);
    for (var i: u32 = 0u; i < 16u; i = i + 1u) {
        if (i >= k_count) {
            break;
        }
        let k = kernels[i];
        let d = pos - k.pos_radius.xyz;
        let dist = length(d);
        if (dist >= k.pos_radius.w) {
            continue;
        }
        let u = 1.0 - dist / max(k.pos_radius.w, 0.1);
        let falloff = u * u;
        let kind = u32(k.fwd_kind.w + 0.5);
        let fwd = normalize(k.fwd_kind.xyz + vec3<f32>(0.0, 0.0, 1e-5));
        let strength = k.strength_lift_swirl_spd.x;
        let lift = k.strength_lift_swirl_spd.y;
        let swirl = k.strength_lift_swirl_spd.z;
        let spd = k.strength_lift_swirl_spd.w;

        if (kind == 0u) {
            let push = fwd * (strength * spd);
            total = total + vec3<f32>(push.x, lift * spd, push.z) * falloff;
        } else if (kind == 1u) {
            let flen = length(fwd.xz);
            let fwd_xz = select(vec2<f32>(0.0, 1.0), fwd.xz / max(flen, 1e-4), flen > 1e-4);
            let right_xz = vec2<f32>(-fwd_xz.y, fwd_xz.x);
            let d_xz = vec2<f32>(d.x, d.z);
            let side = select(1.0, -1.0, dot(d_xz, right_xz) < 0.0);
            let tang_raw = vec2<f32>(-d.z * side, d.x * side);
            let tlen = length(tang_raw);
            let tang = select(right_xz * side, tang_raw / max(tlen, 1e-4), tlen > 1e-4);
            let swirl_xz = tang * (swirl * spd);
            let dlen = length(d_xz);
            let suction_xz = select(vec2<f32>(0.0), -(d_xz / max(dlen, 1e-4)) * (strength * 0.35 * spd), dlen > 1e-4);
            total = total + vec3<f32>(swirl_xz.x + suction_xz.x, lift * spd, swirl_xz.y + suction_xz.y) * falloff;
        } else if (kind == 2u) {
            let out_dir = select(vec3<f32>(0.0, 1.0, 0.0), d / max(dist, 1e-4), dist > 1e-4);
            total = total + (out_dir * strength + vec3<f32>(0.0, lift, 0.0)) * falloff;
        } else {
            let sx = sin(pos.x * 1.9 + t * 3.1);
            let sy = cos(pos.y * 2.3 - t * 2.7);
            let sz = sin(pos.z * 1.7 + t * 2.9);
            total = total + vec3<f32>(sx * strength, sy * lift, sz * strength) * falloff;
        }
    }
    return total;
}

fn sample_ground_height(pos_xz: vec2<f32>) -> f32 {
    let dims = textureDimensions(tile_surface_tex, 0);
    let gx = i32(floor(pos_xz.x - sim.tilemap_bounds.x));
    let gy = i32(floor(pos_xz.y - sim.tilemap_bounds.y));
    if (gx < 0 || gy < 0 || gx >= i32(dims.x) || gy >= i32(dims.y)) {
        return 0.0;
    }
    let texel = textureLoad(tile_surface_tex, vec2<i32>(gx, gy), 0);
    return texel.r * 8.0;
}

fn sample_voxel_solid(pos: vec3<f32>) -> bool {
    if (sim.gi_dims_enabled.w < 0.5) {
        return false;
    }
    let vox = max(sim.gi_origin_voxel.w, 0.05);
    let cell = vec3<i32>(floor((pos - sim.gi_origin_voxel.xyz) / vox));
    let dims = vec3<i32>(sim.gi_dims_enabled.xyz);
    if (any(cell < vec3<i32>(0)) || any(cell >= dims)) {
        return false;
    }
    let occ = textureLoad(voxel_gi_occ, cell, 0).r;
    return occ == 1u;
}

fn find_emitter_index(slot: u32) -> i32 {
    let ec = min(sim.seed_counts.z, 16u);
    for (var i: u32 = 0u; i < 16u; i = i + 1u) {
        if (i >= ec) {
            break;
        }
        let s0 = emitters[i].slice_meta.x;
        let sc = emitters[i].slice_meta.y;
        if (slot >= s0 && slot < s0 + sc) {
            return i32(i);
        }
    }
    return -1;
}

@compute @workgroup_size(64)
fn cs_particles_sim(@builtin(global_invocation_id) gid: vec3<u32>) {
    let idx = gid.x;
    let total = arrayLength(&particles);
    if (idx >= total) {
        return;
    }

    let em_idx = find_emitter_index(idx);
    if (em_idx < 0) {
        particles[idx].pos_age.w = -1.0;
        return;
    }

    let em = emitters[u32(em_idx)];
    let flags = em.slice_meta.w;
    let enabled = ((flags >> 4u) & 1u) != 0u;
    if (!enabled) {
        particles[idx].pos_age.w = -1.0;
        return;
    }

    let dt = clamp(sim.dt_time_pad.x, 0.001, 0.05);
    let time = sim.dt_time_pad.y;
    var p = particles[idx];

    let local_idx = idx - em.slice_meta.x;
    var rng = sim.seed_counts.x ^ (idx * 374761393u) ^ (sim.seed_counts.y * 668265263u) ^ 0x9E3779B9u;

    let max_bounces = flags & 0x0Fu;
    let ramp_count = max((flags >> 8u) & 0x0Fu, 1u);
    let burst_count = u32(max(em.burst_pos_count.w, 0.0));
    let force_burst = burst_count > 0u && local_idx < burst_count;

    let needs_spawn = (p.pos_age.w < 0.0) || (p.pos_age.w >= p.vel_life.w) || force_burst;
    if (needs_spawn) {
        let rx = rand01(&rng) * 2.0 - 1.0;
        let ry = rand01(&rng) * 2.0 - 1.0;
        let rz = rand01(&rng) * 2.0 - 1.0;
        let vx_r = rand01(&rng) * 2.0 - 1.0;
        let vy_r = rand01(&rng) * 2.0 - 1.0;
        let vz_r = rand01(&rng) * 2.0 - 1.0;

        let life = max(em.pos_life.w, 0.25) * (0.7 + 0.6 * rand01(&rng));
        let origin = select(em.pos_life.xyz, em.burst_pos_count.xyz, force_burst);
        let spread_mult = select(1.0, 2.2, force_burst);
        let spawn_pos = origin + vec3<f32>(
            rx * em.area_spread.x * select(1.0, 0.35, force_burst),
            ry * em.area_spread.y * select(1.0, 0.35, force_burst),
            rz * em.area_spread.z * select(1.0, 0.35, force_burst),
        );
        let spawn_vel = em.vel_grav.xyz + vec3<f32>(
            vx_r * em.area_spread.w * spread_mult,
            vy_r * em.area_spread.w * 0.55 * spread_mult + select(0.0, 1.4, force_burst),
            vz_r * em.area_spread.w * spread_mult,
        );

        let initial_age = select(0.0, rand01(&rng) * life, sim.seed_counts.y == 0u && !force_burst);
        let ramp_pick = u32(floor(rand01(&rng) * f32(ramp_count))) % min(ramp_count, 4u);
        let ramp_id = (em.slice_meta.z >> (ramp_pick * 8u)) & 0xFFu;
        let safe_ramp = max(ramp_id, 1u);
        let seed_byte = pcg_hash(rng) & 0xFFu;
        let state_u32 = (u32(em_idx) & 0xFFu)
            | ((max_bounces & 0x0Fu) << 8u)
            | ((safe_ramp & 0xFFu) << 16u)
            | ((seed_byte & 0xFFu) << 24u);

        p.pos_age = vec4<f32>(spawn_pos, initial_age);
        p.vel_life = vec4<f32>(spawn_vel, life);
        p.euler_state = vec4<f32>(
            rand01(&rng) * 6.2831853,
            rand01(&rng) * 6.2831853,
            rand01(&rng) * 6.2831853,
            bitcast<f32>(state_u32),
        );
        p.size_drag = vec4<f32>(
            em.size_phys.x,
            em.size_phys.z,
            em.size_phys.w,
            em.bounce_tumble.w,
        );
        particles[idx] = p;
        return;
    }

    var state_u32 = bitcast<u32>(p.euler_state.w);
    var bounces_left = (state_u32 >> 8u) & 0x0Fu;
    var settled = ((state_u32 >> 12u) & 1u) != 0u;

    let wind = eval_wind_wgsl(p.pos_age.xz, time) + eval_kernels_wgsl(p.pos_age.xyz, time);
    let wind_mag = length(wind);

    if (settled) {
        if (wind_mag * p.size_drag.z > em.bounce_tumble.y) {
            settled = false;
            p.vel_life.x = wind.x * 0.65;
            p.vel_life.y = max(wind.y * 0.5, 0.75 + 0.35 * rand01(&rng));
            p.vel_life.z = wind.z * 0.65;
            bounces_left = max(bounces_left, 1u);
        } else {
            p.pos_age.w = p.pos_age.w + dt;
            particles[idx] = p;
            return;
        }
    }

    let drag = max(p.size_drag.y, 0.05);
    let accel = vec3<f32>(0.0, em.vel_grav.w, 0.0)
        + (wind * p.size_drag.z - p.vel_life.xyz) * drag;

    var next_vel = p.vel_life.xyz + accel * dt;
    var next_pos = p.pos_age.xyz + next_vel * dt;

    // Terrain height collision + restitution / settle
    let ground_y = sample_ground_height(next_pos.xz) + max(p.size_drag.x * 0.5, 0.02);
    if (next_pos.y <= ground_y) {
        next_pos.y = ground_y;
        if (bounces_left > 0u && abs(next_vel.y) > 0.35) {
            next_vel.y = abs(next_vel.y) * clamp(em.bounce_tumble.x, 0.0, 0.9);
            next_vel.x = next_vel.x * 0.72;
            next_vel.z = next_vel.z * 0.72;
            bounces_left = bounces_left - 1u;
        } else {
            next_vel = vec3<f32>(0.0);
            settled = true;
        }
    } else if (sample_voxel_solid(next_pos)) {
        next_pos = p.pos_age.xyz;
        next_vel = -next_vel * clamp(em.bounce_tumble.x, 0.1, 0.8);
    }

    // 3D aerodynamic tumbling while airborne
    let tumble = em.bounce_tumble.z * dt;
    if (!settled) {
        let spd_factor = clamp(length(next_vel) * 0.5 + 0.4, 0.4, 3.0);
        p.euler_state.x = p.euler_state.x + tumble * spd_factor * 1.1;
        p.euler_state.y = p.euler_state.y + tumble * spd_factor * 0.85;
        p.euler_state.z = p.euler_state.z + tumble * spd_factor * 0.65;
    } else {
        p.euler_state.y = 1.5707963;
        p.euler_state.z = 0.0;
    }

    let u_life = clamp((p.pos_age.w + dt) / max(p.vel_life.w, 0.01), 0.0, 1.0);
    p.size_drag.x = mix(em.size_phys.x, em.size_phys.y, u_life);

    state_u32 = (state_u32 & ~(0x1Fu << 8u))
        | ((bounces_left & 0x0Fu) << 8u)
        | (select(0u, 1u, settled) << 12u);
    p.euler_state.w = bitcast<f32>(state_u32);
    p.pos_age = vec4<f32>(next_pos, p.pos_age.w + dt);
    p.vel_life = vec4<f32>(next_vel, p.vel_life.w);
    particles[idx] = p;
}
