struct UiUniforms {
    window_size: vec4<f32>, // x = width, y = height
};

@group(0) @binding(0) var<uniform> u_ui: UiUniforms;
@group(0) @binding(1) var tex_font: texture_2d<f32>;
@group(0) @binding(2) var samp_nearest: sampler;
@group(0) @binding(3) var tex_icons: texture_2d<f32>;

struct UiVertexIn {
    @location(0) pos_px: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) mode: u32, // 0 = solid rect, 1 = R8 glyph mask, 2 = RGBA icon sprite
};

struct UiVertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) @interpolate(flat) mode: u32,
};

@vertex
fn vs_ui(in: UiVertexIn) -> UiVertexOut {
    let w = max(u_ui.window_size.x, 1.0);
    let h = max(u_ui.window_size.y, 1.0);
    let ndc_x = (in.pos_px.x / w) * 2.0 - 1.0;
    let ndc_y = 1.0 - (in.pos_px.y / h) * 2.0;

    var out: UiVertexOut;
    out.clip_pos = vec4<f32>(ndc_x, ndc_y, 0.0, 1.0);
    out.uv = in.uv;
    out.color = in.color;
    out.mode = in.mode;
    return out;
}

@fragment
fn fs_ui(in: UiVertexOut) -> @location(0) vec4<f32> {
    // Use textureSampleLevel (explicit LOD 0) so fragment sampling stays valid under uniform-control-flow rules.
    if (in.mode == 1u) {
        let cov = textureSampleLevel(tex_font, samp_nearest, in.uv, 0.0).r;
        if (cov < 0.2) {
            discard;
        }
        return vec4<f32>(in.color.rgb, in.color.a * cov);
    }
    if (in.mode == 2u) {
        let icon = textureSampleLevel(tex_icons, samp_nearest, in.uv, 0.0);
        if (icon.a < 0.05) {
            discard;
        }
        return vec4<f32>(icon.rgb * in.color.rgb, icon.a * in.color.a);
    }
    return in.color;
}
