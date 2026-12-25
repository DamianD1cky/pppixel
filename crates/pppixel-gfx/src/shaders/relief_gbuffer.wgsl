struct ReliefUniforms {
    stage_size_ymin_ymax: vec4<f32>,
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

@group(0) @binding(0) var<uniform> u_relief: ReliefUniforms;

@group(1) @binding(0) var tex_indexed: texture_2d_array<u32>;
@group(1) @binding(1) var tex_direct: texture_2d_array<f32>;
@group(1) @binding(2) var tex_normal_mat: texture_2d_array<f32>;
@group(1) @binding(3) var tex_height: texture_2d_array<f32>;
@group(1) @binding(4) var<storage, read> swatches: array<SwatchEntryGpu>;
@group(1) @binding(5) var<uniform> u_overrides: GroupOverrides;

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
};

struct GBufferOut {
    @location(0) albedo: vec4<f32>,
    @location(1) normal_mat: vec4<f32>,
    @location(2) world_height: f32,
    @location(3) entity_id: u32,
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
    let stage_w = u_relief.stage_size_ymin_ymax.x;
    let stage_h = u_relief.stage_size_ymin_ymax.y;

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
    return out;
}

@fragment
fn fs_main(in: VsOut) -> GBufferOut {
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
        let swatch_count = arrayLength(&swatches);
        let safe_slot = min(slot, swatch_count - 1u);
        let sw = swatches[safe_slot];
        let srgb_rgba = unpack4x8unorm(sw.albedo_packed);
        if (srgb_rgba.a < 0.5) {
            discard;
        }
        let group_id = min((sw.mat_packed >> 24u) & 0xFFu, 15u);
        let tint = u_overrides.groups[group_id].xyz;
        let tinted_srgb = clamp(srgb_rgba.rgb * tint, vec3<f32>(0.0), vec3<f32>(1.0));
        linear_rgb = srgb_to_linear(tinted_srgb);
        emissive_extra = f32((sw.mat_packed >> 16u) & 0xFFu) / 255.0;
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

    let h_local = textureLoad(tex_height, coord, common_layer, 0).x;
    let base_z = in.depth_params.x;
    let height_scale = in.depth_params.y;
    let y_world = in.depth_params.z;
    let depth_bias = in.depth_params.w;
    let world_height = base_z + h_local * height_scale;

    let y_min = u_relief.stage_size_ymin_ymax.z;
    let y_max = u_relief.stage_size_ymin_ymax.w;
    let span = max(y_max - y_min, 1.0);
    let y_norm = clamp((y_world - y_min) / span, 0.0, 1.0);
    let layer_tag = (in.page_enc_flags_id.w >> 24u) & 255u;
    var depth: f32;
    if (layer_tag == 0u) {
        // Ground band: strictly deeper than Decal (0.78..0.88) and Body/Canopy (0.01..0.77).
        let z_sub = clamp(world_height * 0.0005, 0.0, 0.01);
        depth = clamp(0.88 + (1.0 - y_norm) * 0.095 - z_sub + depth_bias, 0.87, 0.99);
    } else if (layer_tag == 3u) {
        // Decal band: sits above Ground and below all standing Body/Canopy geometry.
        let z_sub = clamp(world_height * 0.0005, 0.0, 0.01);
        depth = clamp(0.78 + (1.0 - y_norm) * 0.090 - z_sub + depth_bias, 0.775, 0.87);
    } else {
        // Body / Canopy band: strictly above Ground/Decal regardless of sub-tile Y position.
        let z_bias = clamp(world_height * 0.002, 0.0, 0.08);
        depth = clamp(0.02 + (1.0 - y_norm) * 0.70 - z_bias + depth_bias, 0.01, 0.77);
    }

    var out: GBufferOut;
    out.albedo = vec4<f32>(linear_rgb, 1.0);
    out.normal_mat = normal_mat;
    out.world_height = world_height;
    out.entity_id = in.page_enc_flags_id.w;
    out.depth = depth;
    return out;
}
