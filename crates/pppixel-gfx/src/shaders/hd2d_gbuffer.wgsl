struct Camera3DUniforms {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    cam_right: vec4<f32>,
    billboard_up: vec4<f32>,
    cam_forward: vec4<f32>,
};

struct SwatchEntryGpu {
    albedo_packed: u32,
    pbr_packed: u32,
    spec_packed: u32,
    flags: u32,
};

@group(0) @binding(0) var<uniform> u_cam: Camera3DUniforms;

// Bind group 1 for 3D meshes
@group(1) @binding(0) var tex_mat_albedo: texture_2d_array<f32>;
@group(1) @binding(1) var tex_mat_aux: texture_2d_array<f32>;
@group(1) @binding(2) var samp_nearest: sampler;

// Bind group 2 for 2D sprite billboards (reuses GpuAtlasManager bind_group_layout)
@group(2) @binding(0) var tex_indexed: texture_2d_array<u32>;
@group(2) @binding(1) var tex_direct: texture_2d_array<f32>;
@group(2) @binding(2) var tex_normal_mat: texture_2d_array<f32>;
@group(2) @binding(3) var tex_height: texture_2d_array<f32>;
@group(2) @binding(4) var<storage, read> swatches: array<SwatchEntryGpu>;
@group(2) @binding(5) var<uniform> group_overrides: array<vec4<f32>, 16>;

struct GBufferOut {
    @location(0) albedo: vec4<f32>,
    @location(1) normal_mat: vec4<f32>,
    @location(2) world_height: f32,
    @location(3) entity_id: u32,
};

fn encode_oct_normal(n_in: vec3<f32>) -> vec2<f32> {
    let n = normalize(n_in);
    let inv_l1 = 1.0 / max(abs(n.x) + abs(n.y) + abs(n.z), 1e-6);
    var oct = n.xy * inv_l1;
    if (n.z < 0.0) {
        let sx = select(-1.0, 1.0, oct.x >= 0.0);
        let sy = select(-1.0, 1.0, oct.y >= 0.0);
        oct = vec2<f32>((1.0 - abs(oct.y)) * sx, (1.0 - abs(oct.x)) * sy);
    }
    return clamp(oct * 0.5 + vec2<f32>(0.5), vec2<f32>(0.0), vec2<f32>(1.0));
}

fn srgb_u8_to_linear(v: u32) -> f32 {
    let s = f32(v & 255u) / 255.0;
    return select(pow((s + 0.055) / 1.055, 2.4), s / 12.92, s <= 0.04045);
}

struct MeshVertIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color_ao: vec4<f32>,
    @location(4) entity_mat: vec2<u32>,
};

struct MeshVertOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color_ao: vec4<f32>,
    @location(4) @interpolate(flat) entity_mat: vec2<u32>,
};

@vertex
fn vs_mesh(in: MeshVertIn) -> MeshVertOut {
    var out: MeshVertOut;
    out.clip_pos = u_cam.view_proj * vec4<f32>(in.pos, 1.0);
    out.world_pos = in.pos;
    out.world_normal = normalize(in.normal);
    out.uv = in.uv;
    out.color_ao = in.color_ao;
    out.entity_mat = in.entity_mat;
    return out;
}

@fragment
fn fs_mesh(in: MeshVertOut) -> GBufferOut {
    let mat_id = in.entity_mat.y & 255u;
    let tex_layer_u = (in.entity_mat.y >> 8u) & 255u;
    let safe_layer = i32(min(tex_layer_u, 21u));
    let tex_col = textureSample(tex_mat_albedo, samp_nearest, in.uv, safe_layer);
    let tex_aux = textureSample(tex_mat_aux, samp_nearest, in.uv, safe_layer);

    let n = normalize(in.world_normal);
    var perturbed_n = n;
    var albedo = clamp(in.color_ao.rgb, vec3<f32>(0.0), vec3<f32>(2.0));
    var emissive = clamp(in.color_ao.a, 0.0, 1.0);

    if (tex_layer_u != 255u) {
        // Tangent-space micro-normal perturbation for crisp pixel-art masonry/wood/shingle relief
        let ref_up = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(0.0, 0.0, 1.0), abs(n.y) > 0.92);
        let t = normalize(cross(ref_up, n));
        let b = cross(n, t);
        let micro = (tex_aux.rg * 2.0 - vec2<f32>(1.0)) * 0.32;
        perturbed_n = normalize(n + t * micro.x + b * micro.y);
        albedo = clamp(tex_col.rgb * in.color_ao.rgb, vec3<f32>(0.0), vec3<f32>(2.0));
        emissive = clamp(max(tex_aux.a, in.color_ao.a * tex_aux.a + max(in.color_ao.a - 0.5, 0.0) * 0.45), 0.0, 1.0);
    }

    var out: GBufferOut;
    out.albedo = vec4<f32>(albedo, 1.0);
    out.normal_mat = vec4<f32>(encode_oct_normal(perturbed_n), f32(mat_id) / 255.0, emissive);
    out.world_height = in.world_pos.y;
    out.entity_id = in.entity_mat.x;
    return out;
}

struct BillboardInst {
    @location(0) world_base_size: vec4<f32>,
    @location(1) height_flip_flags: vec4<f32>,
    @location(2) atlas_rect: vec4<u32>,
    @location(3) page_enc_id: vec4<u32>,
};

struct BillboardVertOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) @interpolate(flat) atlas_rect: vec4<u32>,
    @location(3) @interpolate(flat) page_enc_id: vec4<u32>,
    @location(4) @interpolate(flat) hit_flash: f32,
};

@vertex
fn vs_billboard(
    @builtin(vertex_index) vid: u32,
    inst: BillboardInst,
) -> BillboardVertOut {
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
        + u_cam.cam_right.xyz * (c.x * inst.world_base_size.w)
        + u_cam.billboard_up.xyz * (c.y * inst.height_flip_flags.x);

    var u = c.x + 0.5;
    if (inst.height_flip_flags.y > 0.5) {
        u = 1.0 - u;
    }
    let v = 1.0 - c.y;

    var out: BillboardVertOut;
    out.clip_pos = u_cam.view_proj * vec4<f32>(w_pos, 1.0);
    out.world_pos = w_pos;
    out.uv = vec2<f32>(u, v);
    out.atlas_rect = inst.atlas_rect;
    out.page_enc_id = inst.page_enc_id;
    out.hit_flash = inst.height_flip_flags.z;
    return out;
}

@fragment
fn fs_billboard(in: BillboardVertOut) -> GBufferOut {
    let aw = max(in.atlas_rect.z, 1u);
    let ah = max(in.atlas_rect.w, 1u);
    let lx = min(u32(clamp(in.uv.x, 0.0, 0.9999) * f32(aw)), aw - 1u);
    let ly = min(u32(clamp(in.uv.y, 0.0, 0.9999) * f32(ah)), ah - 1u);
    let texel = vec2<i32>(i32(in.atlas_rect.x + lx), i32(in.atlas_rect.y + ly));
    let color_layer = i32(in.page_enc_id.x);
    let common_layer = i32(in.page_enc_id.y);
    let is_direct = (in.page_enc_id.z & 1u) != 0u;

    var col = vec3<f32>(0.0);
    var alpha = 0.0;
    var emissive = 0.0;
    var mat_id = 0.0;

    if (is_direct) {
        let s = textureLoad(tex_direct, texel, color_layer, 0);
        col = s.rgb;
        alpha = s.a;
    } else {
        let idx = textureLoad(tex_indexed, texel, color_layer, 0).x;
        if (idx > 0u) {
            let sw = swatches[idx];
            let p = sw.albedo_packed;
            col = vec3<f32>(
                srgb_u8_to_linear(p),
                srgb_u8_to_linear(p >> 8u),
                srgb_u8_to_linear(p >> 16u),
            );
            alpha = f32((p >> 24u) & 255u) / 255.0;
            let grp = (sw.pbr_packed >> 24u) & 15u;
            let ov = group_overrides[grp];
            if (ov.w > 0.5) {
                col *= ov.rgb;
            }
            emissive = f32((sw.pbr_packed >> 16u) & 255u) / 255.0;
        }
    }

    if (alpha < 0.5) {
        discard;
    }

    let nm = textureLoad(tex_normal_mat, texel, common_layer, 0);
    mat_id = nm.z;
    emissive = max(emissive, nm.w);

    if (in.hit_flash > 0.5) {
        col = mix(col, vec3<f32>(1.0, 0.92, 0.78), 0.72);
        emissive = max(emissive, 0.65);
    }

    // Crisp HD-2D sprite normal: angled slightly upward & toward camera so sprites catch 3D sun + lantern light cleanly
    let local_nx = (nm.x * 2.0 - 1.0) * 0.45;
    let local_ny = (nm.y * 2.0 - 1.0) * 0.35 + 0.38;
    let world_n = normalize(
        u_cam.cam_right.xyz * local_nx
        + vec3<f32>(0.0, 1.0, 0.0) * local_ny
        - u_cam.cam_forward.xyz * 0.82
    );

    var out: GBufferOut;
    out.albedo = vec4<f32>(col, 1.0);
    out.normal_mat = vec4<f32>(encode_oct_normal(world_n), mat_id, emissive);
    out.world_height = in.world_pos.y;
    out.entity_id = in.page_enc_id.w;
    return out;
}
