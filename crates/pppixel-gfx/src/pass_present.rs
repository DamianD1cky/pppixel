use bytemuck::{Pod, Zeroable};
use pppixel_core::ViewportTransform;

use crate::gbuffer::{DebugViewMode, StageGBuffer};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PresentFilterMode {
    Nearest,
    #[default]
    SharpSubpixelSeam,
}

impl PresentFilterMode {
    #[inline]
    pub fn as_f32(self) -> f32 {
        match self {
            Self::Nearest => 0.0,
            Self::SharpSubpixelSeam => 1.0,
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct PresentUniforms {
    present_rect: [f32; 4],
    scale_offset_mode: [f32; 4],
    filter_params: [f32; 4],
}

pub struct StagePresentPass {
    pipeline: wgpu::RenderPipeline,
    target_format: wgpu::TextureFormat,
    input_bgl: wgpu::BindGroupLayout,
    uniform_buf: wgpu::Buffer,
    uniform_bg: wgpu::BindGroup,
    pub filter_mode: PresentFilterMode,
}

impl StagePresentPass {
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let uniform_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pass_present.uniform_bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let input_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pass_present.input_bgl"),
            entries: &[
                tex_entry(0, wgpu::TextureSampleType::Float { filterable: false }),
                tex_entry(1, wgpu::TextureSampleType::Float { filterable: false }),
                tex_entry(2, wgpu::TextureSampleType::Float { filterable: false }),
                tex_entry(3, wgpu::TextureSampleType::Float { filterable: false }),
                tex_entry(4, wgpu::TextureSampleType::Uint),
                tex_entry(5, wgpu::TextureSampleType::Float { filterable: false }),
            ],
        });

        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pass_present.uniform_buf"),
            size: std::mem::size_of::<PresentUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let uniform_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pass_present.uniform_bg"),
            layout: &uniform_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buf.as_entire_binding(),
            }],
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shaders/stage_present.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/stage_present.wgsl").into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pass_present.layout"),
            bind_group_layouts: &[&uniform_bgl, &input_bgl],
            push_constant_ranges: &[],
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("pass_present.pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_fullscreen"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_present"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: None,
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

        Self {
            pipeline,
            target_format,
            input_bgl,
            uniform_buf,
            uniform_bg,
            filter_mode: PresentFilterMode::SharpSubpixelSeam,
        }
    }

    pub fn target_format(&self) -> wgpu::TextureFormat {
        self.target_format
    }

    pub fn create_input_bind_group(
        &self,
        device: &wgpu::Device,
        gbuf: &StageGBuffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pass_present.input_bg"),
            layout: &self.input_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&gbuf.rt_stage_final_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&gbuf.rt_albedo_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&gbuf.rt_normal_mat_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&gbuf.rt_world_height_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&gbuf.rt_entity_id_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&gbuf.rt_lit_color_view),
                },
            ],
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn encode(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target_view: &wgpu::TextureView,
        input_bg: &wgpu::BindGroup,
        viewport: &ViewportTransform,
        debug_mode: DebugViewMode,
    ) -> u32 {
        let uniforms = PresentUniforms {
            present_rect: [
                viewport.present.rect_x as f32,
                viewport.present.rect_y as f32,
                viewport.present.rect_w as f32,
                viewport.present.rect_h as f32,
            ],
            scale_offset_mode: [
                viewport.present.scale as f32,
                viewport.camera.present_offset_phys.x as f32,
                viewport.camera.present_offset_phys.y as f32,
                debug_mode.as_u32() as f32,
            ],
            filter_params: [self.filter_mode.as_f32(), 0.0, 0.0, 0.0],
        };
        queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&uniforms));

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("pass6.stage_present"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.uniform_bg, &[]);
        pass.set_bind_group(1, input_bg, &[]);
        pass.draw(0..3, 0..1);
        1
    }

    /// Renders a 1:1 stage-resolution (`stage_w x stage_h`) debug view onto `target_view`.
    pub fn encode_stage_debug(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target_view: &wgpu::TextureView,
        input_bg: &wgpu::BindGroup,
        stage_size: [u32; 2],
        debug_mode: DebugViewMode,
    ) -> u32 {
        let uniforms = PresentUniforms {
            present_rect: [0.0, 0.0, stage_size[0] as f32, stage_size[1] as f32],
            // In stage_present.wgsl: stage_x = floor((px.x - 0 - 1) / 1) + 1 == floor(px.x)
            scale_offset_mode: [1.0, 1.0, 1.0, debug_mode as u32 as f32],
            filter_params: [0.0, 0.0, 0.0, 0.0],
        };
        queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&uniforms));

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("pass6.stage_debug"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.uniform_bg, &[]);
        pass.set_bind_group(1, input_bg, &[]);
        pass.draw(0..3, 0..1);
        1
    }
}

fn tex_entry(binding: u32, sample_type: wgpu::TextureSampleType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}
