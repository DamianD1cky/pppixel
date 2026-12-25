@group(0) @binding(0) var tex_ss_albedo: texture_2d<f32>;
@group(0) @binding(1) var tex_ss_normal_mat: texture_2d<f32>;
@group(0) @binding(2) var tex_ss_world_height: texture_2d<f32>;
@group(0) @binding(3) var tex_ss_entity_id: texture_2d<u32>;
@group(0) @binding(4) var tex_ss_depth: texture_depth_2d;

struct ResolveOut {
    @location(0) albedo: vec4<f32>,
    @location(1) normal_mat: vec4<f32>,
    @location(2) world_height: f32,
    @location(3) entity_id: u32,
    @builtin(frag_depth) depth: f32,
};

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
fn fs_resolve_2x(@builtin(position) clip_pos: vec4<f32>) -> ResolveOut {
    let ss_dims = vec2<i32>(textureDimensions(tex_ss_albedo, 0));
    let max_coord = ss_dims - vec2<i32>(1);
    let base = vec2<i32>(clip_pos.xy) * 2;

    var coords = array<vec2<i32>, 4>(
        clamp(base + vec2<i32>(0, 0), vec2<i32>(0), max_coord),
        clamp(base + vec2<i32>(1, 0), vec2<i32>(0), max_coord),
        clamp(base + vec2<i32>(0, 1), vec2<i32>(0), max_coord),
        clamp(base + vec2<i32>(1, 1), vec2<i32>(0), max_coord),
    );

    var albedos: array<vec4<f32>, 4>;
    var normals: array<vec4<f32>, 4>;
    var heights: array<f32, 4>;
    var eids: array<u32, 4>;
    var depths: array<f32, 4>;

    var any_hit = false;
    for (var i = 0; i < 4; i = i + 1) {
        let c = coords[i];
        albedos[i] = textureLoad(tex_ss_albedo, c, 0);
        normals[i] = textureLoad(tex_ss_normal_mat, c, 0);
        heights[i] = textureLoad(tex_ss_world_height, c, 0).x;
        eids[i] = textureLoad(tex_ss_entity_id, c, 0).x;
        depths[i] = textureLoad(tex_ss_depth, c, 0);
        if (depths[i] < 0.9999) {
            any_hit = true;
        }
    }

    var out: ResolveOut;
    if (!any_hit) {
        out.albedo = vec4<f32>(0.0, 0.0, 0.0, 0.0);
        out.normal_mat = vec4<f32>(0.5, 0.5, 0.0, 0.0);
        out.world_height = -4.0;
        out.entity_id = 0u;
        out.depth = 1.0;
        return out;
    }

    // 1. Foreground-first primary surface selection so thin ropes, trusses & railings stay unbroken.
    var best_idx = 0;
    var best_d = 2.0;
    var best_em = -1.0;
    var best_is_body = false;

    for (var i = 0; i < 4; i = i + 1) {
        let d = depths[i];
        if (d >= 0.9999) {
            continue;
        }
        let em = normals[i].w;
        let layer = (eids[i] >> 24u) & 127u;
        let is_body = (layer != 0u);

        var take = false;
        if (d < best_d - 0.00035) {
            take = true;
        } else if (abs(d - best_d) <= 0.00035) {
            if (em > best_em + 0.08) {
                take = true;
            } else if (abs(em - best_em) <= 0.08 && is_body && !best_is_body) {
                take = true;
            }
        }
        if (take) {
            best_idx = i;
            best_d = d;
            best_em = em;
            best_is_body = is_body;
        }
    }

    let primary_eid = eids[best_idx];
    let primary_nm = normals[best_idx];
    let primary_n = decode_oct_normal(primary_nm.xy);

    // 2. Coplanar same-entity albedo anti-aliasing + peak emissive preservation without silhouette bleed.
    var accum_albedo = vec3<f32>(0.0);
    var accum_weight = 0.0;
    var peak_em = primary_nm.w;
    var peak_em_idx = best_idx;

    for (var i = 0; i < 4; i = i + 1) {
        let d = depths[i];
        if (d >= 0.9999) {
            continue;
        }
        if (d <= best_d + 0.003) {
            let em = normals[i].w;
            if (em > peak_em) {
                peak_em = em;
                peak_em_idx = i;
            }
        }
        if (eids[i] == primary_eid && abs(d - best_d) < 0.0016) {
            let ni = decode_oct_normal(normals[i].xy);
            if (dot(primary_n, ni) > 0.78) {
                accum_albedo += albedos[i].rgb;
                accum_weight += 1.0;
            }
        }
    }

    var resolved_rgb = select(albedos[best_idx].rgb, accum_albedo / accum_weight, accum_weight > 0.5);
    if (peak_em > 0.25 && peak_em > primary_nm.w + 0.05) {
        resolved_rgb = mix(resolved_rgb, albedos[peak_em_idx].rgb, clamp(peak_em * 0.85, 0.0, 0.9));
    }

    out.albedo = vec4<f32>(resolved_rgb, 1.0);
    out.normal_mat = vec4<f32>(primary_nm.xyz, peak_em);
    out.world_height = heights[best_idx];
    out.entity_id = primary_eid;
    out.depth = best_d;
    return out;
}
