struct GpuParticle25D {
    pos_age: vec4<f32>,      // xyz = world 2.5D pos, w = age_sec
    vel_life: vec4<f32>,     // xyz = vel, w = lifetime_sec (<=0 means dead)
    color_start: vec4<f32>,
    color_end: vec4<f32>,
    props: vec4<f32>,        // x = size_px, y = wind_resp, z = collide_flag, w = emissive_flag
    aux: vec4<f32>,          // x = gravity_z
};

struct EmitterGpu25D {
    pos_rate: vec4<f32>,
    vel_life: vec4<f32>,
    spread_grav: vec4<f32>,
    color_start: vec4<f32>,
    color_end: vec4<f32>,
    params: vec4<f32>,       // x = wind_resp, y = size_px, z = collide_flag, w = emissive_flag
    slice: vec4<u32>,        // x = start_slot, y = slot_count
};

struct FieldKernelGpu25D {
    pos_radius: vec4<f32>,   // xy = pos, z = radius, w = strength
    dir_time: vec4<f32>,     // xy = dir, z = birth_time, w = lifetime
    kind_pad: vec4<u32>,     // x = kind (0=push, 1=vortex, 2=radial, 3=turbulence)
};

struct ParticleSimUniforms {
    dt_time_seed_step: vec4<f32>,
    counts: vec4<u32>,       // x = max_particles, y = num_emitters, z = num_kernels
    wind0: vec4<f32>,        // xy = dir, z = base_strength, w = wave_speed
    wind1: vec4<f32>,        // x = gust_amp, y = gust_freq, z = enabled
    wind_origin: vec4<f32>,  // xy = origin_xy
    cam0: vec4<f32>,         // x = virt_w, y = virt_h, z = cam_snap_x, w = cam_snap_y
    cam1: vec4<f32>,         // x = ppu, y = foreshorten_y, z = height_scale_y
};

@group(0) @binding(0) var<uniform> u_sim: ParticleSimUniforms;
@group(0) @binding(1) var<storage, read_write> particles: array<GpuParticle25D>;
@group(0) @binding(2) var<storage, read> emitters: array<EmitterGpu25D>;
@group(0) @binding(3) var<storage, read> kernels: array<FieldKernelGpu25D>;
@group(0) @binding(4) var tex_world_height: texture_2d<f32>;

fn hash_u32(v: u32) -> u32 {
    var x = v ^ 0x9e3779b9u;
    x = (x ^ (x >> 16u)) * 0x45d9f3bu;
    x = (x ^ (x >> 16u)) * 0x45d9f3bu;
    return x ^ (x >> 16u);
}

fn rand_f32(seed: u32) -> f32 {
    return f32(hash_u32(seed) & 0x00FFFFFFu) / f32(0x01000000u);
}

fn world_to_stage_px(pos: vec3<f32>) -> vec2<f32> {
    let half_w = u_sim.cam0.x * 0.5 + 1.0;
    let half_h = u_sim.cam0.y * 0.5 + 1.0;
    let ppu = u_sim.cam1.x;
    let foreshorten = u_sim.cam1.y;
    let h_scale = u_sim.cam1.z;
    let wx = pos.x * ppu;
    let wy = (pos.y * foreshorten - pos.z * h_scale) * ppu;
    return vec2<f32>(wx - u_sim.cam0.z + half_w, wy - u_sim.cam0.w + half_h);
}

fn eval_wind(xy: vec2<f32>, time_sec: f32) -> vec2<f32> {
    var total = vec2<f32>(0.0);
    if (u_sim.wind1.z > 0.5) {
        let dlen = max(length(u_sim.wind0.xy), 1e-4);
        let dir = u_sim.wind0.xy / dlen;
        let along = dot(xy - u_sim.wind_origin.xy, dir);
        let phase = (along - time_sec * u_sim.wind0.w) * u_sim.wind1.y;
        let gust = sin(phase) * u_sim.wind1.x;
        total += dir * (u_sim.wind0.z + gust);
    }
    let num_k = min(u_sim.counts.z, 32u);
    for (var i = 0u; i < num_k; i = i + 1u) {
        let k = kernels[i];
        let lifetime = k.dir_time.w;
        let age = time_sec - k.dir_time.z;
        if (lifetime > 0.0 && (age < 0.0 || age >= lifetime)) {
            continue;
        }
        let radius = k.pos_radius.z;
        if (radius <= 1e-4) {
            continue;
        }
        let delta = xy - k.pos_radius.xy;
        let dist = length(delta);
        if (dist >= radius) {
            continue;
        }
        let f = 1.0 - dist / radius;
        let fade = select(1.0, clamp(1.0 - age / max(lifetime, 1e-4), 0.0, 1.0), lifetime > 0.0);
        let weight = k.pos_radius.w * f * f * fade;
        let kind = k.kind_pad.x;
        if (kind == 0u) {
            let dl = max(length(k.dir_time.xy), 1e-4);
            total += (k.dir_time.xy / dl) * weight;
        } else if (kind == 1u && dist > 1e-4) {
            total += vec2<f32>(-delta.y / dist, delta.x / dist) * weight;
        } else if (kind == 2u && dist > 1e-4) {
            total += (delta / dist) * weight;
        } else if (kind == 3u) {
            let ph = xy.x * 2.1 + xy.y * 1.7 + time_sec * 4.5;
            total += vec2<f32>(sin(ph), cos(ph * 1.37)) * weight;
        }
    }
    return total;
}

@compute @workgroup_size(64)
fn cs_sim(@builtin(global_invocation_id) gid: vec3<u32>) {
    let idx = gid.x;
    if (idx >= u_sim.counts.x) {
        return;
    }

    let dt = u_sim.dt_time_seed_step.x;
    let time_sec = u_sim.dt_time_seed_step.y;
    let base_seed = u32(u_sim.dt_time_seed_step.z) ^ (u32(u_sim.dt_time_seed_step.w) * 747796405u) ^ (idx * 2891336453u);

    var p = particles[idx];
    var age = p.pos_age.w + dt;
    var life = p.vel_life.w;

    if (life <= 0.0 || age >= life) {
        // Check whether this slot belongs to an active emitter for deterministic respawn.
        let num_e = u_sim.counts.y;
        var spawned = false;
        for (var ei = 0u; ei < num_e; ei = ei + 1u) {
            let em = emitters[ei];
            if (idx >= em.slice.x && idx < em.slice.x + em.slice.y) {
                if (em.pos_rate.w > 0.0 && dt > 0.0) {
                    let prob = clamp(em.pos_rate.w * dt / max(f32(em.slice.y), 1.0), 0.0, 1.0);
                    let r0 = rand_f32(base_seed + 1u);
                    if (r0 <= prob) {
                    let rx = rand_f32(base_seed + 2u) * 2.0 - 1.0;
                    let ry = rand_f32(base_seed + 3u) * 2.0 - 1.0;
                    let rz = rand_f32(base_seed + 4u) * 2.0 - 1.0;
                        let r_age = rand_f32(base_seed + 5u) * dt;
                    p.pos_age = vec4<f32>(
                        em.pos_rate.x + rx * 0.15,
                        em.pos_rate.y + ry * 0.15,
                        em.pos_rate.z,
                        r_age,
                    );
                    p.vel_life = vec4<f32>(
                        em.vel_life.x + rx * em.spread_grav.x,
                        em.vel_life.y + ry * em.spread_grav.y,
                        em.vel_life.z + rz * em.spread_grav.z,
                        max(em.vel_life.w, 0.1),
                    );
                    p.color_start = em.color_start;
                    p.color_end = em.color_end;
                    p.props = vec4<f32>(em.params.y, em.params.x, em.params.z, em.params.w);
                        p.aux = vec4<f32>(em.spread_grav.w, 0.0, 0.0, 0.0);
                    spawned = true;
                    }
                }
                break;
            }
        }
        if (!spawned) {
            p.vel_life.w = 0.0;
        }
        particles[idx] = p;
        return;
    }

    // Integrate 2.5D motion using analytic wind + field kernels + gravity_z.
    var pos = p.pos_age.xyz;
    var vel = p.vel_life.xyz;
    let wind = eval_wind(pos.xy, time_sec);
    vel.x += wind.x * p.props.y * dt;
    vel.y += wind.y * p.props.y * dt;
    vel.z += p.aux.x * dt;
    vel *= max(1.0 - 0.65 * dt, 0.2);
    pos += vel * dt;

    // 2.5D heightfield collision against rt_world_height (no 3D voxel GI!).
    if (p.props.z > 0.5) {
        let dims = vec2<i32>(textureDimensions(tex_world_height, 0));
        let sp = vec2<i32>(round(world_to_stage_px(pos)));
        var floor_z = 0.0;
        if (sp.x >= 0 && sp.y >= 0 && sp.x < dims.x && sp.y < dims.y) {
            floor_z = max(textureLoad(tex_world_height, sp, 0).x, 0.0);
        }
        if (pos.z < floor_z) {
            pos.z = floor_z + 0.02;
            if (vel.z < 0.0) {
                vel.z = -vel.z * 0.42;
                vel.x *= 0.72;
                vel.y *= 0.72;
            }
        }
    } else if (pos.z < 0.0) {
        pos.z = 0.0;
        vel.z = abs(vel.z) * 0.35;
    }

    p.pos_age = vec4<f32>(pos, age);
    p.vel_life = vec4<f32>(vel, life);
    particles[idx] = p;
}
