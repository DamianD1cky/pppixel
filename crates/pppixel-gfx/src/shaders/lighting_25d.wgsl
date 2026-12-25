struct LightingUniforms {
    stage_size_ppu_foreshorten: vec4<f32>,
    sun_dir_intensity: vec4<f32>,
    sun_color_hscale: vec4<f32>,
    ambient_color_intensity: vec4<f32>,
    shadow_tint_pad: vec4<f32>,
};

struct MaterialTable {
    // x = roughness, y = specular_strength, z = posterize_steps, w = rim_strength
    mats: array<vec4<f32>, 256>,
};

@group(0) @binding(0) var<uniform> u_light: LightingUniforms;
@group(0) @binding(1) var<uniform> u_mats: MaterialTable;

@group(1) @binding(0) var tex_albedo: texture_2d<f32>;
@group(1) @binding(1) var tex_normal_mat: texture_2d<f32>;
@group(1) @binding(2) var tex_world_height: texture_2d<f32>;

fn decode_oct_normal(enc: vec2<f32>) -> vec3<f32> {
    let f = enc * 2.0 - 1.0;
    var n = vec3<f32>(f.x, f.y, 1.0 - abs(f.x) - abs(f.y));
    if (n.z < 0.0) {
        let sx = select(-1.0, 1.0, n.x >= 0.0);
        let sy = select(-1.0, 1.0, n.y >= 0.0);
        let nx = (1.0 - abs(n.y)) * sx;
        let ny = (1.0 - abs(n.x)) * sy;
        n.x = nx;
        n.y = ny;
    }
    return normalize(n);
}

fn quantize_ndl(ndl: f32, steps: f32) -> f32 {
    if (steps >= 2.0) {
        return clamp(floor(ndl * steps + 0.5) / steps, 0.0, 1.0);
    }
    return ndl;
}

// --- Sub-pass 3A: Fullscreen Sun + Ambient + 24-step Heightfield Shadow Raymarch + Contact AO ---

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
fn fs_sun(@builtin(position) clip_pos: vec4<f32>) -> @location(0) vec4<f32> {
    let dims = textureDimensions(tex_albedo, 0);
    let px = clamp(vec2<i32>(clip_pos.xy), vec2<i32>(0), vec2<i32>(dims) - vec2<i32>(1));

    let albedo = textureLoad(tex_albedo, px, 0).rgb;
    let nm = textureLoad(tex_normal_mat, px, 0);
    let world_h = textureLoad(tex_world_height, px, 0).x;

    // Pass 1 clears rt_world_height to -4.0; empty void pixels preserve background albedo untouched.
    if (world_h < -3.5) {
        return vec4<f32>(max(albedo, vec3<f32>(0.0)), 1.0);
    }

    let normal = decode_oct_normal(nm.xy);
    let mat_id = min(u32(round(nm.z * 255.0)), 255u);
    let emissive = nm.w;
    let mat = u_mats.mats[mat_id];
    let roughness = clamp(mat.x, 0.08, 1.0);
    let spec_strength = mat.y;
    let posterize_steps = mat.z;
    let rim_strength = mat.w;

    let raw_sun = u_light.sun_dir_intensity.xyz;
    let sun_dir = select(
        normalize(vec3<f32>(0.35, -0.45, 0.82)),
        normalize(raw_sun),
        length(raw_sun) > 1e-4,
    );
    let sun_intensity = u_light.sun_dir_intensity.w;
    let sun_color = u_light.sun_color_hscale.rgb;
    let ppu = u_light.stage_size_ppu_foreshorten.z;
    let foreshorten = u_light.stage_size_ppu_foreshorten.w;
    let h_scale_y = u_light.sun_color_hscale.w;

    // 24-step fixed-stride heightfield shadow raymarch in stage pixel space.
    var shadow_vis = 1.0;
    let horiz_len = max(length(sun_dir.xy), 0.05);
    let step_px = vec2<f32>(
        sun_dir.x / horiz_len,
        (sun_dir.y * foreshorten) / horiz_len,
    ) * 2.25;
    let step_world_xy = 2.25 / max(ppu, 1.0);
    let dz_per_step = (sun_dir.z / horiz_len) * step_world_xy * max(h_scale_y, 0.25) * 3.2;

    for (var s = 1; s <= 24; s = s + 1) {
        let sp = vec2<i32>(round(vec2<f32>(px) + step_px * f32(s)));
        if (sp.x < 0 || sp.y < 0 || sp.x >= i32(dims.x) || sp.y >= i32(dims.y)) {
            break;
        }
        let sample_h = textureLoad(tex_world_height, sp, 0).x;
        let ray_h = world_h + dz_per_step * f32(s);
        let diff = sample_h - ray_h;
        if (diff > 0.06) {
            let penumbra = clamp(1.0 - diff * 0.90, 0.16, 0.84);
            let dist_soft = mix(0.24, 0.58, f32(s) / 24.0);
            shadow_vis = min(shadow_vis, max(penumbra * dist_soft, 0.16));
        }
    }

    // Height-buffer Contact AO: darkens wall-base creases, stair risers, and roof-eave transitions.
    var ao_offsets = array<vec2<i32>, 8>(
        vec2<i32>(-2, 0), vec2<i32>(2, 0), vec2<i32>(0, -2), vec2<i32>(0, 2),
        vec2<i32>(-3, -2), vec2<i32>(3, -2), vec2<i32>(-3, 2), vec2<i32>(3, 2),
    );
    var ao_acc = 0.0;
    let max_coord = vec2<i32>(dims) - vec2<i32>(1);
    for (var k = 0; k < 8; k = k + 1) {
        let np = clamp(px + ao_offsets[k], vec2<i32>(0), max_coord);
        let nh = textureLoad(tex_world_height, np, 0).x;
        if (nh > -3.5) {
            let dh = nh - world_h;
            if (dh > 0.08) {
                ao_acc += clamp((dh - 0.08) * 1.15, 0.0, 1.0);
            }
        }
    }
    let contact_ao = clamp(1.0 - (ao_acc / 8.0) * 0.42, 0.62, 1.0);

    var ndl = max(dot(normal, sun_dir), 0.0);
    ndl = quantize_ndl(ndl, posterize_steps);

    let view_dir = normalize(vec3<f32>(0.0, 0.35, 0.93));
    let half_vec = normalize(sun_dir + view_dir);
    let shininess = mix(48.0, 4.0, roughness);
    let spec = pow(max(dot(normal, half_vec), 0.0), shininess) * spec_strength * shadow_vis * contact_ao;

    let rim = pow(1.0 - max(dot(normal, view_dir), 0.0), 2.5) * rim_strength * (0.35 + 0.65 * shadow_vis);

    let ambient_base = u_light.ambient_color_intensity.rgb * u_light.ambient_color_intensity.w;
    let hemi = mix(0.84, 1.08, clamp(normal.z * 0.5 + 0.5, 0.0, 1.0));
    let ambient_tinted = mix(u_light.shadow_tint_pad.rgb, ambient_base, shadow_vis) * contact_ao * hemi;
    let direct_term = sun_color * (sun_intensity * ndl * shadow_vis * mix(0.76, 1.0, contact_ao));

    var lit = albedo * (ambient_tinted + direct_term) + sun_color * (spec + rim * 0.35);

    // Add self-emissive radiance (scaled > 1.0 so Pass 4 bloom picks up glowing lanterns/runes).
    if (emissive > 0.01) {
        lit += albedo * (emissive * 2.4);
    }

    return vec4<f32>(max(lit, vec3<f32>(0.0)), 1.0);
}

// --- Sub-pass 3B: Instanced 2D Deferred Additive Point Light Quads (unlimited > 16 lights) ---

struct PointLightVsIn {
    @builtin(vertex_index) vid: u32,
    @location(0) stage_pos_z_radius_px: vec4<f32>,
    @location(1) color_intensity: vec4<f32>,
};

struct PointLightVsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) @interpolate(flat) stage_pos_z_radius_px: vec4<f32>,
    @location(1) @interpolate(flat) color_intensity: vec4<f32>,
};

@vertex
fn vs_point_light(in: PointLightVsIn) -> PointLightVsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(1.0, -1.0),
        vec2<f32>(-1.0, 1.0),
        vec2<f32>(1.0, -1.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, 1.0),
    );
    let c = corners[in.vid];
    let stage_w = u_light.stage_size_ppu_foreshorten.x;
    let stage_h = u_light.stage_size_ppu_foreshorten.y;
    let ppu = max(u_light.stage_size_ppu_foreshorten.z, 1.0);
    let foreshorten = max(u_light.stage_size_ppu_foreshorten.w, 0.25);
    let h_scale_y = max(u_light.sun_color_hscale.w, 0.25);
    let radius_px = in.stage_pos_z_radius_px.w;
    let center_y = in.stage_pos_z_radius_px.y - in.stage_pos_z_radius_px.z * h_scale_y * ppu;
    let half_h_px = radius_px * length(vec2<f32>(foreshorten, h_scale_y));

    let sx = in.stage_pos_z_radius_px.x + c.x * radius_px;
    let sy = center_y + c.y * half_h_px;
    let ndc_x = (sx / stage_w) * 2.0 - 1.0;
    let ndc_y = 1.0 - (sy / stage_h) * 2.0;

    var out: PointLightVsOut;
    out.clip_pos = vec4<f32>(ndc_x, ndc_y, 0.0, 1.0);
    out.stage_pos_z_radius_px = in.stage_pos_z_radius_px;
    out.color_intensity = in.color_intensity;
    return out;
}

@fragment
fn fs_point_light(in: PointLightVsOut) -> @location(0) vec4<f32> {
    let dims = textureDimensions(tex_albedo, 0);
    let px = clamp(vec2<i32>(in.clip_pos.xy), vec2<i32>(0), vec2<i32>(dims) - vec2<i32>(1));

    let world_h = textureLoad(tex_world_height, px, 0).x;
    if (world_h < -3.5) {
        discard;
    }

    let ppu = max(u_light.stage_size_ppu_foreshorten.z, 1.0);
    let foreshorten = max(u_light.stage_size_ppu_foreshorten.w, 0.25);
    let h_scale_y = max(u_light.sun_color_hscale.w, 0.25);
    let radius_px = max(in.stage_pos_z_radius_px.w, 1.0);
    let radius_world = radius_px / ppu;
    let light_z = in.stage_pos_z_radius_px.z;

    // Reconstruct true 2.5D ground-projected pixel offset and 3D world vector from pixel to light.
    let px_ground_y = in.clip_pos.y + world_h * h_scale_y * ppu;
    let dx_world = (in.stage_pos_z_radius_px.x - in.clip_pos.x) / ppu;
    let dy_world = (in.stage_pos_z_radius_px.y - px_ground_y) / (ppu * foreshorten);
    let dz_world = light_z - world_h;
    let light_vec = vec3<f32>(dx_world, dy_world, dz_world);
    let dist_world = length(light_vec);
    if (dist_world >= radius_world) {
        discard;
    }

    let albedo = textureLoad(tex_albedo, px, 0).rgb;
    let nm = textureLoad(tex_normal_mat, px, 0);
    let normal = decode_oct_normal(nm.xy);
    let mat_id = min(u32(round(nm.z * 255.0)), 255u);
    let mat = u_mats.mats[mat_id];
    let roughness = clamp(mat.x, 0.08, 1.0);
    let spec_strength = mat.y;
    let posterize_steps = mat.z;

    let light_dir = select(
        vec3<f32>(0.0, 0.0, 1.0),
        light_vec / dist_world,
        dist_world > 1e-4,
    );

    // 8-step local heightfield shadow marching in stage space toward the elevated light's stage position.
    var local_shadow = 1.0;
    let light_stage_px = vec2<f32>(
        in.stage_pos_z_radius_px.x,
        in.stage_pos_z_radius_px.y - light_z * h_scale_y * ppu,
    );
    let ray_px = (light_stage_px - in.clip_pos.xy) / 8.0;
    for (var s = 1; s < 8; s = s + 1) {
        let t = f32(s) / 8.0;
        let sp = vec2<i32>(round(in.clip_pos.xy + ray_px * f32(s)));
        if (sp.x < 0 || sp.y < 0 || sp.x >= i32(dims.x) || sp.y >= i32(dims.y)) {
            break;
        }
        let sh = textureLoad(tex_world_height, sp, 0).x;
        let ray_h = mix(world_h, light_z, t);
        if (sh > ray_h + 0.35) {
            local_shadow = min(local_shadow, 0.32);
        }
    }

    let norm_d = clamp(dist_world / radius_world, 0.0, 1.0);
    let atten = (1.0 - norm_d) * (1.0 - norm_d) / (1.0 + 1.8 * norm_d * norm_d);
    var ndl = max(dot(normal, light_dir), 0.15);
    ndl = quantize_ndl(ndl, posterize_steps);

    let view_dir = normalize(vec3<f32>(0.0, 0.35, 0.93));
    let half_vec = normalize(light_dir + view_dir);
    let shininess = mix(48.0, 4.0, roughness);
    let spec = pow(max(dot(normal, half_vec), 0.0), shininess) * spec_strength;

    let radiance = in.color_intensity.rgb * (in.color_intensity.w * atten * local_shadow);
    let contrib = (albedo * ndl + vec3<f32>(spec * 0.6)) * radiance;
    return vec4<f32>(max(contrib, vec3<f32>(0.0)), 0.0);
}
