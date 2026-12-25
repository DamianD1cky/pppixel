struct CanopyUniforms {
    stage_size_ymin_ymax: vec4<f32>,
    player_pos_depth_radius: vec4<f32>,
    silhouette_color: vec4<f32>,
    player_meta: vec4<u32>, // x = player_present
};

struct SwatchEntryGpu {
    albedo_packed: u32,
    mat_packed: u32,
    specular_packed: u32,
    flags: u32,
};

struct GroupOverrides {
    groups: array<vec4<f32>, 16>,
};

@group(0) @binding(0) var<uniform> u_canopy: CanopyUniforms;

@group(1) @binding(0) var tex_indexed: texture_2d_array<u32>;
@group(1) @binding(1) var tex_direct: texture_2d_array<f32>;
@group(1) @binding(2) var tex_normal_mat: texture_2d_array<f32>;
@group(1) @binding(3) var tex_height: texture_2d_array<f32>;
@group(1) @binding(4) var<storage, read> swatches: array<SwatchEntryGpu>;
@group(1) @binding(5) var<uniform> u_overrides: GroupOverrides;

@group(2) @binding(0) var tex_entity_id: texture_2d<u32>;

struct VsIn {
    @builtin(vertex_index) vid: u32,
    @location(0) stage_rect: vec4<f32>,
    @location(1) atlas_rect: vec4<u32>,
    @location(2) page_enc_flags_id: vec4<u32>,
    @location(3) depth_params: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) local_px: vec2<f32>,
    @location(1) @interpolate(flat) atlas_origin: vec2<u32>,
    @location(2) @interpolate(flat) atlas_size: vec2<u32>,
    @location(3) @interpolate(flat) page_enc_flags_id: vec4<u32>,
    @location(4) @interpolate(flat) depth_params: vec4<f32>,
    @location(5) stage_px: vec2<f32>,
};

struct GBufferOut {
    @location(0) albedo: vec4<f32>,
    @location(1) normal_mat: vec4<f32>,
    @location(2) world_height: f32,
    @location(3) entity_id: u32,
    @builtin(frag_depth) depth: f32,
};

struct SilhouetteOut {
    @location(0) albedo: vec4<f32>,
    @location(1) normal_mat: vec4<f32>,
    @builtin(frag_depth) depth: f32,
};

fn srgb_channel_to_linear(c: f32) -> f32 {
    if (c <= 0.04045) {
        return c / 12.92;
    }
    return pow((c + 0.055) / 1.055, 2.4);
}

fn srgb_to_linear(rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        srgb_channel_to_linear(rgb.x),
        srgb_channel_to_linear(rgb.y),
        srgb_channel_to_linear(rgb.z),
    );
}

fn bayer4x4_threshold(px: vec2<u32>) -> f32 {
    var m = array<u32, 16>(
        0u, 8u, 2u, 10u,
        12u, 4u, 14u, 6u,
        3u, 11u, 1u, 9u,
        15u, 7u, 13u, 5u,
    );
    let idx = ((px.y & 3u) << 2u) | (px.x & 3u);
    return (f32(m[idx]) + 0.5) / 16.0;
}

@vertex
fn vs_main(in: VsIn) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 1.0),
    );
    let corner = corners[in.vid];
    let stage_w = u_canopy.stage_size_ymin_ymax.x;
    let stage_h = u_canopy.stage_size_ymin_ymax.y;

    let sx = in.stage_rect.x + corner.x * in.stage_rect.z;
    let sy = in.stage_rect.y + corner.y * in.stage_rect.w;
    let ndc_x = (sx / stage_w) * 2.0 - 1.0;
    let ndc_y = 1.0 - (sy / stage_h) * 2.0;

    var out: VsOut;
    out.clip_pos = vec4<f32>(ndc_x, ndc_y, 0.5, 1.0);
    let flip_x = (in.page_enc_flags_id.z & 2u) != 0u;
    let u = select(corner.x, 1.0 - corner.x, flip_x);
    out.local_px = vec2<f32>(u * f32(in.atlas_rect.z), corner.y * f32(in.atlas_rect.w));
    out.atlas_origin = in.atlas_rect.xy;
    out.atlas_size = in.atlas_rect.zw;
    out.page_enc_flags_id = in.page_enc_flags_id;
    out.depth_params = in.depth_params;
    out.stage_px = vec2<f32>(sx, sy);
    return out;
}

@fragment
fn fs_canopy(in: VsOut) -> GBufferOut {
    let max_x = max(i32(in.atlas_size.x) - 1, 0);
    let max_y = max(i32(in.atlas_size.y) - 1, 0);
    let tx = clamp(i32(floor(in.local_px.x)), 0, max_x);
    let ty = clamp(i32(floor(in.local_px.y)), 0, max_y);
    let coord = vec2<i32>(i32(in.atlas_origin.x) + tx, i32(in.atlas_origin.y) + ty);

    let color_layer = i32(in.page_enc_flags_id.x);
    let common_layer = i32(in.page_enc_flags_id.y);
    let flags = in.page_enc_flags_id.z;
    let is_direct = (flags & 1u) != 0u;
    let flip_x = (flags & 2u) != 0u;
    let hit_flash = (flags & 4u) != 0u;

    var linear_rgb = vec3<f32>(0.0);
    var emissive_extra = 0.0;
    if (is_direct) {
        let direct_px = textureLoad(tex_direct, coord, color_layer, 0);
        if (direct_px.a < 0.5) {
            discard;
        }
        linear_rgb = direct_px.rgb;
    } else {
        let slot = textureLoad(tex_indexed, coord, color_layer, 0).x;
        if (slot == 0u) {
            discard;
        }
        let safe_slot = min(slot, arrayLength(&swatches) - 1u);
        let sw = swatches[safe_slot];
        let srgb_rgba = unpack4x8unorm(sw.albedo_packed);
        if (srgb_rgba.a < 0.5) {
            discard;
        }
        let group_id = min((sw.mat_packed >> 24u) & 0xFFu, 15u);
        let tint = u_overrides.groups[group_id].xyz;
        linear_rgb = srgb_to_linear(clamp(srgb_rgba.rgb * tint, vec3<f32>(0.0), vec3<f32>(1.0)));
        emissive_extra = f32((sw.mat_packed >> 16u) & 0xFFu) / 255.0;
    }

    let h_local = textureLoad(tex_height, coord, common_layer, 0).x;
    let world_height = in.depth_params.x + h_local * in.depth_params.y;
    let y_min = u_canopy.stage_size_ymin_ymax.z;
    let y_max = u_canopy.stage_size_ymin_ymax.w;
    let span = max(y_max - y_min, 1.0);
    let y_norm = clamp((in.depth_params.z - y_min) / span, 0.0, 1.0);
    let z_bias = clamp(world_height * 0.002, 0.0, 0.08);
    let depth = clamp(0.02 + (1.0 - y_norm) * 0.70 - z_bias + in.depth_params.w, 0.01, 0.77);

    // 4x4 Bayer dither reveal when canopy occludes the player inside reveal_radius_px.
    let player_present = u_canopy.player_meta.x != 0u;
    let radius = u_canopy.player_pos_depth_radius.w;
    if (player_present && radius > 0.5 && depth <= u_canopy.player_pos_depth_radius.z) {
        let dist = length(in.stage_px - u_canopy.player_pos_depth_radius.xy);
        if (dist < radius) {
            let radial_t = clamp(dist / radius, 0.0, 1.0);
            let bayer = bayer4x4_threshold(vec2<u32>(u32(max(in.stage_px.x, 0.0)), u32(max(in.stage_px.y, 0.0))));
            if (radial_t < bayer) {
                discard;
            }
        }
    }

    var normal_mat = textureLoad(tex_normal_mat, coord, common_layer, 0);
    if (flip_x) {
        normal_mat.x = 1.0 - normal_mat.x;
    }
    normal_mat.a = clamp(max(normal_mat.a, emissive_extra), 0.0, 1.0);
    if (hit_flash) {
        linear_rgb = mix(linear_rgb, vec3<f32>(1.0, 0.94, 0.88), 0.85);
        normal_mat.a = max(normal_mat.a, 0.65);
    }

    var out: GBufferOut;
    out.albedo = vec4<f32>(linear_rgb, 1.0);
    out.normal_mat = normal_mat;
    out.world_height = world_height;
    out.entity_id = in.page_enc_flags_id.w;
    out.depth = depth;
    return out;
}

@fragment
fn fs_player_silhouette(in: VsOut) -> SilhouetteOut {
    // Restrict silhouette strictly to pixels occluded by Canopy (layer tag 2), never solid Body/walls.
    let id_dims = vec2<i32>(textureDimensions(tex_entity_id, 0));
    let sp = clamp(vec2<i32>(in.clip_pos.xy), vec2<i32>(0), id_dims - vec2<i32>(1));
    let occluder_id = textureLoad(tex_entity_id, sp, 0).x;
    if (((occluder_id >> 24u) & 255u) != 2u) {
        discard;
    }
    let max_x = max(i32(in.atlas_size.x) - 1, 0);
    let max_y = max(i32(in.atlas_size.y) - 1, 0);
    let tx = clamp(i32(floor(in.local_px.x)), 0, max_x);
    let ty = clamp(i32(floor(in.local_px.y)), 0, max_y);
    let coord = vec2<i32>(i32(in.atlas_origin.x) + tx, i32(in.atlas_origin.y) + ty);
    let color_layer = i32(in.page_enc_flags_id.x);
    let common_layer = i32(in.page_enc_flags_id.y);
    let is_direct = (in.page_enc_flags_id.z & 1u) != 0u;

    if (is_direct) {
        if (textureLoad(tex_direct, coord, color_layer, 0).a < 0.5) {
            discard;
        }
    } else {
        if (textureLoad(tex_indexed, coord, color_layer, 0).x == 0u) {
            discard;
        }
    }

    let h_local = textureLoad(tex_height, coord, common_layer, 0).x;
    let world_height = in.depth_params.x + h_local * in.depth_params.y;
    let y_min = u_canopy.stage_size_ymin_ymax.z;
    let y_max = u_canopy.stage_size_ymin_ymax.w;
    let span = max(y_max - y_min, 1.0);
    let y_norm = clamp((in.depth_params.z - y_min) / span, 0.0, 1.0);
    let z_bias = clamp(world_height * 0.002, 0.0, 0.08);
    let depth = clamp(0.02 + (1.0 - y_norm) * 0.70 - z_bias + in.depth_params.w, 0.01, 0.77);

    // Crisp silhouette outline: emphasize edges (texels touching transparent neighbor)
    var is_edge = false;
    var offsets = array<vec2<i32>, 4>(
        vec2<i32>(1, 0),
        vec2<i32>(-1, 0),
        vec2<i32>(0, 1),
        vec2<i32>(0, -1),
    );
    for (var i = 0; i < 4; i = i + 1) {
        let nx = tx + offsets[i].x;
        let ny = ty + offsets[i].y;
        if (nx < 0 || nx > max_x || ny < 0 || ny > max_y) {
            is_edge = true;
        } else {
            let nc = vec2<i32>(i32(in.atlas_origin.x) + nx, i32(in.atlas_origin.y) + ny);
            if (is_direct) {
                if (textureLoad(tex_direct, nc, color_layer, 0).a < 0.5) {
                    is_edge = true;
                }
            } else if (textureLoad(tex_indexed, nc, color_layer, 0).x == 0u) {
                is_edge = true;
            }
        }
    }

    let col = select(u_canopy.silhouette_color.rgb * 0.55, u_canopy.silhouette_color.rgb, is_edge);
    var out: SilhouetteOut;
    out.albedo = vec4<f32>(col, 1.0);
    out.normal_mat = vec4<f32>(0.5, 0.5, 0.0, select(0.45, 0.95, is_edge));
    out.depth = depth;
    return out;
}
