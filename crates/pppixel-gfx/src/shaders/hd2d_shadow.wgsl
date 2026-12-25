struct ShadowUniforms {
    light_view_proj: mat4x4<f32>,
    cam_right_pad: vec4<f32>,
    billboard_up_pad: vec4<f32>,
};

struct SwatchEntryGpu {
    albedo_packed: u32,
    pbr_packed: u32,
    spec_packed: u32,
    flags: u32,
};

@group(0) @binding(0) var<uniform> u_shadow: ShadowUniforms;

@group(1) @binding(0) var tex_indexed: texture_2d_array<u32>;
@group(1) @binding(1) var tex_direct: texture_2d_array<f32>;
@group(1) @binding(2) var tex_normal_mat: texture_2d_array<f32>;
@group(1) @binding(3) var tex_height: texture_2d_array<f32>;
@group(1) @binding(4) var<storage, read> swatches: array<SwatchEntryGpu>;
@group(1) @binding(5) var<uniform> group_overrides: array<vec4<f32>, 16>;

struct MeshShadowIn {
    @location(0) pos: vec3<f32>,
};

@vertex
fn vs_mesh_shadow(in: MeshShadowIn) -> @builtin(position) vec4<f32> {
    return u_shadow.light_view_proj * vec4<f32>(in.pos, 1.0);
}

struct BillboardInst {
    @location(0) world_base_size: vec4<f32>, // xyz = base pos (x, z, y), w = width
    @location(1) height_flip_flags: vec4<f32>, // x = height, y = flip_x (0/1), z = hit_flash, w = pad
    @location(2) atlas_rect: vec4<u32>,       // x, y, w, h
    @location(3) page_enc_id: vec4<u32>,      // x = color_layer, y = common_layer, z = flags, w = entity_id
};

struct BillboardShadowOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) atlas_rect: vec4<u32>,
    @location(2) @interpolate(flat) page_enc: vec3<u32>,
};

@vertex
fn vs_billboard_shadow(
    @builtin(vertex_index) vid: u32,
    inst: BillboardInst,
) -> BillboardShadowOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-0.5, 0.0),
        vec2<f32>(0.5, 0.0),
        vec2<f32>(0.5, 1.0),
        vec2<f32>(-0.5, 0.0),
        vec2<f32>(0.5, 1.0),
        vec2<f32>(-0.5, 1.0),
    );
    let c = corners[vid];
    let w_pos = inst.world_base_size.xyz
        + u_shadow.cam_right_pad.xyz * (c.x * inst.world_base_size.w)
        + u_shadow.billboard_up_pad.xyz * (c.y * inst.height_flip_flags.x);

    var u = c.x + 0.5;
    if (inst.height_flip_flags.y > 0.5) {
        u = 1.0 - u;
    }
    let v = 1.0 - c.y;

    var out: BillboardShadowOut;
    out.clip_pos = u_shadow.light_view_proj * vec4<f32>(w_pos, 1.0);
    out.uv = vec2<f32>(u, v);
    out.atlas_rect = inst.atlas_rect;
    out.page_enc = inst.page_enc_id.xyz;
    return out;
}

@fragment
fn fs_billboard_shadow(in: BillboardShadowOut) {
    let aw = max(in.atlas_rect.z, 1u);
    let ah = max(in.atlas_rect.w, 1u);
    let lx = min(u32(clamp(in.uv.x, 0.0, 0.9999) * f32(aw)), aw - 1u);
    let ly = min(u32(clamp(in.uv.y, 0.0, 0.9999) * f32(ah)), ah - 1u);
    let texel = vec2<i32>(i32(in.atlas_rect.x + lx), i32(in.atlas_rect.y + ly));
    let color_layer = i32(in.page_enc.x);
    let is_direct = (in.page_enc.z & 1u) != 0u;
    var alpha = 0.0;
    if (is_direct) {
        alpha = textureLoad(tex_direct, texel, color_layer, 0).a;
    } else {
        let idx = textureLoad(tex_indexed, texel, color_layer, 0).x;
        if (idx > 0u) {
            let packed = swatches[idx].albedo_packed;
            alpha = f32((packed >> 24u) & 255u) / 255.0;
        }
    }
    if (alpha < 0.5) {
        discard;
    }
}
