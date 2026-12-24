use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use pppixel_core::field::{collect_active_field_kernels, normalize_dir_xz};
use pppixel_core::{
    ParticleSimMode, World, MAX_FIELD_KERNELS, MAX_GPU_PARTICLES,
};
use wgpu::util::DeviceExt;

pub const MAX_GPU_EMITTERS: usize = 16;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct GpuParticle {
    pub pos_age: [f32; 4],
    pub vel_life: [f32; 4],
    pub euler_state: [f32; 4],
    pub size_drag: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct EmitterDescGpu {
    pos_life: [f32; 4],
    area_spread: [f32; 4],
    vel_grav: [f32; 4],
    size_phys: [f32; 4],
    bounce_tumble: [f32; 4],
    burst_pos_count: [f32; 4],
    slice_meta: [u32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct FieldKernelGpu {
    pos_radius: [f32; 4],
    fwd_kind: [f32; 4],
    strength_lift_swirl_spd: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct ParticleSimUniforms {
    dt_time_pad: [f32; 4],
    seed_counts: [u32; 4],
    wind_params0: [f32; 4],
    wind_params1: [f32; 4],
    tilemap_bounds: [f32; 4],
    gi_origin_voxel: [f32; 4],
    gi_dims_enabled: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct ParticleRenderUniforms {
    view_proj: [[f32; 4]; 4],
    screen_tod: [f32; 4],
    sun_dir_pad: [f32; 4],
}

pub struct GpuParticlePass {
    sim_pipeline: wgpu::ComputePipeline,
    sim_bgl: wgpu::BindGroupLayout,
    sim_bg: wgpu::BindGroup,
    render_pipeline: wgpu::RenderPipeline,
    render_bgl: wgpu::BindGroupLayout,
    render_bg: wgpu::BindGroup,
    sim_uniform_buf: wgpu::Buffer,
    render_uniform_buf: wgpu::Buffer,
    particle_buf: wgpu::Buffer,
    emitter_buf: wgpu::Buffer,
    kernel_buf: wgpu::Buffer,
    sim_seed: u32,
    step_index: u32,
    last_world_epoch: u64,
    last_burst_seq: u64,
    active_slot_count: u32,
}

impl GpuParticlePass {
    pub fn new(
        device: &wgpu::Device,
        tile_surface_view: &wgpu::TextureView,
        voxel_gi_occ_view: &wgpu::TextureView,
        palette_lut_view: &wgpu::TextureView,
        nearest_sampler: &wgpu::Sampler,
    ) -> Self {
        let sim_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pppixel_particles_sim_cs"),
            source: wgpu::ShaderSource::Wgsl(include_str!("particles_sim.wgsl").into()),
        });
        let render_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pppixel_particles_render_vsfs"),
            source: wgpu::ShaderSource::Wgsl(include_str!("particles_render.wgsl").into()),
        });

        let sim_bgl = create_sim_bgl(device);
        let render_bgl = create_render_bgl(device);
        let sim_pipeline = create_sim_pipeline(device, &sim_bgl, &sim_shader);
        let render_pipeline = create_render_pipeline(device, &render_bgl, &render_shader);

        let sim_uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("gpu_particle_sim_uniforms"),
            contents: bytemuck::bytes_of(&ParticleSimUniforms::zeroed()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let render_uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("gpu_particle_render_uniforms"),
            contents: bytemuck::bytes_of(&ParticleRenderUniforms::zeroed()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let mut init_particles = vec![GpuParticle::zeroed(); MAX_GPU_PARTICLES];
        for p in &mut init_particles {
            p.pos_age[3] = -1.0;
        }
        let particle_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("gpu_particle_pool_32k"),
            contents: bytemuck::cast_slice(&init_particles),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        });

        let emitter_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("gpu_particle_emitters_16"),
            contents: bytemuck::cast_slice(&[EmitterDescGpu::zeroed(); MAX_GPU_EMITTERS]),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        });

        let kernel_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("gpu_particle_kernels_16"),
            contents: bytemuck::cast_slice(&[FieldKernelGpu::zeroed(); MAX_FIELD_KERNELS]),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        });

        let sim_bg = create_sim_bg(
            device,
            &sim_bgl,
            &sim_uniform_buf,
            &particle_buf,
            &emitter_buf,
            &kernel_buf,
            tile_surface_view,
            voxel_gi_occ_view,
        );
        let render_bg = create_render_bg(
            device,
            &render_bgl,
            &render_uniform_buf,
            &particle_buf,
            palette_lut_view,
            nearest_sampler,
        );

        Self {
            sim_pipeline,
            sim_bgl,
            sim_bg,
            render_pipeline,
            render_bgl,
            render_bg,
            sim_uniform_buf,
            render_uniform_buf,
            particle_buf,
            emitter_buf,
            kernel_buf,
            sim_seed: 1,
            step_index: 0,
            last_world_epoch: u64::MAX,
            last_burst_seq: 0,
            active_slot_count: 0,
        }
    }

    pub fn rebind_sim(
        &mut self,
        device: &wgpu::Device,
        tile_surface_view: &wgpu::TextureView,
        voxel_gi_occ_view: &wgpu::TextureView,
    ) {
        self.sim_bg = create_sim_bg(
            device,
            &self.sim_bgl,
            &self.sim_uniform_buf,
            &self.particle_buf,
            &self.emitter_buf,
            &self.kernel_buf,
            tile_surface_view,
            voxel_gi_occ_view,
        );
    }

    pub fn rebind_render(
        &mut self,
        device: &wgpu::Device,
        palette_lut_view: &wgpu::TextureView,
        nearest_sampler: &wgpu::Sampler,
    ) {
        self.render_bg = create_render_bg(
            device,
            &self.render_bgl,
            &self.render_uniform_buf,
            &self.particle_buf,
            palette_lut_view,
            nearest_sampler,
        );
    }

    pub fn reload_sim_shader(&mut self, device: &wgpu::Device, wgsl_src: &str) -> Result<(), String> {
        crate::validate_wgsl_source("particles_sim.wgsl", wgsl_src)?;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pppixel_particles_sim_cs_reloaded"),
            source: wgpu::ShaderSource::Wgsl(wgsl_src.into()),
        });
        self.sim_pipeline = create_sim_pipeline(device, &self.sim_bgl, &shader);
        Ok(())
    }

    pub fn reload_render_shader(&mut self, device: &wgpu::Device, wgsl_src: &str) -> Result<(), String> {
        crate::validate_wgsl_source("particles_render.wgsl", wgsl_src)?;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pppixel_particles_render_vsfs_reloaded"),
            source: wgpu::ShaderSource::Wgsl(wgsl_src.into()),
        });
        self.render_pipeline = create_render_pipeline(device, &self.render_bgl, &shader);
        Ok(())
    }

    pub fn reset(&mut self, queue: &wgpu::Queue, seed: u64) {
        let mut init_particles = vec![GpuParticle::zeroed(); MAX_GPU_PARTICLES];
        for p in &mut init_particles {
            p.pos_age[3] = -1.0;
        }
        queue.write_buffer(&self.particle_buf, 0, bytemuck::cast_slice(&init_particles));
        self.sim_seed = ((seed as u32) ^ ((seed >> 32) as u32)).max(1);
        self.step_index = 0;
        self.last_burst_seq = 0;
    }

    pub fn reset_for_epoch(&mut self, queue: &wgpu::Queue, epoch: u64, seed: u64) {
        self.last_world_epoch = epoch;
        self.reset(queue, seed);
    }

    pub fn active_count(&self) -> u32 {
        self.active_slot_count
    }

    pub fn has_gpu_emitters(world: &World) -> bool {
        world
            .emitters
            .iter()
            .any(|em| em.enabled && em.sim_mode == ParticleSimMode::GpuStateful)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn encode_step(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        world: &World,
        dt: f32,
        gi_origin: [f32; 3],
        gi_voxel_size: f32,
        gi_dims: [u32; 3],
    ) {
        if self.last_world_epoch != world.sim_epoch {
            self.last_world_epoch = world.sim_epoch;
            self.reset(queue, world.sim_epoch.wrapping_add(1));
        }

        let mut gpu_emitters: Vec<&pppixel_core::ParticleEmitter> = world
            .emitters
            .iter()
            .filter(|em| em.enabled && em.sim_mode == ParticleSimMode::GpuStateful)
            .collect();
        if gpu_emitters.is_empty() {
            self.active_slot_count = 0;
            return;
        }
        gpu_emitters.sort_by_key(|em| em.id);
        gpu_emitters.truncate(MAX_GPU_EMITTERS);

        let mut descs = [EmitterDescGpu::zeroed(); MAX_GPU_EMITTERS];
        let mut cursor = 0u32;
        let mut newest_burst = self.last_burst_seq;

        for (i, em) in gpu_emitters.iter().enumerate() {
            let remaining = (MAX_GPU_PARTICLES as u32).saturating_sub(cursor);
            if remaining == 0 {
                break;
            }
            let slice_count = em.effective_gpu_quota().min(remaining);

            let mut packed_ramps = 0u32;
            let ramp_count: u32;
            if em.palette_ramps.is_empty() {
                let rgb = [
                    (em.color_start[0].clamp(0.0, 1.0) * 255.0).round() as u8,
                    (em.color_start[1].clamp(0.0, 1.0) * 255.0).round() as u8,
                    (em.color_start[2].clamp(0.0, 1.0) * 255.0).round() as u8,
                ];
                let q = world
                    .style
                    .palette
                    .quantize_to_ramp(rgb, None)
                    .unwrap_or(1);
                packed_ramps = q as u32;
                ramp_count = 1;
            } else {
                let cnt = em.palette_ramps.len().min(4);
                for (ri, &rid) in em.palette_ramps.iter().take(4).enumerate() {
                    packed_ramps |= (rid.max(1) as u32) << (ri * 8);
                }
                ramp_count = cnt as u32;
            }

            let mut burst_pos = em.pos;
            let mut burst_count = 0.0f32;
            for req in &world.pending_particle_bursts {
                if req.seq > self.last_burst_seq && req.emitter_id == em.id {
                    newest_burst = newest_burst.max(req.seq);
                    burst_count = (burst_count + req.count as f32).min(slice_count as f32);
                    if let Some(p) = req.pos {
                        burst_pos = p;
                    }
                }
            }

            let flags = (em.max_bounces.min(15) as u32)
                | (1u32 << 4)
                | (if em.emissive { 1u32 << 5 } else { 0 })
                | ((ramp_count & 0x0F) << 8);

            descs[i] = EmitterDescGpu {
                pos_life: [em.pos[0], em.pos[1], em.pos[2], em.lifetime.max(0.25)],
                area_spread: [em.area[0], em.area[1], em.area[2], em.spread],
                vel_grav: [em.velocity[0], em.velocity[1], em.velocity[2], em.gravity],
                size_phys: [
                    em.size_start.max(0.01),
                    em.size_end.max(0.01),
                    em.drag.max(0.05),
                    em.wind_sensitivity.max(0.0),
                ],
                bounce_tumble: [
                    em.restitution.clamp(0.0, 0.9),
                    em.lift_threshold.max(0.05),
                    em.tumble_speed,
                    em.backface_shade_delta.clamp(-0.6, 0.6),
                ],
                burst_pos_count: [burst_pos[0], burst_pos[1], burst_pos[2], burst_count],
                slice_meta: [cursor, slice_count, packed_ramps, flags],
            };
            cursor += slice_count;
        }
        self.last_burst_seq = newest_burst;
        self.active_slot_count = cursor;
        if cursor == 0 {
            return;
        }

        let resolved_kernels = collect_active_field_kernels(world);
        let mut kernel_gpu = [FieldKernelGpu::zeroed(); MAX_FIELD_KERNELS];
        for (i, k) in resolved_kernels.iter().take(MAX_FIELD_KERNELS).enumerate() {
            kernel_gpu[i] = FieldKernelGpu {
                pos_radius: [k.pos[0], k.pos[1], k.pos[2], k.radius],
                fwd_kind: [k.fwd[0], k.fwd[1], k.fwd[2], k.kind.as_u32() as f32],
                strength_lift_swirl_spd: [k.strength, k.lift, k.swirl, k.speed_factor],
            };
        }

        let sf = &world.spatial_field;
        let wind_dir = if sf.enabled {
            normalize_dir_xz(sf.direction_xz)
        } else {
            glam::Vec2::ZERO
        };
        let sim_uni = ParticleSimUniforms {
            dt_time_pad: [
                dt.clamp(0.001, 0.05),
                world.time,
                world.tilemap.width as f32,
                world.tilemap.height as f32,
            ],
            seed_counts: [
                self.sim_seed,
                self.step_index,
                gpu_emitters.len() as u32,
                resolved_kernels.len().min(MAX_FIELD_KERNELS) as u32,
            ],
            wind_params0: [
                wind_dir.x,
                wind_dir.y,
                sf.base_strength * sf.strength_scale,
                sf.wave_speed.max(0.25),
            ],
            wind_params1: [
                sf.origin_xz[0],
                sf.origin_xz[1],
                sf.gust_amp * sf.strength_scale,
                sf.gust_freq,
            ],
            tilemap_bounds: [
                0.0,
                0.0,
                world.tilemap.width.max(1) as f32,
                world.tilemap.height.max(1) as f32,
            ],
            gi_origin_voxel: [gi_origin[0], gi_origin[1], gi_origin[2], gi_voxel_size],
            gi_dims_enabled: [
                gi_dims[0] as f32,
                gi_dims[1] as f32,
                gi_dims[2] as f32,
                if world.style.voxel_gi.enabled { 1.0 } else { 0.0 },
            ],
        };

        queue.write_buffer(&self.emitter_buf, 0, bytemuck::cast_slice(&descs));
        queue.write_buffer(&self.kernel_buf, 0, bytemuck::cast_slice(&kernel_gpu));
        queue.write_buffer(&self.sim_uniform_buf, 0, bytemuck::bytes_of(&sim_uni));

        let wg_count = cursor.div_ceil(64);
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("pass0b_gpu_particles_sim"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.sim_pipeline);
            pass.set_bind_group(0, &self.sim_bg, &[]);
            pass.dispatch_workgroups(wg_count, 1, 1);
        }
        self.step_index = self.step_index.wrapping_add(1);
    }

    pub fn prepare_render_uniforms(
        &self,
        queue: &wgpu::Queue,
        view_proj: Mat4,
        virtual_w: u32,
        virtual_h: u32,
        world: &World,
        sun_dir: Vec3,
    ) {
        let night = world.settings.night;
        let uni = ParticleRenderUniforms {
            view_proj: view_proj.to_cols_array_2d(),
            screen_tod: [
                virtual_w as f32,
                virtual_h as f32,
                world.settings.effective_time_of_day(),
                0.62 * (1.0 - night) + 0.22 * night,
            ],
            sun_dir_pad: [sun_dir.x, sun_dir.y, sun_dir.z, night],
        };
        queue.write_buffer(&self.render_uniform_buf, 0, bytemuck::bytes_of(&uni));
    }

    pub fn draw<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) -> bool {
        if self.active_slot_count == 0 {
            return false;
        }
        pass.set_pipeline(&self.render_pipeline);
        pass.set_bind_group(0, &self.render_bg, &[]);
        pass.draw(0..6, 0..self.active_slot_count);
        true
    }
}

fn create_sim_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("gpu_particles_sim_bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: false },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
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
            wgpu::BindGroupLayoutEntry {
                binding: 5,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Uint,
                    view_dimension: wgpu::TextureViewDimension::D3,
                    multisampled: false,
                },
                count: None,
            },
        ],
    })
}

#[allow(clippy::too_many_arguments)]
fn create_sim_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uni: &wgpu::Buffer,
    particles: &wgpu::Buffer,
    emitters: &wgpu::Buffer,
    kernels: &wgpu::Buffer,
    tile_surface_view: &wgpu::TextureView,
    voxel_gi_occ_view: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("gpu_particles_sim_bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: uni.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: particles.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 2, resource: emitters.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 3, resource: kernels.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(tile_surface_view) },
            wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(voxel_gi_occ_view) },
        ],
    })
}

fn create_sim_pipeline(
    device: &wgpu::Device,
    bgl: &wgpu::BindGroupLayout,
    shader: &wgpu::ShaderModule,
) -> wgpu::ComputePipeline {
    let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("gpu_particles_sim_pl"),
        bind_group_layouts: &[bgl],
        push_constant_ranges: &[],
    });
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("pass0b_gpu_particles_sim_pipeline"),
        layout: Some(&pl),
        module: shader,
        entry_point: Some("cs_particles_sim"),
        compilation_options: Default::default(),
        cache: None,
    })
}

fn create_render_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("gpu_particles_render_bgl"),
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
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2Array,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    })
}

fn create_render_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uni: &wgpu::Buffer,
    particles: &wgpu::Buffer,
    palette_lut_view: &wgpu::TextureView,
    nearest_sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("gpu_particles_render_bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: uni.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: particles.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(palette_lut_view) },
            wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(nearest_sampler) },
        ],
    })
}

fn create_render_pipeline(
    device: &wgpu::Device,
    bgl: &wgpu::BindGroupLayout,
    shader: &wgpu::ShaderModule,
) -> wgpu::RenderPipeline {
    let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("gpu_particles_render_pl"),
        bind_group_layouts: &[bgl],
        push_constant_ranges: &[],
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("pass3_gpu_particles_render_pipeline"),
        layout: Some(&pl),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_particle"),
            buffers: &[],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_particle"),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba8Unorm,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: false,
            depth_compare: wgpu::CompareFunction::LessEqual,
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        multiview: None,
        cache: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_particle_struct_size_and_shaders_validate() {
        assert_eq!(std::mem::size_of::<GpuParticle>(), 64);
        crate::validate_wgsl_source("particles_sim.wgsl", include_str!("particles_sim.wgsl"))
            .expect("particles_sim.wgsl naga validation failed");
        crate::validate_wgsl_source(
            "particles_render.wgsl",
            include_str!("particles_render.wgsl"),
        )
        .expect("particles_render.wgsl naga validation failed");
    }
}
