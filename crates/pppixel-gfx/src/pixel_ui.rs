use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use pppixel_core::{PaletteShadingLut, UiRenderCommand};
use wgpu::util::DeviceExt;

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct UiVertex {
    pub pos: [f32; 2],
    pub uv: [f32; 2],
    pub color: [f32; 4],
    pub mode: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct UiUniforms {
    screen_size: [f32; 4],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlexDirection {
    Row,
    Column,
}

#[derive(Debug, Clone, Copy)]
pub struct FlexRect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct FlexItem {
    pub min_main: u32,
    pub grow: f32,
    pub cross_size: Option<u32>,
}

/// Deterministic integer pixel-snapped Flex container layout helper for in-game pixel UI.
pub fn layout_flex(
    container: FlexRect,
    direction: FlexDirection,
    padding: u32,
    gap: u32,
    items: &[FlexItem],
) -> Vec<FlexRect> {
    if items.is_empty() {
        return Vec::new();
    }
    let inner_x = container.x + padding as i32;
    let inner_y = container.y + padding as i32;
    let inner_w = container.w.saturating_sub(padding * 2);
    let inner_h = container.h.saturating_sub(padding * 2);
    let total_gap = gap.saturating_mul(items.len().saturating_sub(1) as u32);
    let (main_avail, cross_avail) = match direction {
        FlexDirection::Row => (inner_w, inner_h),
        FlexDirection::Column => (inner_h, inner_w),
    };

    let fixed_sum: u32 = items.iter().map(|i| i.min_main).sum();
    let free_space = main_avail.saturating_sub(fixed_sum.saturating_add(total_gap));
    let total_grow: f32 = items.iter().map(|i| i.grow.max(0.0)).sum();

    let mut out = Vec::with_capacity(items.len());
    let mut cursor = 0i32;
    for item in items {
        let extra = if total_grow > 1e-4 && item.grow > 0.0 {
            ((free_space as f32) * (item.grow / total_grow)).floor() as u32
        } else {
            0
        };
        let main_len = item.min_main.saturating_add(extra);
        let cross_len = item.cross_size.unwrap_or(cross_avail).min(cross_avail);
        let rect = match direction {
            FlexDirection::Row => FlexRect {
                x: inner_x + cursor,
                y: inner_y,
                w: main_len,
                h: cross_len,
            },
            FlexDirection::Column => FlexRect {
                x: inner_x,
                y: inner_y + cursor,
                w: cross_len,
                h: main_len,
            },
        };
        out.push(rect);
        cursor += (main_len + gap) as i32;
    }
    out
}

#[derive(Debug, Clone, Copy)]
pub struct GlyphRect {
    pub u0: f32,
    pub v0: f32,
    pub u1: f32,
    pub v1: f32,
    pub width: u32,
    pub height: u32,
    pub advance: u32,
}

/// Built-in zero-dependency crisp pixel + CJK bitmap font atlas (`256×256` Rgba8Unorm).
pub struct PixelFontAtlas {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub glyphs: HashMap<char, GlyphRect>,
    pub fallback_glyph: GlyphRect,
}

impl PixelFontAtlas {
    pub fn build_default() -> Self {
        let width = 256u32;
        let height = 256u32;
        let mut rgba = vec![0u8; (width * height * 4) as usize];
        // Reserve texel (0,0) as opaque white
        rgba[0] = 255;
        rgba[1] = 255;
        rgba[2] = 255;
        rgba[3] = 255;

        let mut glyphs = HashMap::new();
        let mut cursor_x = 2u32;
        let mut cursor_y = 2u32;
        let mut row_h = 0u32;

        let mut stamp_bitmap = |ch: char, gw: u32, gh: u32, advance: u32, rows: &[u8]| -> GlyphRect {
            if cursor_x + gw + 2 >= width {
                cursor_x = 2;
                cursor_y += row_h + 2;
                row_h = 0;
            }
            let ox = cursor_x;
            let oy = cursor_y;
            for (ry, &bits) in rows.iter().take(gh as usize).enumerate() {
                for rx in 0..gw {
                    let mask = 1u8 << (gw - 1 - rx);
                    if (bits & mask) != 0 {
                        let off = (((oy + ry as u32) * width + (ox + rx)) * 4) as usize;
                        if off + 4 <= rgba.len() {
                            rgba[off] = 255;
                            rgba[off + 1] = 255;
                            rgba[off + 2] = 255;
                            rgba[off + 3] = 255;
                        }
                    }
                }
            }
            cursor_x += gw + 2;
            row_h = row_h.max(gh);
            let rect = GlyphRect {
                u0: ox as f32 / width as f32,
                v0: oy as f32 / height as f32,
                u1: (ox + gw) as f32 / width as f32,
                v1: (oy + gh) as f32 / height as f32,
                width: gw,
                height: gh,
                advance,
            };
            glyphs.insert(ch, rect);
            rect
        };

        // Stamp ASCII 5x7 pixel font
        for ch in ' '..='~' {
            let rows = ascii_5x7_rows(ch);
            stamp_bitmap(ch, 5, 7, 6, &rows);
        }

        // Stamp built-in CJK 8x8 pixel glyphs for common game HUD labels
        for &(ch, rows) in BUILTIN_CJK_8X8 {
            stamp_bitmap(ch, 8, 8, 9, &rows);
        }

        // Fallback boxed glyph for unknown Unicode/CJK codepoints
        let fallback_glyph = stamp_bitmap(
            '\u{FFFD}',
            7,
            7,
            8,
            &[
                0b1111111,
                0b1000001,
                0b1011101,
                0b1000101,
                0b1001001,
                0b1000001,
                0b1111111,
            ],
        );

        Self {
            width,
            height,
            rgba,
            glyphs,
            fallback_glyph,
        }
    }

    pub fn glyph_for(&self, ch: char) -> GlyphRect {
        if let Some(&rect) = self.glyphs.get(&ch) {
            return rect;
        }
        let upper = ch.to_ascii_uppercase();
        if let Some(&rect) = self.glyphs.get(&upper) {
            return rect;
        }
        self.fallback_glyph
    }

    pub fn measure_text_px(&self, text: &str, scale: u8) -> (u32, u32) {
        let s = (scale.max(1)) as u32;
        let mut max_w = 0u32;
        let mut cur_w = 0u32;
        let mut lines = 1u32;
        for ch in text.chars() {
            if ch == '\n' {
                max_w = max_w.max(cur_w);
                cur_w = 0;
                lines += 1;
            } else {
                cur_w += self.glyph_for(ch).advance * s;
            }
        }
        max_w = max_w.max(cur_w);
        (max_w, lines * 9 * s)
    }
}

fn lut_rgba(lut: &PaletteShadingLut, ramp_id: u8, shade: f32, alpha: f32) -> [f32; 4] {
    let c = lut.sample_srgb(ramp_id, shade);
    [
        c[0] as f32 / 255.0,
        c[1] as f32 / 255.0,
        c[2] as f32 / 255.0,
        alpha,
    ]
}

fn push_ui_rect(out: &mut Vec<UiVertex>, x: f32, y: f32, w: f32, h: f32, color: [f32; 4]) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let uv = [0.0, 0.0];
    let v0 = UiVertex { pos: [x, y], uv, color, mode: 0 };
    let v1 = UiVertex { pos: [x + w, y], uv, color, mode: 0 };
    let v2 = UiVertex { pos: [x + w, y + h], uv, color, mode: 0 };
    let v3 = UiVertex { pos: [x, y + h], uv, color, mode: 0 };
    out.extend_from_slice(&[v0, v1, v2, v0, v2, v3]);
}

fn push_glyph_quad(
    out: &mut Vec<UiVertex>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    g: GlyphRect,
    color: [f32; 4],
) {
    let v0 = UiVertex { pos: [x, y], uv: [g.u0, g.v0], color, mode: 1 };
    let v1 = UiVertex { pos: [x + w, y], uv: [g.u1, g.v0], color, mode: 1 };
    let v2 = UiVertex { pos: [x + w, y + h], uv: [g.u1, g.v1], color, mode: 1 };
    let v3 = UiVertex { pos: [x, y + h], uv: [g.u0, g.v1], color, mode: 1 };
    out.extend_from_slice(&[v0, v1, v2, v0, v2, v3]);
}

/// Emits a crisp pixel 9-Slice panel (outer border, top/left bevel highlight, bottom/right shade, center fill).
pub fn emit_nine_slice_panel(
    out: &mut Vec<UiVertex>,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    ramp_id: u8,
    border_ramp_id: Option<u8>,
    lut: &PaletteShadingLut,
) {
    let fx = x as f32;
    let fy = y as f32;
    let fw = w as f32;
    let fh = h as f32;
    let border_id = border_ramp_id.unwrap_or(ramp_id);
    let border_col = lut_rgba(lut, border_id, 0.12, 0.96);
    let fill_col = lut_rgba(lut, ramp_id, 0.55, 0.92);
    let hi_col = lut_rgba(lut, ramp_id, 0.85, 0.95);
    let lo_col = lut_rgba(lut, ramp_id, 0.25, 0.95);

    if w < 4 || h < 4 {
        push_ui_rect(out, fx, fy, fw, fh, fill_col);
        return;
    }
    // Outer 1px border (clipped 1px corners for classic RPG pixel frame)
    push_ui_rect(out, fx + 1.0, fy, fw - 2.0, 1.0, border_col);
    push_ui_rect(out, fx + 1.0, fy + fh - 1.0, fw - 2.0, 1.0, border_col);
    push_ui_rect(out, fx, fy + 1.0, 1.0, fh - 2.0, border_col);
    push_ui_rect(out, fx + fw - 1.0, fy + 1.0, 1.0, fh - 2.0, border_col);
    // Center fill
    push_ui_rect(out, fx + 1.0, fy + 1.0, fw - 2.0, fh - 2.0, fill_col);
    // Inner 9-slice bevel edges (top/left highlight, bottom/right shadow)
    if w >= 6 && h >= 6 {
        push_ui_rect(out, fx + 2.0, fy + 1.0, fw - 4.0, 1.0, hi_col);
        push_ui_rect(out, fx + 1.0, fy + 2.0, 1.0, fh - 4.0, hi_col);
        push_ui_rect(out, fx + 2.0, fy + fh - 2.0, fw - 4.0, 1.0, lo_col);
        push_ui_rect(out, fx + fw - 2.0, fy + 2.0, 1.0, fh - 4.0, lo_col);
    }
}

/// Tessellates all `UiRenderCommand`s into crisp virtual-pixel vertices locked to `StyleDna`'s Palette LUT.
pub fn build_ui_vertices(
    commands: &[UiRenderCommand],
    lut: &PaletteShadingLut,
    font: &PixelFontAtlas,
    out: &mut Vec<UiVertex>,
) {
    out.clear();
    for cmd in commands {
        match cmd {
            UiRenderCommand::Panel {
                x,
                y,
                w,
                h,
                ramp_id,
                border_ramp_id,
                nine_slice,
            } => {
                if *nine_slice {
                    emit_nine_slice_panel(out, *x, *y, *w, *h, *ramp_id, *border_ramp_id, lut);
                } else {
                    let fill = lut_rgba(lut, *ramp_id, 0.55, 0.92);
                    push_ui_rect(out, *x as f32, *y as f32, *w as f32, *h as f32, fill);
                    if let Some(bid) = border_ramp_id {
                        let b = lut_rgba(lut, *bid, 0.15, 0.98);
                        push_ui_rect(out, *x as f32, *y as f32, *w as f32, 1.0, b);
                        push_ui_rect(out, *x as f32, (*y as f32) + (*h as f32) - 1.0, *w as f32, 1.0, b);
                        push_ui_rect(out, *x as f32, *y as f32, 1.0, *h as f32, b);
                        push_ui_rect(out, (*x as f32) + (*w as f32) - 1.0, *y as f32, 1.0, *h as f32, b);
                    }
                }
            }
            UiRenderCommand::Text {
                x,
                y,
                text,
                ramp_id,
                scale,
            } => {
                let s = (*scale).max(1) as f32;
                let fg = lut_rgba(lut, *ramp_id, 0.85, 1.0);
                let shadow = lut_rgba(lut, *ramp_id, 0.05, 0.85);
                let mut cx = *x as f32;
                let mut cy = *y as f32;
                for ch in text.chars() {
                    if ch == '\n' {
                        cx = *x as f32;
                        cy += 9.0 * s;
                        continue;
                    }
                    let g = font.glyph_for(ch);
                    if ch != ' ' {
                        let gw = g.width as f32 * s;
                        let gh = g.height as f32 * s;
                        // Crisp 1px pixel drop shadow + foreground glyph
                        push_glyph_quad(out, cx + s, cy + s, gw, gh, g, shadow);
                        push_glyph_quad(out, cx, cy, gw, gh, g, fg);
                    }
                    cx += g.advance as f32 * s;
                }
            }
            UiRenderCommand::Bar {
                x,
                y,
                w,
                h,
                fill_ratio,
                fill_ramp_id,
                bg_ramp_id,
            } => {
                let fx = *x as f32;
                let fy = *y as f32;
                let fw = *w as f32;
                let fh = *h as f32;
                let border = lut_rgba(lut, *bg_ramp_id, 0.08, 0.98);
                let bg = lut_rgba(lut, *bg_ramp_id, 0.28, 0.92);
                let fill = lut_rgba(lut, *fill_ramp_id, 0.72, 1.0);
                let hi = lut_rgba(lut, *fill_ramp_id, 0.95, 1.0);
                push_ui_rect(out, fx, fy, fw, fh, border);
                if *w > 2 && *h > 2 {
                    let iw = fw - 2.0;
                    let ih = fh - 2.0;
                    push_ui_rect(out, fx + 1.0, fy + 1.0, iw, ih, bg);
                    let fill_w = (iw * fill_ratio.clamp(0.0, 1.0)).round();
                    if fill_w >= 1.0 {
                        push_ui_rect(out, fx + 1.0, fy + 1.0, fill_w, ih, fill);
                        if ih >= 3.0 {
                            push_ui_rect(out, fx + 1.0, fy + 1.0, fill_w, 1.0, hi);
                        }
                    }
                }
            }
            UiRenderCommand::Icon {
                x,
                y,
                sprite_id,
                frame: _,
                scale,
            } => {
                let sz = (12 * (*scale).max(1) as u32) as f32;
                let ramp_id = ((*sprite_id % 10) as u8).max(1);
                emit_nine_slice_panel(out, *x, *y, sz as u32, sz as u32, ramp_id, Some(1), lut);
            }
        }
    }
}

pub struct PixelUiPass {
    pipeline: wgpu::RenderPipeline,
    bgl: wgpu::BindGroupLayout,
    bind_group: wgpu::BindGroup,
    uniform_buf: wgpu::Buffer,
    _font_tex: wgpu::Texture,
    vbo: wgpu::Buffer,
    vbo_capacity: usize,
    scratch_verts: Vec<UiVertex>,
    pub font: PixelFontAtlas,
}

impl PixelUiPass {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, nearest_sampler: &wgpu::Sampler) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pppixel_ui_shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("pixel_ui.wgsl").into()),
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pixel_ui_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline = create_ui_pipeline(device, &bgl, &shader);
        let uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("pixel_ui_uniforms"),
            contents: bytemuck::bytes_of(&UiUniforms {
                screen_size: [480.0, 270.0, 0.0, 0.0],
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let font = PixelFontAtlas::build_default();
        let font_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("pixel_ui_font_atlas"),
            size: wgpu::Extent3d {
                width: font.width,
                height: font.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &font_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &font.rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(font.width * 4),
                rows_per_image: Some(font.height),
            },
            wgpu::Extent3d {
                width: font.width,
                height: font.height,
                depth_or_array_layers: 1,
            },
        );
        let font_view = font_tex.create_view(&Default::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pixel_ui_bg"),
            layout: &bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&font_view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(nearest_sampler) },
            ],
        });

        let vbo_capacity = 2048usize;
        let vbo = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pixel_ui_vbo"),
            size: (vbo_capacity * std::mem::size_of::<UiVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            pipeline,
            bgl,
            bind_group,
            uniform_buf,
            _font_tex: font_tex,
            vbo,
            vbo_capacity,
            scratch_verts: Vec::with_capacity(vbo_capacity),
            font,
        }
    }

    pub fn reload_shader(&mut self, device: &wgpu::Device, wgsl_src: &str) -> Result<(), String> {
        crate::validate_wgsl_source("pixel_ui.wgsl", wgsl_src)?;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pppixel_ui_shader_reloaded"),
            source: wgpu::ShaderSource::Wgsl(wgsl_src.into()),
        });
        self.pipeline = create_ui_pipeline(device, &self.bgl, &shader);
        Ok(())
    }

    /// Renders Pass 4 Pixel UI onto the virtual color target. Returns `(vertices_drawn, draw_calls)`.
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        color_view: &wgpu::TextureView,
        virtual_w: u32,
        virtual_h: u32,
        commands: &[UiRenderCommand],
        lut: &PaletteShadingLut,
    ) -> (u32, u32) {
        if commands.is_empty() {
            return (0, 0);
        }
        build_ui_vertices(commands, lut, &self.font, &mut self.scratch_verts);
        let count = self.scratch_verts.len();
        if count == 0 {
            return (0, 0);
        }
        if count > self.vbo_capacity {
            self.vbo_capacity = count.next_power_of_two();
            self.vbo = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("pixel_ui_vbo"),
                size: (self.vbo_capacity * std::mem::size_of::<UiVertex>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        queue.write_buffer(
            &self.uniform_buf,
            0,
            bytemuck::bytes_of(&UiUniforms {
                screen_size: [virtual_w as f32, virtual_h as f32, 0.0, 0.0],
            }),
        );
        queue.write_buffer(&self.vbo, 0, bytemuck::cast_slice(&self.scratch_verts));

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("pass4_pixel_ui"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_vertex_buffer(0, self.vbo.slice(..));
        pass.draw(0..count as u32, 0..1);
        (count as u32, 1)
    }
}

fn create_ui_pipeline(
    device: &wgpu::Device,
    bgl: &wgpu::BindGroupLayout,
    shader: &wgpu::ShaderModule,
) -> wgpu::RenderPipeline {
    let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("pixel_ui_pl"),
        bind_group_layouts: &[bgl],
        push_constant_ranges: &[],
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("pass4_pixel_ui_pipeline"),
        layout: Some(&pl),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_ui"),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<UiVertex>() as wgpu::BufferAddress,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![
                    0 => Float32x2,
                    1 => Float32x2,
                    2 => Float32x4,
                    3 => Uint32
                ],
            }],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_ui"),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba8Unorm,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            front_face: wgpu::FrontFace::Ccw,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: Default::default(),
        multiview: None,
        cache: None,
    })
}

const BUILTIN_CJK_8X8: &[(char, [u8; 8])] = &[
    ('血', [0x10, 0x7E, 0x42, 0x5A, 0x5A, 0x5A, 0xFF, 0x00]),
    ('蓝', [0x24, 0xFF, 0x00, 0x7E, 0x5A, 0x7E, 0xFF, 0x00]),
    ('力', [0x10, 0x10, 0xFE, 0x12, 0x22, 0x44, 0x8C, 0x00]),
    ('防', [0xE8, 0xA8, 0xCF, 0xA4, 0xEC, 0xA4, 0x8C, 0x00]),
    ('金', [0x18, 0x24, 0x7E, 0x18, 0x7E, 0x5A, 0xFF, 0x00]),
    ('币', [0x3C, 0x10, 0xFE, 0x92, 0x92, 0x96, 0x10, 0x00]),
    ('分', [0x24, 0x42, 0x81, 0x7E, 0x22, 0x42, 0x8C, 0x00]),
    ('级', [0x4E, 0x8A, 0xCE, 0x4A, 0x96, 0xAA, 0xC1, 0x00]),
    ('生', [0x48, 0x7E, 0x88, 0x7E, 0x08, 0x08, 0xFF, 0x00]),
    ('命', [0x18, 0x24, 0x7E, 0x00, 0xEE, 0xAA, 0xE2, 0x00]),
    ('开', [0x00, 0x7E, 0x24, 0xFF, 0x24, 0x44, 0x84, 0x00]),
    ('始', [0x48, 0xE8, 0x5C, 0xA4, 0x5E, 0xAA, 0x4E, 0x00]),
    ('胜', [0xE8, 0xAE, 0xE8, 0xAE, 0xE8, 0xA8, 0xAF, 0x00]),
    ('利', [0x72, 0x22, 0xFA, 0x2A, 0x5A, 0xAA, 0x26, 0x00]),
    ('暂', [0x7E, 0x52, 0x7E, 0x00, 0x7E, 0x42, 0x7E, 0x00]),
    ('停', [0x48, 0xDF, 0x40, 0xDF, 0x4A, 0x5F, 0x44, 0x00]),
];

fn ascii_5x7_rows(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        ' ' => [0, 0, 0, 0, 0, 0, 0],
        '0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        '2' => [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111],
        '3' => [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110],
        '4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        '5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        '6' => [0b01110, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b01110],
        '7' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
        '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        '9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
        'A' => [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'B' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110],
        'C' => [0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110],
        'D' => [0b11100, 0b10010, 0b10001, 0b10001, 0b10001, 0b10010, 0b11100],
        'E' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111],
        'F' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000],
        'G' => [0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01110],
        'H' => [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'I' => [0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        'J' => [0b00111, 0b00010, 0b00010, 0b00010, 0b10010, 0b10010, 0b01100],
        'K' => [0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001],
        'L' => [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111],
        'M' => [0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001],
        'N' => [0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001],
        'O' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'P' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000],
        'Q' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101],
        'R' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001],
        'S' => [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110],
        'T' => [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100],
        'U' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'V' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100],
        'W' => [0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001],
        'X' => [0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001],
        'Y' => [0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100],
        'Z' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111],
        ':' => [0b00000, 0b00100, 0b00100, 0b00000, 0b00100, 0b00100, 0b00000],
        '.' => [0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b01100, 0b01100],
        ',' => [0b00000, 0b00000, 0b00000, 0b00000, 0b00100, 0b00100, 0b01000],
        '-' => [0b00000, 0b00000, 0b00000, 0b11111, 0b00000, 0b00000, 0b00000],
        '+' => [0b00000, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0b00000],
        '/' => [0b00001, 0b00010, 0b00010, 0b00100, 0b01000, 0b01000, 0b10000],
        '!' => [0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00000, 0b00100],
        '?' => [0b01110, 0b10001, 0b00010, 0b00100, 0b00100, 0b00000, 0b00100],
        '%' => [0b11001, 0b11010, 0b00010, 0b00100, 0b01000, 0b01011, 0b10011],
        '(' => [0b00010, 0b00100, 0b01000, 0b01000, 0b01000, 0b00100, 0b00010],
        ')' => [0b01000, 0b00100, 0b00010, 0b00010, 0b00010, 0b00100, 0b01000],
        '[' => [0b01110, 0b01000, 0b01000, 0b01000, 0b01000, 0b01000, 0b01110],
        ']' => [0b01110, 0b00010, 0b00010, 0b00010, 0b00010, 0b00010, 0b01110],
        '_' => [0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b11111],
        _ => [0b11111, 0b10001, 0b10101, 0b10001, 0b10101, 0b10001, 0b11111],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pppixel_core::StyleDna;

    #[test]
    fn pixel_ui_flex_layout_and_cjk_tessellation_work() {
        let rects = layout_flex(
            FlexRect { x: 8, y: 8, w: 120, h: 32 },
            FlexDirection::Row,
            4,
            4,
            &[
                FlexItem { min_main: 20, grow: 0.0, cross_size: None },
                FlexItem { min_main: 20, grow: 1.0, cross_size: Some(16) },
            ],
        );
        assert_eq!(rects.len(), 2);
        assert_eq!(rects[0].x, 12);
        assert_eq!(rects[0].w, 20);
        assert_eq!(rects[1].x, 36);
        assert_eq!(rects[1].w, 88);
        assert_eq!(rects[1].h, 16);

        let lut = StyleDna::default().palette.build_shading_lut().unwrap();
        let font = PixelFontAtlas::build_default();
        let cmds = vec![
            UiRenderCommand::Panel {
                x: 4,
                y: 4,
                w: 96,
                h: 28,
                ramp_id: 2,
                border_ramp_id: Some(1),
                nine_slice: true,
            },
            UiRenderCommand::Text {
                x: 10,
                y: 8,
                text: "HP 100 生命".to_string(),
                ramp_id: 4,
                scale: 1,
            },
            UiRenderCommand::Bar {
                x: 10,
                y: 20,
                w: 80,
                h: 6,
                fill_ratio: 0.75,
                fill_ramp_id: 3,
                bg_ramp_id: 1,
            },
        ];
        let mut verts = Vec::new();
        build_ui_vertices(&cmds, &lut, &font, &mut verts);
        assert!(verts.len() > 60);
        assert!(font.glyphs.contains_key(&'生'));
        assert!(font.glyphs.contains_key(&'命'));
    }
}
