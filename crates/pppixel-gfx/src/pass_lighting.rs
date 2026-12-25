use std::f32::consts::TAU;

use bytemuck::{Pod, Zeroable};
use pppixel_core::{PointLight25D, StyleDnaV5, ViewportTransform, WorldPos25D};

use crate::gbuffer::StageGBuffer;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct LightingUniforms {
    stage_size_ppu_foreshorten: [f32; 4],
    sun_dir_intensity: [f32; 4],
    sun_color_hscale: [f32; 4],
    ambient_color_intensity: [f32; 4],
    shadow_tint_pad: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct MaterialTableGpu {
    mats: [[f32; 4]; 256],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct PointLightInstanceGpu {
    // xy = stage_ground_px (z=0 projection), z = light_pos_z, w = radius_px
    stage_pos_z_radius_px: [f32; 4],
    color_intensity: [f32; 4],
}

impl PointLightInstanceGpu {
    fn vertex_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRS: [wgpu::VertexAttribute; 2] = wgpu::vertex_attr_array![
            0 => Float32x4,
            1 => Float32x4,
        ];
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &ATTRS,
        }
    }
}

pub struct Lighting25DPass {
    sun_pipeline: wgpu::RenderPipeline,
    point_pipeline: wgpu::RenderPipeline,
    gbuf_bgl: wgpu::BindGroupLayout,
    uniform_buf: wgpu::Buffer,
    mat_buf: wgpu::Buffer,
    uniform_bg: wgpu::BindGroup,
    light_buf: wgpu::Buffer,
    light_cap: usize,
}

impl Lighting25DPass {
    pub fn new(device: &wgpu::Device) -> Self {
        let uniform_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pass_lighting.uniform_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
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
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let gbuf_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pass_lighting.gbuf_bgl"),
            entries: &[
                tex_entry(0, wgpu::TextureSampleType::Float { filterable: false }),
                tex_entry(1, wgpu::TextureSampleType::Float { filterable: false }),
                tex_entry(2, wgpu::TextureSampleType::Float { filterable: false }),
            ],
        });

        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pass_lighting.uniform_buf"),
            size: std::mem::size_of::<LightingUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mat_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pass_lighting.mat_buf"),
            size: std::mem::size_of::<MaterialTableGpu>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let uniform_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pass_lighting.uniform_bg"),
            layout: &uniform_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: mat_buf.as_entire_binding(),
                },
            ],
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shaders/lighting_25d.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/lighting_25d.wgsl").into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pass_lighting.layout"),
            bind_group_layouts: &[&uniform_bgl, &gbuf_bgl],
            push_constant_ranges: &[],
        });

        let sun_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("pass_lighting.sun_pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_fullscreen"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_sun"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: StageGBuffer::LIT_COLOR_FORMAT,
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

        let point_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("pass_lighting.point_pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_point_light"),
                buffers: &[PointLightInstanceGpu::vertex_buffer_layout()],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_point_light"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: StageGBuffer::LIT_COLOR_FORMAT,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent::OVER,
                    }),
                    write_mask: wgpu::ColorWrites::COLOR,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let initial_cap = 64usize;
        let light_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pass_lighting.point_lights"),
            size: (initial_cap * std::mem::size_of::<PointLightInstanceGpu>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            sun_pipeline,
            point_pipeline,
            gbuf_bgl,
            uniform_buf,
            mat_buf,
            uniform_bg,
            light_buf,
            light_cap: initial_cap,
        }
    }

    pub fn create_gbuf_bind_group(&self, device: &wgpu::Device, gbuf: &StageGBuffer) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pass_lighting.gbuf_bg"),
            layout: &self.gbuf_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&gbuf.rt_albedo_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&gbuf.rt_normal_mat_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&gbuf.rt_world_height_view),
                },
            ],
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        gbuf: &StageGBuffer,
        gbuf_bg: &wgpu::BindGroup,
        viewport: &ViewportTransform,
        style: &StyleDnaV5,
        lights: &[PointLight25D],
        time_sec: f32,
    ) -> u32 {
        let grade = style.active_grade();
        let uniforms = LightingUniforms {
            stage_size_ppu_foreshorten: [
                gbuf.width as f32,
                gbuf.height as f32,
                viewport.config.pixels_per_unit,
                viewport.config.foreshorten_y,
            ],
            sun_dir_intensity: [
                grade.sun_dir[0],
                grade.sun_dir[1],
                grade.sun_dir[2],
                grade.sun_intensity,
            ],
            sun_color_hscale: [
                grade.sun_color[0],
                grade.sun_color[1],
                grade.sun_color[2],
                viewport.config.height_scale_y,
            ],
            ambient_color_intensity: [
                grade.ambient_color[0],
                grade.ambient_color[1],
                grade.ambient_color[2],
                grade.ambient_intensity,
            ],
            shadow_tint_pad: [
                grade.shadow_tint[0],
                grade.shadow_tint[1],
                grade.shadow_tint[2],
                0.0,
            ],
        };
        queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&uniforms));

        let mut mats = MaterialTableGpu {
            mats: [[0.85, 0.12, 0.0, 0.15]; 256],
        };
        for (&id, resp) in &style.materials {
            mats.mats[id as usize] = [
                resp.roughness,
                resp.specular_strength,
                resp.posterize_steps as f32,
                resp.rim_strength,
            ];
        }
        queue.write_buffer(&self.mat_buf, 0, bytemuck::bytes_of(&mats));

        let mut point_instances = Vec::with_capacity(lights.len());
        let ppu = viewport.config.pixels_per_unit;
        let foreshorten = viewport.config.foreshorten_y.max(0.25);
        let h_scale_y = viewport.config.height_scale_y.max(0.25);
        let y_proj_factor = foreshorten.hypot(h_scale_y);
        for (idx, light) in lights.iter().enumerate() {
            if light.intensity <= 0.0 || light.radius <= 0.0 {
                continue;
            }
            let flicker = if light.flicker_amp > 0.0 && light.flicker_hz > 0.0 {
                1.0 + light.flicker_amp
                    * (time_sec * light.flicker_hz * TAU + idx as f32 * 1.618).sin()
            } else {
                1.0
            };
            let stage_ground =
                viewport.world_to_stage_px(WorldPos25D::new(light.pos.x, light.pos.y, 0.0));
            let radius_px = (light.radius * ppu).max(2.0);
            let center_y_px = stage_ground.y - light.pos.z * h_scale_y * ppu;
            let half_h_px = radius_px * y_proj_factor;
            let y_min_px = center_y_px - half_h_px;
            let y_max_px = center_y_px + half_h_px;
            if stage_ground.x + radius_px < 0.0
                || stage_ground.x - radius_px > gbuf.width as f32
                || y_max_px < 0.0
                || y_min_px > gbuf.height as f32
            {
                continue;
            }
            point_instances.push(PointLightInstanceGpu {
                stage_pos_z_radius_px: [stage_ground.x, stage_ground.y, light.pos.z, radius_px],
                color_intensity: [
                    light.color_rgb[0],
                    light.color_rgb[1],
                    light.color_rgb[2],
                    (light.intensity * flicker).max(0.0),
                ],
            });
        }

        if point_instances.len() > self.light_cap {
            let new_cap = point_instances.len().next_power_of_two();
            self.light_buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("pass_lighting.point_lights"),
                size: (new_cap * std::mem::size_of::<PointLightInstanceGpu>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.light_cap = new_cap;
        }
        if !point_instances.is_empty() {
            queue.write_buffer(&self.light_buf, 0, bytemuck::cast_slice(&point_instances));
        }

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("pass3.lighting_25d"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &gbuf.rt_lit_color_view,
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

        pass.set_pipeline(&self.sun_pipeline);
        pass.set_bind_group(0, &self.uniform_bg, &[]);
        pass.set_bind_group(1, gbuf_bg, &[]);
        pass.draw(0..3, 0..1);
        let mut draws = 1u32;

        if !point_instances.is_empty() {
            pass.set_pipeline(&self.point_pipeline);
            pass.set_bind_group(0, &self.uniform_bg, &[]);
            pass.set_bind_group(1, gbuf_bg, &[]);
            pass.set_vertex_buffer(0, self.light_buf.slice(..));
            pass.draw(0..6, 0..point_instances.len() as u32);
            draws += 1;
        }

        draws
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
