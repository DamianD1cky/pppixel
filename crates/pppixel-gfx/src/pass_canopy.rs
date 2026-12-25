use bytemuck::{Pod, Zeroable};

use crate::atlas_gpu::GpuAtlasManager;
use crate::gbuffer::StageGBuffer;
use crate::pass_relief::{FrameDrawBatch, SpriteInstanceGpu};

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct CanopyUniforms {
    stage_size_ymin_ymax: [f32; 4],
    player_pos_depth_radius: [f32; 4],
    silhouette_color: [f32; 4],
    player_meta: [u32; 4],
}

pub struct CanopyRevealPass {
    canopy_pipeline: wgpu::RenderPipeline,
    silhouette_pipeline: wgpu::RenderPipeline,
    entity_id_bgl: wgpu::BindGroupLayout,
    uniform_buf: wgpu::Buffer,
    uniform_bg: wgpu::BindGroup,
    canopy_buf: wgpu::Buffer,
    canopy_cap: usize,
    player_buf: wgpu::Buffer,
    pub reveal_radius_px: f32,
    pub silhouette_color_rgb: [f32; 3],
}

impl CanopyRevealPass {
    pub fn new(device: &wgpu::Device, atlas_bgl: &wgpu::BindGroupLayout) -> Self {
        let uniform_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pass_canopy.uniform_bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pass_canopy.uniform_buf"),
            size: std::mem::size_of::<CanopyUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let uniform_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pass_canopy.uniform_bg"),
            layout: &uniform_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buf.as_entire_binding(),
            }],
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shaders/canopy_reveal.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/canopy_reveal.wgsl").into()),
        });
        let entity_id_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pass_canopy.entity_id_bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Uint,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pass_canopy.layout"),
            bind_group_layouts: &[&uniform_bgl, atlas_bgl],
            push_constant_ranges: &[],
        });
        let silhouette_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pass_canopy.silhouette_layout"),
            bind_group_layouts: &[&uniform_bgl, atlas_bgl, &entity_id_bgl],
            push_constant_ranges: &[],
        });

        let canopy_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("pass_canopy.pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[SpriteInstanceGpu::vertex_buffer_layout()],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_canopy"),
                targets: &[
                    Some(wgpu::ColorTargetState {
                        format: StageGBuffer::ALBEDO_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                    Some(wgpu::ColorTargetState {
                        format: StageGBuffer::NORMAL_MAT_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                    Some(wgpu::ColorTargetState {
                        format: StageGBuffer::WORLD_HEIGHT_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                    Some(wgpu::ColorTargetState {
                        format: StageGBuffer::ENTITY_ID_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                ],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: StageGBuffer::DEPTH_FORMAT,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::LessEqual,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let silhouette_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("pass_canopy.silhouette_pipeline"),
            layout: Some(&silhouette_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[SpriteInstanceGpu::vertex_buffer_layout()],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_player_silhouette"),
                targets: &[
                    Some(wgpu::ColorTargetState {
                        format: StageGBuffer::ALBEDO_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                    Some(wgpu::ColorTargetState {
                        format: StageGBuffer::NORMAL_MAT_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                ],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: StageGBuffer::DEPTH_FORMAT,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::Greater,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let initial_cap = 128usize;
        let canopy_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pass_canopy.instances"),
            size: (initial_cap * std::mem::size_of::<SpriteInstanceGpu>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let player_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pass_canopy.player_silhouette"),
            size: std::mem::size_of::<SpriteInstanceGpu>() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            canopy_pipeline,
            silhouette_pipeline,
            entity_id_bgl,
            uniform_buf,
            uniform_bg,
            canopy_buf,
            canopy_cap: initial_cap,
            player_buf,
            reveal_radius_px: 26.0,
            silhouette_color_rgb: [0.35, 0.88, 1.0],
        }
    }

    pub fn create_entity_id_bind_group(
        &self,
        device: &wgpu::Device,
        gbuf: &StageGBuffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pass_canopy.entity_id_bg"),
            layout: &self.entity_id_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&gbuf.rt_entity_id_view),
            }],
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        gbuf: &StageGBuffer,
        atlas: &GpuAtlasManager,
        entity_id_bg: &wgpu::BindGroup,
        batch: &FrameDrawBatch,
    ) -> u32 {
        if batch.canopy_instances.is_empty() {
            return 0;
        }

        let (player_pos, player_present) = match batch.player_stage_pos {
            Some(pos) => (pos, 1u32),
            None => ([0.0, 0.0], 0u32),
        };
        let uniforms = CanopyUniforms {
            stage_size_ymin_ymax: [
                gbuf.width as f32,
                gbuf.height as f32,
                batch.y_min,
                batch.y_max,
            ],
            player_pos_depth_radius: [
                player_pos[0],
                player_pos[1],
                batch.player_depth,
                self.reveal_radius_px,
            ],
            silhouette_color: [
                self.silhouette_color_rgb[0],
                self.silhouette_color_rgb[1],
                self.silhouette_color_rgb[2],
                1.0,
            ],
            player_meta: [player_present, 0, 0, 0],
        };
        queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&uniforms));

        if batch.canopy_instances.len() > self.canopy_cap {
            let new_cap = batch.canopy_instances.len().next_power_of_two();
            self.canopy_buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("pass_canopy.instances"),
                size: (new_cap * std::mem::size_of::<SpriteInstanceGpu>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.canopy_cap = new_cap;
        }
        queue.write_buffer(
            &self.canopy_buf,
            0,
            bytemuck::cast_slice(&batch.canopy_instances),
        );

        let mut draws = 0u32;
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("pass2a.canopy_reveal"),
                color_attachments: &[
                    Some(wgpu::RenderPassColorAttachment {
                        view: &gbuf.rt_albedo_view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: &gbuf.rt_normal_mat_view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: &gbuf.rt_world_height_view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: &gbuf.rt_entity_id_view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                ],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &gbuf.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.canopy_pipeline);
            pass.set_bind_group(0, &self.uniform_bg, &[]);
            pass.set_bind_group(1, &atlas.bind_group, &[]);
            pass.set_vertex_buffer(0, self.canopy_buf.slice(..));
            pass.draw(0..6, 0..batch.canopy_instances.len() as u32);
            draws += 1;
        }

        if let Some(player_inst) = batch.player_body_instance {
            queue.write_buffer(&self.player_buf, 0, bytemuck::bytes_of(&player_inst));
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("pass2b.player_silhouette"),
                color_attachments: &[
                    Some(wgpu::RenderPassColorAttachment {
                        view: &gbuf.rt_albedo_view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: &gbuf.rt_normal_mat_view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                ],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &gbuf.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.silhouette_pipeline);
            pass.set_bind_group(0, &self.uniform_bg, &[]);
            pass.set_bind_group(1, &atlas.bind_group, &[]);
            pass.set_bind_group(2, entity_id_bg, &[]);
            pass.set_vertex_buffer(0, self.player_buf.slice(..));
            pass.draw(0..6, 0..1);
            draws += 1;
        }

        draws
    }
}
