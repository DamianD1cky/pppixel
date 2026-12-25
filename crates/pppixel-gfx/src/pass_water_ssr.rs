use bytemuck::{Pod, Zeroable};
use pppixel_core::{
    StyleDnaV5, ViewportTransform, WaterRipple, WaterZone25D, MAX_ACTIVE_RIPPLES,
    MAX_GERSTNER_WAVES,
};

use crate::gbuffer::StageGBuffer;

pub const MAX_WATER_ZONES: usize = 16;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct WaterUniforms {
    cam_params0: [f32; 4],
    cam_params1: [f32; 4],
    sun_dir_bloom: [f32; 4],
    sun_color_pad: [f32; 4],
    sky_ambient_pad: [f32; 4],
    counts: [u32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct GerstnerWaveGpu {
    dir_amp_len: [f32; 4],
    steep_speed: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct WaterZoneGpu {
    bounds_xy: [f32; 4],
    deep_color_z: [f32; 4],
    shallow_refl: [f32; 4],
    params: [f32; 4],
    waves: [GerstnerWaveGpu; MAX_GERSTNER_WAVES],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct WaterRippleGpu {
    origin_birth_amp: [f32; 4],
    wavelength_speed: [f32; 4],
}

pub struct WaterSsrPass {
    pipeline: wgpu::RenderPipeline,
    input_bgl: wgpu::BindGroupLayout,
    uniform_buf: wgpu::Buffer,
    zones_buf: wgpu::Buffer,
    ripples_buf: wgpu::Buffer,
    params_bg: wgpu::BindGroup,
    pub bloom_strength: f32,
}

impl WaterSsrPass {
    pub fn new(device: &wgpu::Device) -> Self {
        let params_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pass_water.params_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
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
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let input_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pass_water.input_bgl"),
            entries: &[
                tex_entry(0),
                tex_entry(1),
                tex_entry(2),
            ],
        });

        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pass_water.uniform_buf"),
            size: std::mem::size_of::<WaterUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let zones_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pass_water.zones_buf"),
            size: (MAX_WATER_ZONES * std::mem::size_of::<WaterZoneGpu>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let ripples_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pass_water.ripples_buf"),
            size: (MAX_ACTIVE_RIPPLES * std::mem::size_of::<WaterRippleGpu>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let params_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pass_water.params_bg"),
            layout: &params_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: zones_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: ripples_buf.as_entire_binding(),
                },
            ],
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shaders/water_ssr.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/water_ssr.wgsl").into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pass_water.layout"),
            bind_group_layouts: &[&params_bgl, &input_bgl],
            push_constant_ranges: &[],
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("pass_water.pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_fullscreen"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_water_ssr"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: StageGBuffer::STAGE_FINAL_FORMAT,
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
            input_bgl,
            uniform_buf,
            zones_buf,
            ripples_buf,
            params_bg,
            bloom_strength: 0.75,
        }
    }

    pub fn create_input_bind_group(
        &self,
        device: &wgpu::Device,
        gbuf: &StageGBuffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pass_water.input_bg"),
            layout: &self.input_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&gbuf.rt_lit_color_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&gbuf.rt_world_height_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&gbuf.rt_normal_mat_view),
                },
            ],
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn encode(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        gbuf: &StageGBuffer,
        input_bg: &wgpu::BindGroup,
        viewport: &ViewportTransform,
        style: &StyleDnaV5,
        zones: &[WaterZone25D],
        ripples: &[WaterRipple],
        time_sec: f32,
    ) -> u32 {
        let grade = style.active_grade();
        let num_zones = zones.len().min(MAX_WATER_ZONES);
        let num_ripples = ripples.len().min(MAX_ACTIVE_RIPPLES);

        let uniforms = WaterUniforms {
            cam_params0: [
                viewport.config.virtual_width as f32,
                viewport.config.virtual_height as f32,
                viewport.camera.cam_snap_px.x as f32,
                viewport.camera.cam_snap_px.y as f32,
            ],
            cam_params1: [
                viewport.config.pixels_per_unit,
                viewport.config.foreshorten_y,
                viewport.config.height_scale_y,
                time_sec,
            ],
            sun_dir_bloom: [
                grade.sun_dir[0],
                grade.sun_dir[1],
                grade.sun_dir[2],
                self.bloom_strength,
            ],
            sun_color_pad: [
                grade.sun_color[0],
                grade.sun_color[1],
                grade.sun_color[2],
                0.0,
            ],
            sky_ambient_pad: [
                grade.ambient_color[0] * grade.ambient_intensity * 0.75,
                grade.ambient_color[1] * grade.ambient_intensity * 0.85,
                grade.ambient_color[2] * grade.ambient_intensity * 1.15,
                0.0,
            ],
            counts: [num_zones as u32, num_ripples as u32, 0, 0],
        };
        queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&uniforms));

        if num_zones > 0 {
            let mut gpu_zones = Vec::with_capacity(num_zones);
            for z in zones.iter().take(num_zones) {
                let mut waves = [GerstnerWaveGpu::zeroed(); MAX_GERSTNER_WAVES];
                let wc = z.waves.len().min(MAX_GERSTNER_WAVES);
                for (i, w) in z.waves.iter().take(wc).enumerate() {
                    waves[i] = GerstnerWaveGpu {
                        dir_amp_len: [w.dir_xy[0], w.dir_xy[1], w.amplitude, w.wavelength],
                        steep_speed: [w.steepness, w.speed, 0.0, 0.0],
                    };
                }
                gpu_zones.push(WaterZoneGpu {
                    bounds_xy: [z.min_xy[0], z.min_xy[1], z.max_xy[0], z.max_xy[1]],
                    deep_color_z: [
                        z.deep_color_rgb[0],
                        z.deep_color_rgb[1],
                        z.deep_color_rgb[2],
                        z.water_z,
                    ],
                    shallow_refl: [
                        z.shallow_color_rgb[0],
                        z.shallow_color_rgb[1],
                        z.shallow_color_rgb[2],
                        z.reflection_intensity,
                    ],
                    params: [
                        z.reflection_vertical_scale,
                        z.foam_shore_width,
                        wc as f32,
                        0.0,
                    ],
                    waves,
                });
            }
            queue.write_buffer(&self.zones_buf, 0, bytemuck::cast_slice(&gpu_zones));
        }

        if num_ripples > 0 {
            let mut gpu_ripples = Vec::with_capacity(num_ripples);
            for r in ripples.iter().take(num_ripples) {
                gpu_ripples.push(WaterRippleGpu {
                    origin_birth_amp: [r.origin_xy[0], r.origin_xy[1], r.birth_time, r.amplitude],
                    wavelength_speed: [r.wavelength, r.speed, 0.0, 0.0],
                });
            }
            queue.write_buffer(&self.ripples_buf, 0, bytemuck::cast_slice(&gpu_ripples));
        }

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("pass4.water_ssr_bloom"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &gbuf.rt_stage_final_view,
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
        pass.set_bind_group(0, &self.params_bg, &[]);
        pass.set_bind_group(1, input_bg, &[]);
        pass.draw(0..3, 0..1);
        1
    }
}

fn tex_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}
