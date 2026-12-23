struct VoxelGiUniforms {
    grid_dims_steps: vec4<u32>,      // x, y, z, max_ray_steps
    origin_voxel_size: vec4<f32>,    // origin_x, origin_y, origin_z, voxel_size
    sun_dir_shadow: vec4<f32>,       // sun_x, sun_y, sun_z, soft_shadow_strength
    sky_ambient_intensity: vec4<f32>,// sky_r, sky_g, sky_b, gi_intensity
    params: vec4<f32>,               // emissive_boost, ray_count, bounce_idx, night
};

@group(0) @binding(0)
var<uniform> gi: VoxelGiUniforms;
@group(0) @binding(1)
var occ_tex: texture_3d<u32>;
@group(0) @binding(2)
var emissive_tex: texture_3d<f32>;
@group(0) @binding(3)
var prev_radiance_tex: texture_3d<f32>;
@group(0) @binding(4)
var out_radiance_tex: texture_storage_3d<rgba16float, write>;

fn in_bounds(c: vec3<i32>, dims: vec3<i32>) -> bool {
    return c.x >= 0 && c.y >= 0 && c.z >= 0 && c.x < dims.x && c.y < dims.y && c.z < dims.z;
}

fn gi_ray_dir(idx: u32) -> vec3<f32> {
    switch (idx % 14u) {
        case 0u: { return normalize(vec3<f32>( 1.0,  0.35,  0.0)); }
        case 1u: { return normalize(vec3<f32>(-1.0,  0.35,  0.0)); }
        case 2u: { return normalize(vec3<f32>( 0.0,  0.35,  1.0)); }
        case 3u: { return normalize(vec3<f32>( 0.0,  0.35, -1.0)); }
        case 4u: { return normalize(vec3<f32>( 0.7,  0.65,  0.7)); }
        case 5u: { return normalize(vec3<f32>(-0.7,  0.65,  0.7)); }
        case 6u: { return normalize(vec3<f32>( 0.7,  0.65, -0.7)); }
        case 7u: { return normalize(vec3<f32>(-0.7,  0.65, -0.7)); }
        case 8u: { return normalize(vec3<f32>( 0.0,  1.0,   0.0)); }
        case 9u: { return normalize(vec3<f32>( 0.85, -0.25,  0.45)); }
        case 10u: { return normalize(vec3<f32>(-0.85, -0.25,  0.45)); }
        case 11u: { return normalize(vec3<f32>( 0.45, -0.25, -0.85)); }
        case 12u: { return normalize(vec3<f32>(-0.45, -0.25, -0.85)); }
        default: { return normalize(vec3<f32>( 0.0, -0.95,  0.3)); }
    }
}

struct DdaHit {
    hit: bool,
    occ: u32,
    cell: vec3<i32>,
    dist_vox: f32,
};

fn trace_voxel_dda(origin_cell: vec3<i32>, dir: vec3<f32>, dims: vec3<i32>, max_steps: u32) -> DdaHit {
    var result: DdaHit;
    result.hit = false;
    result.occ = 0u;
    result.cell = origin_cell;
    result.dist_vox = f32(max_steps);

    let eps = 1e-5;
    let safe_dir = vec3<f32>(
        select(dir.x, eps, abs(dir.x) < eps),
        select(dir.y, eps, abs(dir.y) < eps),
        select(dir.z, eps, abs(dir.z) < eps),
    );

    let step = vec3<i32>(
        select(-1, 1, safe_dir.x > 0.0),
        select(-1, 1, safe_dir.y > 0.0),
        select(-1, 1, safe_dir.z > 0.0),
    );
    let t_delta = abs(vec3<f32>(1.0) / safe_dir);
    var t_max = t_delta * 0.5;
    var cell = origin_cell;

    for (var s: u32 = 0u; s < max_steps; s = s + 1u) {
        var dist = 0.0;
        if (t_max.x <= t_max.y && t_max.x <= t_max.z) {
            dist = t_max.x;
            t_max.x = t_max.x + t_delta.x;
            cell.x = cell.x + step.x;
        } else if (t_max.y <= t_max.z) {
            dist = t_max.y;
            t_max.y = t_max.y + t_delta.y;
            cell.y = cell.y + step.y;
        } else {
            dist = t_max.z;
            t_max.z = t_max.z + t_delta.z;
            cell.z = cell.z + step.z;
        }

        if (!in_bounds(cell, dims)) {
            break;
        }
        let occ = textureLoad(occ_tex, cell, 0).r;
        if (occ > 0u) {
            result.hit = true;
            result.occ = occ;
            result.cell = cell;
            result.dist_vox = max(dist, 0.5);
            return result;
        }
    }
    return result;
}

@compute @workgroup_size(4, 4, 4)
fn cs_voxel_gi(@builtin(global_invocation_id) gid: vec3<u32>) {
    let dims_u = gi.grid_dims_steps.xyz;
    if (gid.x >= dims_u.x || gid.y >= dims_u.y || gid.z >= dims_u.z) {
        return;
    }
    let dims = vec3<i32>(dims_u);
    let cell = vec3<i32>(gid);
    let max_steps = max(gi.grid_dims_steps.w, 4u);
    let ray_count = clamp(u32(gi.params.y + 0.5), 4u, 14u);
    let bounce_idx = gi.params.z;
    let night = gi.params.w;
    let voxel_size = max(gi.origin_voxel_size.w, 0.05);

    let self_occ = textureLoad(occ_tex, cell, 0).r;
    let self_em = textureLoad(emissive_tex, cell, 0);
    if (self_occ == 2u) {
        textureStore(out_radiance_tex, cell, vec4<f32>(self_em.rgb, 1.0));
        return;
    }

    // 1. Directional sun DDA soft shadow ray
    let sun_dir = normalize(gi.sun_dir_shadow.xyz);
    let shadow_strength = clamp(gi.sun_dir_shadow.w, 0.0, 1.0);
    let sun_hit = trace_voxel_dda(cell, sun_dir, dims, max_steps);
    var sun_vis = 1.0;
    if (sun_hit.hit && sun_hit.occ == 1u) {
        let penumbra = clamp(sun_hit.dist_vox / f32(max_steps), 0.0, 0.45);
        sun_vis = mix(1.0 - shadow_strength, 1.0, penumbra * 0.35);
    }

    // 2. Multi-direction DDA diffuse color-bleed & sky hemisphere gather
    let sky_col = gi.sky_ambient_intensity.rgb * mix(1.0, 0.28, night);
    var accum = vec3<f32>(0.0);
    for (var r: u32 = 0u; r < 14u; r = r + 1u) {
        if (r >= ray_count) {
            break;
        }
        let rdir = gi_ray_dir(r);
        let hit = trace_voxel_dda(cell, rdir, dims, max_steps);
        if (hit.hit) {
            let world_dist = hit.dist_vox * voxel_size;
            let atten = 1.0 / (1.0 + world_dist * world_dist * 0.45);
            if (hit.occ == 2u) {
                let em = textureLoad(emissive_tex, hit.cell, 0).rgb;
                accum = accum + em * atten * 2.2;
            } else if (bounce_idx > 0.5) {
                let bounced = textureLoad(prev_radiance_tex, hit.cell, 0).rgb;
                let albedo_tint = max(textureLoad(emissive_tex, hit.cell, 0).rgb, vec3<f32>(0.25));
                accum = accum + bounced * albedo_tint * atten * 0.55;
            }
        } else {
            let sky_w = max(rdir.y * 0.65 + 0.35, 0.0);
            accum = accum + sky_col * sky_w;
        }
    }

    let avg_radiance = (accum / f32(ray_count)) * gi.sky_ambient_intensity.w;
    textureStore(out_radiance_tex, cell, vec4<f32>(avg_radiance, sun_vis));
}
