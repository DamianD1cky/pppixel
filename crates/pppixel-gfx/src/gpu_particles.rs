use bytemuck::{Pod, Zeroable};
use pppixel_core::{
    FieldKernel25D, FieldKernelKind, ParticleBurst25D, ParticleEmitter25D, ViewportTransform,
    WindFieldConfig,
};

use crate::gbuffer::StageGBuffer;

pub const MAX_GPU_PARTICLES_25D: usize = 4096;
pub const MAX_GPU_EMITTERS_25D: usize = 32;
pub const MAX_GPU_FIELD_KERNELS_25D: usize = 32;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct GpuParticle25D {
    pub pos_age: [f32; 4],
    pub vel_life: [f32; 4],
    pub color_start: [f32; 4],
    pub color_end: [f32; 4],
    pub props: [f32; 4],
    pub aux: [f32; 4], // x = gravity_z
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct EmitterGpu25D {
    pos_rate: [f32; 4],
    vel_life: [f32; 4],
    spread_grav: [f32; 4],
    color_start: [f32; 4],
    color_end: [f32; 4],
    params: [f32; 4],
    slice: [u32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct FieldKernelGpu25D {
    pos_radius: [f32; 4],
    dir_time: [f32; 4],
    kind_pad: [u32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct ParticleSimUniforms {
    dt_time_seed_step: [f32; 4],
    counts: [u32; 4],
    wind0: [f32; 4],
    wind1: [f32; 4],
    wind_origin: [f32; 4],
    cam0: [f32; 4],
    cam1: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct ParticleRenderUniforms {
    cam0: [f32; 4],
    cam1: [f32; 4],
    stage_h_pad: [f32; 4],
    view_proj: [[f32; 4]; 4],
}

/// Purely decorative 2.5D GPU compute particle pass (Pass 5).
/// Collides against `rt_world_height` and NEVER writes back into `SimWorld`.
pub struct GpuParticle25DPass {
    sim_pipeline: wgpu::ComputePipeline,
    render_pipeline: wgpu::RenderPipeline,
    sim_bgl: wgpu::BindGroupLayout,
    render_bgl: wgpu::BindGroupLayout,
    sim_uniform_buf: wgpu::Buffer,
    render_uniform_buf: wgpu::Buffer,
    particle_buf: wgpu::Buffer,
    emitter_buf: wgpu::Buffer,
    kernel_buf: wgpu::Buffer,
    step_counter: u32,
    burst_cursor: usize,
    burst_high_water: usize,
    burst_ttl_sec: f32,
    emitter_slots: u32,
    emitter_ttl_sec: f32,
    active_slot_count: u32,
}

impl GpuParticle25DPass {
    pub fn new(device: &wgpu::Device) -> Self {
        let sim_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pass_particles.sim_bgl"),
            entries: &[
                buf_entry(0, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Uniform),
                buf_entry(
                    1,
                    wgpu::ShaderStages::COMPUTE,
                    wgpu::BufferBindingType::Storage { read_only: false },
                ),
                buf_entry(
                    2,
                    wgpu::ShaderStages::COMPUTE,
                    wgpu::BufferBindingType::Storage { read_only: true },
                ),
                buf_entry(
                    3,
                    wgpu::ShaderStages::COMPUTE,
                    wgpu::BufferBindingType::Storage { read_only: true },
                ),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });

        let render_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pass_particles.render_bgl"),
            entries: &[
                buf_entry(0, wgpu::ShaderStages::VERTEX, wgpu::BufferBindingType::Uniform),
                buf_entry(
                    1,
                    wgpu::ShaderStages::VERTEX,
                    wgpu::BufferBindingType::Storage { read_only: true },
                ),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });

        let sim_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("particles_sim.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("particles_sim.wgsl").into()),
        });
        let sim_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pass_particles.sim_layout"),
            bind_group_layouts: &[&sim_bgl],
            push_constant_ranges: &[],
        });
        let sim_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("pass_particles.sim_pipeline"),
            layout: Some(&sim_layout),
            module: &sim_shader,
            entry_point: Some("cs_sim"),
            compilation_options: Default::default(),
            cache: None,
        });

        let render_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("particles_render.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("particles_render.wgsl").into()),
        });
        let render_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pass_particles.render_layout"),
            bind_group_layouts: &[&render_bgl],
            push_constant_ranges: &[],
        });
        let render_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("pass_particles.render_pipeline"),
            layout: Some(&render_layout),
            vertex: wgpu::VertexState {
                module: &render_shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &render_shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: StageGBuffer::STAGE_FINAL_FORMAT,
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

        let sim_uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pass_particles.sim_uniforms"),
            size: std::mem::size_of::<ParticleSimUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let render_uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pass_particles.render_uniforms"),
            size: std::mem::size_of::<ParticleRenderUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let particle_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pass_particles.pool"),
            size: (MAX_GPU_PARTICLES_25D * std::mem::size_of::<GpuParticle25D>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let emitter_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pass_particles.emitters"),
            size: (MAX_GPU_EMITTERS_25D * std::mem::size_of::<EmitterGpu25D>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let kernel_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pass_particles.kernels"),
            size: (MAX_GPU_FIELD_KERNELS_25D * std::mem::size_of::<FieldKernelGpu25D>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            sim_pipeline,
            render_pipeline,
            sim_bgl,
            render_bgl,
            sim_uniform_buf,
            render_uniform_buf,
            particle_buf,
            emitter_buf,
            kernel_buf,
            step_counter: 0,
            burst_cursor: 0,
            burst_high_water: 0,
            burst_ttl_sec: 0.0,
            emitter_slots: 0,
            emitter_ttl_sec: 0.0,
            active_slot_count: 0,
        }
    }

    pub fn create_bind_groups(
        &self,
        device: &wgpu::Device,
        gbuf: &StageGBuffer,
    ) -> (wgpu::BindGroup, wgpu::BindGroup) {
        let sim_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pass_particles.sim_bg"),
            layout: &self.sim_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.sim_uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.particle_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.emitter_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: self.kernel_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&gbuf.rt_world_height_view),
                },
            ],
        });
        let render_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pass_particles.render_bg"),
            layout: &self.render_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.render_uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.particle_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&gbuf.rt_world_height_view),
                },
            ],
        });
        (sim_bg, render_bg)
    }

    /// Spawns one-shot decorative bursts directly into the upper half of the GPU particle pool.
    pub fn spawn_bursts(&mut self, queue: &wgpu::Queue, bursts: &[ParticleBurst25D]) {
        let burst_start = MAX_GPU_PARTICLES_25D / 2;
        let burst_cap = MAX_GPU_PARTICLES_25D - burst_start;
        for burst in bursts {
            let count = (burst.count as usize).min(256);
            if count == 0 {
                continue;
            }
            let mut batch = Vec::with_capacity(count);
            let col = rgba_u8_to_f32(burst.color_rgba);
            let col_end = [col[0] * 0.5, col[1] * 0.5, col[2] * 0.5, 0.0];
            for i in 0..count {
                let angle = (i as f32 / count as f32) * std::f32::consts::TAU;
                let sp = burst.speed * (0.5 + 0.5 * ((i * 7 % 11) as f32 / 10.0));
                batch.push(GpuParticle25D {
                    pos_age: [burst.pos.x, burst.pos.y, burst.pos.z, 0.0],
                    vel_life: [angle.cos() * sp, angle.sin() * sp, sp * 0.85, 0.65],
                    color_start: col,
                    color_end: col_end,
                    props: [2.0, 0.4, 1.0, if burst.emissive { 1.0 } else { 0.0 }],
                    aux: [-2.0, 0.0, 0.0, 0.0],
                });
            }
            let slot = burst_start + (self.burst_cursor % burst_cap);
            let first_chunk = (MAX_GPU_PARTICLES_25D - slot).min(batch.len());
            let offset = (slot * std::mem::size_of::<GpuParticle25D>()) as u64;
            queue.write_buffer(
                &self.particle_buf,
                offset,
                bytemuck::cast_slice(&batch[..first_chunk]),
            );
            if first_chunk < batch.len() {
                let wrap_offset = (burst_start * std::mem::size_of::<GpuParticle25D>()) as u64;
                queue.write_buffer(
                    &self.particle_buf,
                    wrap_offset,
                    bytemuck::cast_slice(&batch[first_chunk..]),
                );
                self.burst_high_water = burst_cap;
            } else {
                let end_in_burst = (self.burst_cursor % burst_cap) + first_chunk;
                self.burst_high_water = self.burst_high_water.max(end_in_burst).min(burst_cap);
            }
            self.burst_cursor = (self.burst_cursor + count) % burst_cap;
            self.burst_ttl_sec = self.burst_ttl_sec.max(0.75);
            let burst_end = (burst_start + self.burst_high_water) as u32;
            self.active_slot_count = self.active_slot_count.max(burst_end);
        }
    }

    pub fn active_slot_count(&self) -> u32 {
        self.active_slot_count
    }

    pub fn vram_bytes(&self) -> u64 {
        (MAX_GPU_PARTICLES_25D * std::mem::size_of::<GpuParticle25D>()
            + MAX_GPU_EMITTERS_25D * std::mem::size_of::<EmitterGpu25D>()
            + MAX_GPU_FIELD_KERNELS_25D * std::mem::size_of::<FieldKernelGpu25D>()) as u64
    }

    #[allow(clippy::too_many_arguments)]
    pub fn encode(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        gbuf: &StageGBuffer,
        sim_bg: &wgpu::BindGroup,
        render_bg: &wgpu::BindGroup,
        viewport: &ViewportTransform,
        wind: &WindFieldConfig,
        emitters: &[ParticleEmitter25D],
        kernels: &[FieldKernel25D],
        dt_sec: f32,
        time_sec: f32,
    ) -> u32 {
        let num_emitters = emitters.len().min(MAX_GPU_EMITTERS_25D);
        let emitter_budget = MAX_GPU_PARTICLES_25D / 2;
        let mut gpu_emitters = Vec::with_capacity(num_emitters);
        let dt_clamped = dt_sec.clamp(0.0, 0.05);
        if let Some(per_em) = emitter_budget.checked_div(num_emitters) {
            let per_em = per_em.max(1) as u32;
            let mut max_life = 0.0f32;
            for (i, em) in emitters.iter().take(num_emitters).enumerate() {
                if em.rate_per_sec > 0.0 {
                    max_life = max_life.max(em.lifetime_sec.max(0.05));
                }
                gpu_emitters.push(EmitterGpu25D {
                    pos_rate: [em.pos.x, em.pos.y, em.pos.z, em.rate_per_sec],
                    vel_life: [
                        em.initial_vel[0],
                        em.initial_vel[1],
                        em.initial_vel[2],
                        em.lifetime_sec.max(0.05),
                    ],
                    spread_grav: [
                        em.spread_vel[0],
                        em.spread_vel[1],
                        em.spread_vel[2],
                        em.gravity_z,
                    ],
                    color_start: rgba_u8_to_f32(em.color_start_rgba),
                    color_end: rgba_u8_to_f32(em.color_end_rgba),
                    params: [
                        em.wind_response,
                        em.size_px.max(1) as f32,
                        if em.collide_height_mask { 1.0 } else { 0.0 },
                        if em.emissive { 1.0 } else { 0.0 },
                    ],
                    slice: [(i as u32) * per_em, per_em, 0, 0],
                });
            }
            queue.write_buffer(&self.emitter_buf, 0, bytemuck::cast_slice(&gpu_emitters));
            self.emitter_slots = (num_emitters as u32) * per_em;
            if max_life > 0.0 {
                self.emitter_ttl_sec = self.emitter_ttl_sec.max(max_life);
            } else {
                self.emitter_ttl_sec = (self.emitter_ttl_sec - dt_clamped).max(0.0);
            }
        } else {
            self.emitter_ttl_sec = (self.emitter_ttl_sec - dt_clamped).max(0.0);
            if self.emitter_ttl_sec <= 0.0 {
                self.emitter_slots = 0;
            }
        }

        if self.burst_ttl_sec > 0.0 {
            self.burst_ttl_sec = (self.burst_ttl_sec - dt_clamped).max(0.0);
            if self.burst_ttl_sec <= 0.0 {
                self.burst_high_water = 0;
                self.burst_cursor = 0;
            }
        }

        let burst_end = if self.burst_ttl_sec > 0.0 && self.burst_high_water > 0 {
            (emitter_budget + self.burst_high_water) as u32
        } else {
            0
        };
        let emitter_end = if self.emitter_ttl_sec > 0.0 {
            self.emitter_slots
        } else {
            0
        };
        self.active_slot_count = emitter_end.max(burst_end);

        if self.active_slot_count == 0 {
            return 0;
        }

        let num_kernels = kernels.len().min(MAX_GPU_FIELD_KERNELS_25D);
        if num_kernels > 0 {
            let mut gpu_kernels = Vec::with_capacity(num_kernels);
            for k in kernels.iter().take(num_kernels) {
                let kind_id = match k.kind {
                    FieldKernelKind::DirectionalPush => 0,
                    FieldKernelKind::WakeVortex => 1,
                    FieldKernelKind::RadialImpulse => 2,
                    FieldKernelKind::TurbulenceZone => 3,
                };
                gpu_kernels.push(FieldKernelGpu25D {
                    pos_radius: [k.pos_xy[0], k.pos_xy[1], k.radius, k.strength],
                    dir_time: [k.dir_xy[0], k.dir_xy[1], k.birth_time, k.lifetime],
                    kind_pad: [kind_id, 0, 0, 0],
                });
            }
            queue.write_buffer(&self.kernel_buf, 0, bytemuck::cast_slice(&gpu_kernels));
        }

        self.step_counter = self.step_counter.wrapping_add(1);
        let sim_u = ParticleSimUniforms {
            dt_time_seed_step: [
                dt_clamped,
                time_sec,
                1337.0,
                self.step_counter as f32,
            ],
            counts: [
                self.active_slot_count,
                num_emitters as u32,
                num_kernels as u32,
                0,
            ],
            wind0: [
                wind.direction_xy[0],
                wind.direction_xy[1],
                wind.base_strength,
                wind.wave_speed,
            ],
            wind1: [
                wind.gust_amp,
                wind.gust_freq,
                if wind.enabled { 1.0 } else { 0.0 },
                0.0,
            ],
            wind_origin: [wind.origin_xy[0], wind.origin_xy[1], 0.0, 0.0],
            cam0: [
                viewport.config.virtual_width as f32,
                viewport.config.virtual_height as f32,
                viewport.camera.cam_snap_px.x as f32,
                viewport.camera.cam_snap_px.y as f32,
            ],
            cam1: [
                viewport.config.pixels_per_unit,
                viewport.config.foreshorten_y,
                viewport.config.height_scale_y,
                0.0,
            ],
        };
        queue.write_buffer(&self.sim_uniform_buf, 0, bytemuck::bytes_of(&sim_u));

        let (view_proj, is_persp) = if let Some(persp) = viewport.perspective {
            (persp.view_proj.to_cols_array_2d(), 1.0_f32)
        } else {
            (glam::Mat4::IDENTITY.to_cols_array_2d(), 0.0_f32)
        };
        let ren_u = ParticleRenderUniforms {
            cam0: sim_u.cam0,
            cam1: [
                viewport.config.pixels_per_unit,
                viewport.config.foreshorten_y,
                viewport.config.height_scale_y,
                gbuf.width as f32,
            ],
            stage_h_pad: [gbuf.height as f32, is_persp, 0.0, 0.0],
            view_proj,
        };
        queue.write_buffer(&self.render_uniform_buf, 0, bytemuck::bytes_of(&ren_u));

        {
            let mut cpass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("pass5a.gpu_particles_sim"),
                timestamp_writes: None,
            });
            cpass.set_pipeline(&self.sim_pipeline);
            cpass.set_bind_group(0, sim_bg, &[]);
            cpass.dispatch_workgroups(self.active_slot_count.div_ceil(64), 1, 1);
        }

        {
            let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("pass5b.gpu_particles_render"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &gbuf.rt_stage_final_view,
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
            rpass.set_pipeline(&self.render_pipeline);
            rpass.set_bind_group(0, render_bg, &[]);
            rpass.draw(0..6, 0..self.active_slot_count);
        }

        1
    }
}

fn srgb_u8_to_linear(v: u8) -> f32 {
    let c = v as f32 / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn rgba_u8_to_f32(c: [u8; 4]) -> [f32; 4] {
    [
        srgb_u8_to_linear(c[0]),
        srgb_u8_to_linear(c[1]),
        srgb_u8_to_linear(c[2]),
        c[3] as f32 / 255.0,
    ]
}

fn buf_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
    ty: wgpu::BufferBindingType,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}
