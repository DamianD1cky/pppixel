struct PresentUniforms {
    // x = rect_x, y = rect_y, z = rect_w, w = rect_h (in physical window pixels)
    present_rect: vec4<f32>,
    // x = scale (integer), y = offset_x_phys, z = offset_y_phys, w = debug_mode
    scale_offset_mode: vec4<f32>,
    // x = filter_mode (0 = Nearest, 1 = SharpSubpixelSeam), yzw = reserved
    filter_params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u_present: PresentUniforms;
@group(1) @binding(0) var tex_stage_final: texture_2d<f32>;
@group(1) @binding(1) var tex_albedo: texture_2d<f32>;
@group(1) @binding(2) var tex_normal_mat: texture_2d<f32>;
@group(1) @binding(3) var tex_world_height: texture_2d<f32>;
@group(1) @binding(4) var tex_entity_id: texture_2d<u32>;
@group(1) @binding(5) var tex_lit_color: texture_2d<f32>;

fn hash_id_color(id: u32) -> vec3<f32> {
    if (id == 0u) {
        return vec3<f32>(0.04, 0.05, 0.07);
    }
    let h1 = ((id * 2654435761u) >> 16u) & 255u;
    let h2 = ((id * 2246822519u) >> 16u) & 255u;
    let h3 = ((id * 3266489917u) >> 16u) & 255u;
    return vec3<f32>(
        0.25 + 0.75 * (f32(h1) / 255.0),
        0.25 + 0.75 * (f32(h2) / 255.0),
        0.25 + 0.75 * (f32(h3) / 255.0),
    );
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
fn fs_present(@builtin(position) clip_pos: vec4<f32>) -> @location(0) vec4<f32> {
    let px = floor(clip_pos.xy);
    let rx = u_present.present_rect.x;
    let ry = u_present.present_rect.y;
    let rw = u_present.present_rect.z;
    let rh = u_present.present_rect.w;

    if (px.x < rx || px.y < ry || px.x >= rx + rw || px.y >= ry + rh) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }

    let scale = max(u_present.scale_offset_mode.x, 1.0);
    let off_x = u_present.scale_offset_mode.y;
    let off_y = u_present.scale_offset_mode.z;
    let mode = u32(round(u_present.scale_offset_mode.w));
    let filter_mode = u32(round(u_present.filter_params.x));

    // Exact SubpixelPresent inverse mapping into the (W_vis + 2) x (H_vis + 2) overscan stage.
    let stage_x = floor((px.x - rx - off_x) / scale) + 1.0;
    let stage_y = floor((px.y - ry - off_y) / scale) + 1.0;
    let dims = vec2<i32>(textureDimensions(tex_stage_final, 0));
    let sp = clamp(vec2<i32>(i32(stage_x), i32(stage_y)), vec2<i32>(0), dims - vec2<i32>(1));

    if (mode == 0u) {
        if (filter_mode == 1u && scale > 1.001) {
            // Sharp 1-physical-pixel seam blend: 100% crisp nearest inside texels, smooth subpixel glide across seams.
            let pos = (clip_pos.xy - vec2<f32>(rx + off_x, ry + off_y)) / scale + vec2<f32>(1.0);
            let seam = floor(pos + vec2<f32>(0.5));
            let t = clamp((pos - seam) * scale, vec2<f32>(-0.5), vec2<f32>(0.5)) + vec2<f32>(0.5);
            let max_c = dims - vec2<i32>(1);
            let i1 = clamp(vec2<i32>(seam), vec2<i32>(0), max_c);
            let i0 = clamp(i1 - vec2<i32>(1), vec2<i32>(0), max_c);
            let c00 = textureLoad(tex_stage_final, vec2<i32>(i0.x, i0.y), 0);
            let c10 = textureLoad(tex_stage_final, vec2<i32>(i1.x, i0.y), 0);
            let c01 = textureLoad(tex_stage_final, vec2<i32>(i0.x, i1.y), 0);
            let c11 = textureLoad(tex_stage_final, vec2<i32>(i1.x, i1.y), 0);
            return mix(mix(c00, c10, t.x), mix(c01, c11, t.x), t.y);
        }
        return textureLoad(tex_stage_final, sp, 0);
    } else if (mode == 1u) {
        return textureLoad(tex_albedo, sp, 0);
    } else if (mode == 2u) {
        let nm = textureLoad(tex_normal_mat, sp, 0);
        return vec4<f32>(nm.x, nm.y, 0.78, 1.0);
    } else if (mode == 3u) {
        let h = clamp(textureLoad(tex_world_height, sp, 0).x / 6.0, 0.0, 1.0);
        return vec4<f32>(h, h, h, 1.0);
    } else if (mode == 4u) {
        let packed = textureLoad(tex_entity_id, sp, 0).x;
        let layer = (packed >> 24u) & 127u;
        if (layer == 2u) {
            return vec4<f32>(0.96, 0.45, 0.12, 1.0);
        } else if (layer == 1u) {
            return vec4<f32>(0.18, 0.62, 0.90, 1.0);
        }
        return vec4<f32>(0.10, 0.12, 0.16, 1.0);
    } else if (mode == 5u) {
        let packed = textureLoad(tex_entity_id, sp, 0).x;
        return vec4<f32>(hash_id_color(packed & 0x00FFFFFFu), 1.0);
    } else {
        let lit = textureLoad(tex_lit_color, sp, 0).rgb;
        return vec4<f32>(clamp(lit / (lit + vec3<f32>(1.0)), vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
    }
}
