struct UiUniforms {
    screen_size: vec4<f32>, // x = virtual_w, y = virtual_h, z = 0, w = 0
};

@group(0) @binding(0)
var<uniform> ui: UiUniforms;
@group(0) @binding(1)
var font_atlas: texture_2d<f32>;
@group(0) @binding(2)
var font_sampler: sampler;

struct UiVsIn {
    @location(0) pos: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) mode: u32, // 0 = solid/9-slice, 1 = glyph alpha mask
};

struct UiVsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) @interpolate(flat) mode: u32,
};

@vertex
fn vs_ui(input: UiVsIn) -> UiVsOut {
    let vw = max(ui.screen_size.x, 1.0);
    let vh = max(ui.screen_size.y, 1.0);
    let ndc_x = (input.pos.x / vw) * 2.0 - 1.0;
    let ndc_y = 1.0 - (input.pos.y / vh) * 2.0;
    var out: UiVsOut;
    out.clip_pos = vec4<f32>(ndc_x, ndc_y, 0.0, 1.0);
    out.uv = input.uv;
    out.color = input.color;
    out.mode = input.mode;
    return out;
}

@fragment
fn fs_ui(input: UiVsOut) -> @location(0) vec4<f32> {
    if (input.mode == 0u) {
        return input.color;
    }
    let mask = textureSampleLevel(font_atlas, font_sampler, input.uv, 0.0).a;
    if (mask < 0.5) {
        discard;
    }
    return vec4<f32>(input.color.rgb, input.color.a * mask);
}
