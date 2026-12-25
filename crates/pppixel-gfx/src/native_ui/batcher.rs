use bytemuck::{Pod, Zeroable};

use super::font_atlas::FontAtlas;
use super::layout::{
    ComputedUiElement, NineSliceStyle, PhysicalRect, RichTextSpan, UiPresentationState,
    UiWidgetKind,
};

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct UiUniforms {
    window_size: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct UiVertex {
    pub pos_px: [f32; 2],
    pub uv: [f32; 2],
    pub color: [f32; 4],
    pub mode: u32,
    pub _pad: u32,
}

impl UiVertex {
    fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRS: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
            0 => Float32x2,
            1 => Float32x2,
            2 => Float32x4,
            3 => Uint32,
        ];
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &ATTRS,
        }
    }
}

pub struct UiBatcher {
    pipeline: wgpu::RenderPipeline,
    bgl: wgpu::BindGroupLayout,
    uniform_buf: wgpu::Buffer,
    sampler: wgpu::Sampler,
    _default_icon_tex: wgpu::Texture,
    default_icon_view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
    vertex_buf: wgpu::Buffer,
    vertex_cap: usize,
    vertices: Vec<UiVertex>,
    draw_runs: Vec<(Option<PhysicalRect>, std::ops::Range<u32>)>,
}

impl UiBatcher {
    pub fn new(
        device: &wgpu::Device,
        target_format: wgpu::TextureFormat,
        font_view: &wgpu::TextureView,
    ) -> Self {
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("native_ui.bgl"),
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
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });

        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("native_ui.uniforms"),
            size: std::mem::size_of::<UiUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("native_ui.font_nearest"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let default_icon_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("native_ui.default_icon_tex"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let default_icon_view = default_icon_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("native_ui.bg"),
            layout: &bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(font_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&default_icon_view),
                },
            ],
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("native_ui/ui_native.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("ui_native.wgsl").into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("native_ui.layout"),
            bind_group_layouts: &[&bgl],
            push_constant_ranges: &[],
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("native_ui.pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_ui"),
                buffers: &[UiVertex::layout()],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_ui"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let initial_cap = 2048usize;
        let vertex_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("native_ui.vertices"),
            size: (initial_cap * std::mem::size_of::<UiVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            pipeline,
            bgl,
            uniform_buf,
            sampler,
            _default_icon_tex: default_icon_tex,
            default_icon_view,
            bind_group,
            vertex_buf,
            vertex_cap: initial_cap,
            vertices: Vec::with_capacity(initial_cap),
            draw_runs: Vec::new(),
        }
    }

    pub fn rebind_textures(
        &mut self,
        device: &wgpu::Device,
        font_view: &wgpu::TextureView,
        icon_view: Option<&wgpu::TextureView>,
    ) {
        let icons = icon_view.unwrap_or(&self.default_icon_view);
        self.bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("native_ui.bg"),
            layout: &self.bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(font_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(icons),
                },
            ],
        });
    }

    pub fn build_elements(
        &mut self,
        queue: &wgpu::Queue,
        elements: &[ComputedUiElement],
        presentation: &UiPresentationState,
        fonts: &mut FontAtlas,
    ) {
        self.vertices.clear();
        self.draw_runs.clear();

        // Pre-warm all glyphs required this frame BEFORE emitting any vertices so LRU compaction
        // can never invalidate atlas UVs already recorded into `self.vertices`.
        let mut frame_glyphs: Vec<(char, u16)> = Vec::new();
        for el in elements {
            match &el.kind {
                UiWidgetKind::Label {
                    text, font_size, ..
                } => {
                    frame_glyphs.extend(text.chars().map(|ch| (ch, *font_size)));
                }
                UiWidgetKind::RichText {
                    spans, font_size, ..
                } => {
                    for span in spans {
                        frame_glyphs.extend(span.text.chars().map(|ch| (ch, *font_size)));
                    }
                }
                UiWidgetKind::Button {
                    label, font_size, ..
                } => {
                    frame_glyphs.extend(label.chars().map(|ch| (ch, *font_size)));
                }
                _ => {}
            }
        }
        fonts.prepare_glyphs(queue, &frame_glyphs);

        for el in elements {
            let v_start = self.vertices.len() as u32;
            match &el.kind {
                UiWidgetKind::Container => {}
                UiWidgetKind::NineSlicePanel(style) => {
                    self.push_nine_slice(el.rect, style, None);
                }
                UiWidgetKind::Label {
                    text,
                    font_size,
                    color,
                    shadow,
                } => {
                    self.push_wrapped_text(
                        fonts,
                        el.rect,
                        text,
                        *font_size,
                        *color,
                        *shadow,
                    );
                }
                UiWidgetKind::RichText {
                    spans,
                    font_size,
                    shadow,
                } => {
                    self.push_rich_text(fonts, el.rect, spans, *font_size, *shadow);
                }
                UiWidgetKind::ProgressBar {
                    fraction,
                    fill_color,
                    bg_color,
                    border_color,
                } => {
                    self.push_border_frame(el.rect, 2, *border_color);
                    if el.rect.width > 4 && el.rect.height > 4 {
                        let inner = PhysicalRect {
                            x: el.rect.x + 2,
                            y: el.rect.y + 2,
                            width: el.rect.width - 4,
                            height: el.rect.height - 4,
                        };
                        self.push_solid_rect(inner, *bg_color);
                        let fw = ((inner.width as f32) * fraction.clamp(0.0, 1.0)).round() as u32;
                        if fw > 0 {
                            self.push_solid_rect(
                                PhysicalRect {
                                    width: fw,
                                    ..inner
                                },
                                *fill_color,
                            );
                        }
                    }
                }
                UiWidgetKind::Button {
                    label,
                    font_size,
                    style,
                    focused_border,
                    ..
                } => {
                    let is_focused = presentation.focused_id.as_deref() == Some(el.id.as_str())
                        || presentation.hovered_id.as_deref() == Some(el.id.as_str());
                    let override_border = if is_focused {
                        Some(*focused_border)
                    } else {
                        None
                    };
                    self.push_nine_slice(el.rect, style, override_border);
                    let pad = el.padding_px.max(0) as u32;
                    let inner = PhysicalRect {
                        x: el.rect.x + el.padding_px + 4,
                        y: el.rect.y + el.padding_px,
                        width: el.rect.width.saturating_sub(pad * 2 + 8),
                        height: el.rect.height.saturating_sub(pad * 2),
                    };
                    self.push_wrapped_text(
                        fonts,
                        inner,
                        label,
                        *font_size,
                        [245, 240, 224, 255],
                        true,
                    );
                }
                UiWidgetKind::Icon {
                    uv_min,
                    uv_max,
                    tint,
                } => {
                    self.push_icon_quad(el.rect, *uv_min, *uv_max, *tint);
                }
            }
            let v_end = self.vertices.len() as u32;
            if v_end > v_start {
                if let Some((last_clip, last_range)) = self.draw_runs.last_mut() {
                    if *last_clip == el.clip_rect && last_range.end == v_start {
                        last_range.end = v_end;
                        continue;
                    }
                }
                self.draw_runs.push((el.clip_rect, v_start..v_end));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target_view: &wgpu::TextureView,
        window_width: u32,
        window_height: u32,
        clear_transparent: bool,
    ) -> u32 {
        let uniforms = UiUniforms {
            window_size: [window_width as f32, window_height as f32, 0.0, 0.0],
        };
        queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&uniforms));

        if self.vertices.len() > self.vertex_cap {
            let new_cap = self.vertices.len().next_power_of_two();
            self.vertex_buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("native_ui.vertices"),
                size: (new_cap * std::mem::size_of::<UiVertex>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.vertex_cap = new_cap;
        }
        if !self.vertices.is_empty() {
            queue.write_buffer(&self.vertex_buf, 0, bytemuck::cast_slice(&self.vertices));
        }

        let load = if clear_transparent {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        } else {
            wgpu::LoadOp::Load
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("pass7.native_cjk_ui"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });

        if !self.vertices.is_empty() {
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_vertex_buffer(0, self.vertex_buf.slice(..));
            let mut draw_count = 0u32;
            for (clip, range) in &self.draw_runs {
                if let Some(c) = clip {
                    let sx = c.x.clamp(0, window_width as i32) as u32;
                    let sy = c.y.clamp(0, window_height as i32) as u32;
                    let ex = (c.x + c.width as i32).clamp(0, window_width as i32) as u32;
                    let ey = (c.y + c.height as i32).clamp(0, window_height as i32) as u32;
                    let sw = ex.saturating_sub(sx);
                    let sh = ey.saturating_sub(sy);
                    if sw == 0 || sh == 0 {
                        continue;
                    }
                    pass.set_scissor_rect(sx, sy, sw, sh);
                } else {
                    pass.set_scissor_rect(0, 0, window_width.max(1), window_height.max(1));
                }
                pass.draw(range.clone(), 0..1);
                draw_count += 1;
            }
            draw_count
        } else {
            0
        }
    }

    fn push_border_frame(&mut self, rect: PhysicalRect, thickness: u32, color: [u8; 4]) {
        if rect.width == 0 || rect.height == 0 || thickness == 0 {
            return;
        }
        if rect.width <= thickness * 2 || rect.height <= thickness * 2 {
            self.push_solid_rect(rect, color);
            return;
        }
        let t = thickness as i32;
        let inner_h = rect.height - thickness * 2;
        self.push_solid_rect(
            PhysicalRect {
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: thickness,
            },
            color,
        );
        self.push_solid_rect(
            PhysicalRect {
                x: rect.x,
                y: rect.y + rect.height as i32 - t,
                width: rect.width,
                height: thickness,
            },
            color,
        );
        self.push_solid_rect(
            PhysicalRect {
                x: rect.x,
                y: rect.y + t,
                width: thickness,
                height: inner_h,
            },
            color,
        );
        self.push_solid_rect(
            PhysicalRect {
                x: rect.x + rect.width as i32 - t,
                y: rect.y + t,
                width: thickness,
                height: inner_h,
            },
            color,
        );
    }

    fn push_nine_slice(
        &mut self,
        rect: PhysicalRect,
        style: &NineSliceStyle,
        override_outer: Option<[u8; 4]>,
    ) {
        let b = style.border_px.max(1);
        let outer = override_outer.unwrap_or(style.border_outer);
        self.push_border_frame(rect, b, outer);
        if rect.width > b * 2 && rect.height > b * 2 {
            let mid = PhysicalRect {
                x: rect.x + b as i32,
                y: rect.y + b as i32,
                width: rect.width - b * 2,
                height: rect.height - b * 2,
            };
            self.push_border_frame(mid, 1, style.border_inner);
            if mid.width > 2 && mid.height > 2 {
                self.push_solid_rect(
                    PhysicalRect {
                        x: mid.x + 1,
                        y: mid.y + 1,
                        width: mid.width - 2,
                        height: mid.height - 2,
                    },
                    style.bg_color,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_wrapped_text(
        &mut self,
        fonts: &FontAtlas,
        rect: PhysicalRect,
        text: &str,
        font_size: u16,
        color: [u8; 4],
        shadow: bool,
    ) {
        let lines = if rect.width > 0 {
            fonts.wrap_text(text, font_size, rect.width)
        } else {
            text.split('\n').map(ToString::to_string).collect()
        };
        let line_h = fonts.line_height_px(font_size) as i32;
        let ascent = fonts.ascent_px(font_size);
        for (li, line) in lines.iter().enumerate() {
            let baseline_y = rect.y + (li as i32) * line_h + ascent;
            let mut pen_x = rect.x;
            for ch in line.chars() {
                let g = fonts.get_cached(ch, font_size);
                if g.width > 0 && g.height > 0 {
                    let gx = pen_x + g.xmin;
                    let gy = baseline_y - g.ymin - g.height as i32;
                    if shadow {
                        self.push_glyph_quad(
                            gx + 1,
                            gy + 1,
                            g.width,
                            g.height,
                            g.uv_min,
                            g.uv_max,
                            [8, 10, 14, color[3]],
                        );
                    }
                    self.push_glyph_quad(gx, gy, g.width, g.height, g.uv_min, g.uv_max, color);
                }
                pen_x += g.advance_px;
            }
        }
    }

    fn push_rich_text(
        &mut self,
        fonts: &FontAtlas,
        rect: PhysicalRect,
        spans: &[RichTextSpan],
        font_size: u16,
        shadow: bool,
    ) {
        let line_h = fonts.line_height_px(font_size) as i32;
        let ascent = fonts.ascent_px(font_size);
        let max_x = if rect.width > 0 {
            rect.x + (rect.width as i32).max(font_size.max(8) as i32)
        } else {
            i32::MAX
        };
        let mut pen_x = rect.x;
        let mut line_idx = 0i32;
        let mut line_has_char = false;

        for span in spans {
            for ch in span.text.chars() {
                if ch == '\n' {
                    pen_x = rect.x;
                    line_idx += 1;
                    line_has_char = false;
                    continue;
                }
                let g = fonts.get_cached(ch, font_size);
                if line_has_char && pen_x + g.advance_px > max_x {
                    pen_x = rect.x;
                    line_idx += 1;
                    line_has_char = false;
                    if ch == ' ' {
                        continue;
                    }
                }
                if g.width > 0 && g.height > 0 {
                    let baseline_y = rect.y + line_idx * line_h + ascent;
                    let gx = pen_x + g.xmin;
                    let gy = baseline_y - g.ymin - g.height as i32;
                    if shadow {
                        self.push_glyph_quad(
                            gx + 1,
                            gy + 1,
                            g.width,
                            g.height,
                            g.uv_min,
                            g.uv_max,
                            [8, 10, 14, span.color[3]],
                        );
                    }
                    self.push_glyph_quad(
                        gx,
                        gy,
                        g.width,
                        g.height,
                        g.uv_min,
                        g.uv_max,
                        span.color,
                    );
                }
                pen_x += g.advance_px;
                line_has_char = true;
            }
        }
    }

    fn push_solid_rect(&mut self, rect: PhysicalRect, rgba: [u8; 4]) {
        if rect.width == 0 || rect.height == 0 {
            return;
        }
        let c = rgba_srgb_to_linear(rgba);
        let x0 = rect.x as f32;
        let y0 = rect.y as f32;
        let x1 = (rect.x + rect.width as i32) as f32;
        let y1 = (rect.y + rect.height as i32) as f32;
        self.push_quad([x0, y0], [x1, y1], [0.0, 0.0], [0.0, 0.0], c, 0);
    }

    fn push_icon_quad(
        &mut self,
        rect: PhysicalRect,
        uv_min: [f32; 2],
        uv_max: [f32; 2],
        rgba: [u8; 4],
    ) {
        if rect.width == 0 || rect.height == 0 {
            return;
        }
        let c = rgba_srgb_to_linear(rgba);
        self.push_quad(
            [rect.x as f32, rect.y as f32],
            [
                (rect.x + rect.width as i32) as f32,
                (rect.y + rect.height as i32) as f32,
            ],
            uv_min,
            uv_max,
            c,
            2,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn push_glyph_quad(
        &mut self,
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        uv_min: [f32; 2],
        uv_max: [f32; 2],
        rgba: [u8; 4],
    ) {
        let c = rgba_srgb_to_linear(rgba);
        self.push_quad(
            [x as f32, y as f32],
            [(x + w as i32) as f32, (y + h as i32) as f32],
            uv_min,
            uv_max,
            c,
            1,
        );
    }

    fn push_quad(
        &mut self,
        p0: [f32; 2],
        p1: [f32; 2],
        uv0: [f32; 2],
        uv1: [f32; 2],
        color: [f32; 4],
        mode: u32,
    ) {
        let v00 = UiVertex {
            pos_px: [p0[0], p0[1]],
            uv: [uv0[0], uv0[1]],
            color,
            mode,
            _pad: 0,
        };
        let v10 = UiVertex {
            pos_px: [p1[0], p0[1]],
            uv: [uv1[0], uv0[1]],
            color,
            mode,
            _pad: 0,
        };
        let v01 = UiVertex {
            pos_px: [p0[0], p1[1]],
            uv: [uv0[0], uv1[1]],
            color,
            mode,
            _pad: 0,
        };
        let v11 = UiVertex {
            pos_px: [p1[0], p1[1]],
            uv: [uv1[0], uv1[1]],
            color,
            mode,
            _pad: 0,
        };
        self.vertices.extend_from_slice(&[v00, v10, v01, v10, v11, v01]);
    }
}

fn rgba_srgb_to_linear(rgba: [u8; 4]) -> [f32; 4] {
    [
        pppixel_core::srgb_u8_to_linear(rgba[0]),
        pppixel_core::srgb_u8_to_linear(rgba[1]),
        pppixel_core::srgb_u8_to_linear(rgba[2]),
        rgba[3] as f32 / 255.0,
    ]
}
