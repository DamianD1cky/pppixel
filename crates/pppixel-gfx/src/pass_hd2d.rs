use std::collections::HashMap;
use std::f32::consts::TAU;
use std::path::Path;

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use pppixel_core::{
    AssetRegistry, EngineResult, Facing8, MultiLayerTileMap, PointLight25D, SimWorld, StyleDnaV5,
    SurfaceEncoding, ViewportTransform, WaterRipple, WaterZone25D, MAX_ACTIVE_RIPPLES,
    MAX_GERSTNER_WAVES,
};

use crate::atlas_gpu::GpuAtlasManager;
use crate::gbuffer::{pack_entity_id, StageGBuffer, LAYER_TAG_BODY};
use crate::mesh_3d::{
    build_hd2d_material_layers, build_hd2d_scene_meshes, is_billboard_character, load_gltf_or_glb,
    sample_hd2d_ground_z, CpuMesh3D, Vertex3D, MAT_LAYER_COUNT, MAT_TEX_SIZE,
};
use crate::ocean_lut::{build_ocean_currents_rgba8, OCEAN_CURRENTS_SIZE};
use crate::pass_water_ssr::MAX_WATER_ZONES;
use crate::vox_loader::{load_vox_mesh, VoxLoadOptions};

#[derive(Debug, Clone)]
pub struct PlacedMesh3D {
    pub mesh: CpuMesh3D,
    pub transform: Mat4,
    pub entity_id: u32,
}

pub const SHADOW_MAP_SIZE: u32 = 2048;
pub const MAX_POINT_LIGHTS_3D: usize = 32;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct ShadowUniforms {
    light_view_proj: [[f32; 4]; 4],
    cam_right_pad: [f32; 4],
    billboard_up_pad: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Camera3DUniforms {
    view_proj: [[f32; 4]; 4],
    inv_view_proj: [[f32; 4]; 4],
    cam_right: [f32; 4],
    billboard_up: [f32; 4],
    cam_forward: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct BillboardInstanceGpu {
    world_base_size: [f32; 4],
    height_flip_flags: [f32; 4],
    atlas_rect: [u32; 4],
    page_enc_id: [u32; 4],
}

impl BillboardInstanceGpu {
    fn vertex_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRS: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
            0 => Float32x4,
            1 => Float32x4,
            2 => Uint32x4,
            3 => Uint32x4,
        ];
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &ATTRS,
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Hd2DLightingUniforms {
    inv_view_proj: [[f32; 4]; 4],
    light_view_proj: [[f32; 4]; 4],
    cam_eye_fog: [f32; 4],
    sun_dir_intensity: [f32; 4],
    sun_color_pad: [f32; 4],
    ambient_color_intensity: [f32; 4],
    shadow_tint_pad: [f32; 4],
    stage_size_lights: [f32; 4],
    shimmer_studio: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct MaterialTableGpu {
    mats: [[f32; 4]; 256],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct MaterialOutlineTableGpu {
    mats: [[f32; 4]; 256],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct PointLight3DGpu {
    pos_radius: [f32; 4],
    color_intensity: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct PointLights3DUniforms {
    lights: [PointLight3DGpu; MAX_POINT_LIGHTS_3D],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Water3DUniforms {
    inv_view_proj: [[f32; 4]; 4],
    view_proj: [[f32; 4]; 4],
    cam_eye_time: [f32; 4],
    sun_dir_bloom: [f32; 4],
    sun_color_pad: [f32; 4],
    sky_ambient_pad: [f32; 4],
    semantic_outline_pad: [f32; 4],
    mood_params: [f32; 4],
    counts: [u32; 4],
}

struct SsGBuffer {
    width: u32,
    height: u32,
    _albedo: wgpu::Texture,
    albedo_view: wgpu::TextureView,
    _normal_mat: wgpu::Texture,
    normal_mat_view: wgpu::TextureView,
    _world_height: wgpu::Texture,
    world_height_view: wgpu::TextureView,
    _entity_id: wgpu::Texture,
    entity_id_view: wgpu::TextureView,
    _depth: wgpu::Texture,
    depth_view: wgpu::TextureView,
}

impl SsGBuffer {
    fn new(device: &wgpu::Device, stage_w: u32, stage_h: u32) -> Self {
        let width = (stage_w.max(2)) * 2;
        let height = (stage_h.max(2)) * 2;
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let make = |label: &str, format: wgpu::TextureFormat| {
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            });
            let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
            (tex, view)
        };
        let (_albedo, albedo_view) = make("hd2d.ss_albedo", StageGBuffer::ALBEDO_FORMAT);
        let (_normal_mat, normal_mat_view) =
            make("hd2d.ss_normal_mat", StageGBuffer::NORMAL_MAT_FORMAT);
        let (_world_height, world_height_view) =
            make("hd2d.ss_world_height", StageGBuffer::WORLD_HEIGHT_FORMAT);
        let (_entity_id, entity_id_view) = make("hd2d.ss_entity_id", StageGBuffer::ENTITY_ID_FORMAT);
        let (_depth, depth_view) = make("hd2d.ss_depth", StageGBuffer::DEPTH_FORMAT);
        Self {
            width,
            height,
            _albedo,
            albedo_view,
            _normal_mat,
            normal_mat_view,
            _world_height,
            world_height_view,
            _entity_id,
            entity_id_view,
            _depth,
            depth_view,
        }
    }

    fn vram_bytes(&self) -> u64 {
        let px = (self.width as u64) * (self.height as u64);
        // albedo(4) + normal_mat(4) + world_height(2) + entity_id(4) + depth(4) = 18 B/px
        px * 18
    }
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
    ocean_pixel: [f32; 4],
    ocean_surf: [f32; 4],
    waves: [GerstnerWaveGpu; MAX_GERSTNER_WAVES],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct WaterRippleGpu {
    origin_birth_amp: [f32; 4],
    wavelength_speed: [f32; 4],
}

pub struct Hd2DPass {
    // Shadow pass
    shadow_mesh_pipeline: wgpu::RenderPipeline,
    shadow_billboard_pipeline: wgpu::RenderPipeline,
    shadow_uniform_buf: wgpu::Buffer,
    shadow_uniform_bg: wgpu::BindGroup,
    _shadow_tex: wgpu::Texture,
    shadow_view: wgpu::TextureView,
    shadow_sampler: wgpu::Sampler,

    // 3D G-Buffer pass (meshes + 2D character billboards)
    gbuf_mesh_pipeline: wgpu::RenderPipeline,
    gbuf_billboard_pipeline: wgpu::RenderPipeline,
    cam_uniform_buf: wgpu::Buffer,
    cam_uniform_bg: wgpu::BindGroup,
    mat_albedo_tex: wgpu::Texture,
    mat_aux_tex: wgpu::Texture,
    mat_bg: wgpu::BindGroup,
    mat_uploaded: bool,

    // 2x Supersampled G-Buffer + Detail-Preserving Resolve pass
    ss_gbuf: SsGBuffer,
    resolve_pipeline: wgpu::RenderPipeline,
    resolve_input_bgl: wgpu::BindGroupLayout,
    resolve_input_bg: wgpu::BindGroup,

    // 3D Deferred Lighting + Shadow + SSAO pass
    lit_pipeline: wgpu::RenderPipeline,
    lit_uniform_buf: wgpu::Buffer,
    lit_mat_buf: wgpu::Buffer,
    lit_lights_buf: wgpu::Buffer,
    lit_params_bg: wgpu::BindGroup,
    lit_gbuf_bgl: wgpu::BindGroupLayout,
    lit_gbuf_bg: wgpu::BindGroup,

    // 3D Water SSR + Bloom + Tonemap pass
    water_pipeline: wgpu::RenderPipeline,
    water_uniform_buf: wgpu::Buffer,
    water_zones_buf: wgpu::Buffer,
    water_ripples_buf: wgpu::Buffer,
    water_mat_outlines_buf: wgpu::Buffer,
    water_params_bg: wgpu::BindGroup,
    water_input_bgl: wgpu::BindGroupLayout,
    water_input_bg: wgpu::BindGroup,
    ocean_currents_tex: wgpu::Texture,
    ocean_currents_view: wgpu::TextureView,
    ocean_currents_sampler: wgpu::Sampler,
    ocean_uploaded: bool,

    // Dynamic GPU buffers
    mesh_vb: wgpu::Buffer,
    mesh_vb_cap: usize,
    mesh_ib: wgpu::Buffer,
    mesh_ib_cap: usize,
    billboard_buf: wgpu::Buffer,
    billboard_cap: usize,

    pub custom_meshes: HashMap<String, CpuMesh3D>,
    pub extra_meshes: Vec<PlacedMesh3D>,
    pub skip_procedural_scene: bool,
    pub supersample_2x: bool,
    pub bloom_strength: f32,
    pub outline_strength: f32,
    pub fog_density: f32,
    pub shimmer_strength: f32,
    pub shimmer_speed: f32,
    pub studio_backdrop: bool,
}

impl Hd2DPass {
    pub fn new(
        device: &wgpu::Device,
        atlas_bgl: &wgpu::BindGroupLayout,
        gbuf: &StageGBuffer,
    ) -> Self {
        // 1. Shadow Map texture + comparison sampler
        let shadow_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("hd2d.shadow_map"),
            size: wgpu::Extent3d {
                width: SHADOW_MAP_SIZE,
                height: SHADOW_MAP_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let shadow_view = shadow_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("hd2d.shadow_sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });

        // 2. Shadow pipelines
        let shadow_uniform_bgl =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("hd2d.shadow_uniform_bgl"),
                entries: &[uniform_entry(0, wgpu::ShaderStages::VERTEX)],
            });
        let shadow_uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("hd2d.shadow_uniform_buf"),
            size: std::mem::size_of::<ShadowUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shadow_uniform_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("hd2d.shadow_uniform_bg"),
            layout: &shadow_uniform_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: shadow_uniform_buf.as_entire_binding(),
            }],
        });
        let shadow_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shaders/hd2d_shadow.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/hd2d_shadow.wgsl").into()),
        });
        let shadow_mesh_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("hd2d.shadow_mesh_layout"),
            bind_group_layouts: &[&shadow_uniform_bgl],
            push_constant_ranges: &[],
        });
        let shadow_mesh_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("hd2d.shadow_mesh_pipeline"),
            layout: Some(&shadow_mesh_layout),
            vertex: wgpu::VertexState {
                module: &shadow_shader,
                entry_point: Some("vs_mesh_shadow"),
                buffers: &[Vertex3D::vertex_buffer_layout()],
                compilation_options: Default::default(),
            },
            fragment: None,
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::LessEqual,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState {
                    constant: 2,
                    slope_scale: 1.5,
                    clamp: 0.0,
                },
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let shadow_bb_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("hd2d.shadow_bb_layout"),
            bind_group_layouts: &[&shadow_uniform_bgl, atlas_bgl],
            push_constant_ranges: &[],
        });
        let shadow_billboard_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("hd2d.shadow_billboard_pipeline"),
                layout: Some(&shadow_bb_layout),
                vertex: wgpu::VertexState {
                    module: &shadow_shader,
                    entry_point: Some("vs_billboard_shadow"),
                    buffers: &[BillboardInstanceGpu::vertex_buffer_layout()],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shadow_shader,
                    entry_point: Some("fs_billboard_shadow"),
                    targets: &[],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: true,
                    depth_compare: wgpu::CompareFunction::LessEqual,
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState {
                        constant: 2,
                        slope_scale: 1.0,
                        clamp: 0.0,
                    },
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            });

        // 3. 3D Pixel Material Texture2DArray (64x64 x 22)
        let mat_extent = wgpu::Extent3d {
            width: MAT_TEX_SIZE,
            height: MAT_TEX_SIZE,
            depth_or_array_layers: MAT_LAYER_COUNT,
        };
        let mat_albedo_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("hd2d.mat_albedo_array"),
            size: mat_extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let mat_aux_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("hd2d.mat_aux_array"),
            size: mat_extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let mat_albedo_view = mat_albedo_tex.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let mat_aux_view = mat_aux_tex.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let mat_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("hd2d.mat_nearest_repeat"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        let cam_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("hd2d.cam_bgl"),
            entries: &[uniform_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT)],
        });
        let cam_uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("hd2d.cam_uniform_buf"),
            size: std::mem::size_of::<Camera3DUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let cam_uniform_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("hd2d.cam_uniform_bg"),
            layout: &cam_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: cam_uniform_buf.as_entire_binding(),
            }],
        });

        let mat_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("hd2d.mat_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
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
        let mat_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("hd2d.mat_bg"),
            layout: &mat_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&mat_albedo_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&mat_aux_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&mat_sampler),
                },
            ],
        });

        let gbuf_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shaders/hd2d_gbuffer.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/hd2d_gbuffer.wgsl").into()),
        });
        let gbuf_targets = [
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
        ];
        let gbuf_depth = Some(wgpu::DepthStencilState {
            format: StageGBuffer::DEPTH_FORMAT,
            depth_write_enabled: true,
            depth_compare: wgpu::CompareFunction::LessEqual,
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        });

        let gbuf_mesh_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("hd2d.gbuf_mesh_layout"),
            bind_group_layouts: &[&cam_bgl, &mat_bgl],
            push_constant_ranges: &[],
        });
        let gbuf_mesh_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("hd2d.gbuf_mesh_pipeline"),
            layout: Some(&gbuf_mesh_layout),
            vertex: wgpu::VertexState {
                module: &gbuf_shader,
                entry_point: Some("vs_mesh"),
                buffers: &[Vertex3D::vertex_buffer_layout()],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &gbuf_shader,
                entry_point: Some("fs_mesh"),
                targets: &gbuf_targets,
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: Some(wgpu::Face::Back),
                front_face: wgpu::FrontFace::Ccw,
                ..Default::default()
            },
            depth_stencil: gbuf_depth.clone(),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let gbuf_bb_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("hd2d.gbuf_bb_layout"),
            bind_group_layouts: &[&cam_bgl, &mat_bgl, atlas_bgl],
            push_constant_ranges: &[],
        });
        let gbuf_billboard_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("hd2d.gbuf_billboard_pipeline"),
                layout: Some(&gbuf_bb_layout),
                vertex: wgpu::VertexState {
                    module: &gbuf_shader,
                    entry_point: Some("vs_billboard"),
                    buffers: &[BillboardInstanceGpu::vertex_buffer_layout()],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &gbuf_shader,
                    entry_point: Some("fs_billboard"),
                    targets: &gbuf_targets,
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: gbuf_depth.clone(),
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            });

        // 3.5. 2x Supersampled G-Buffer + Feature-Priority Resolve pipeline
        let ss_gbuf = SsGBuffer::new(device, gbuf.width, gbuf.height);
        let resolve_input_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("hd2d.resolve_input_bgl"),
            entries: &[
                tex_2d_entry(0, wgpu::TextureSampleType::Float { filterable: false }),
                tex_2d_entry(1, wgpu::TextureSampleType::Float { filterable: false }),
                tex_2d_entry(2, wgpu::TextureSampleType::Float { filterable: false }),
                tex_2d_entry(3, wgpu::TextureSampleType::Uint),
                tex_2d_entry(4, wgpu::TextureSampleType::Depth),
            ],
        });
        let resolve_input_bg = create_resolve_input_bg(device, &resolve_input_bgl, &ss_gbuf);
        let resolve_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shaders/hd2d_resolve.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/hd2d_resolve.wgsl").into()),
        });
        let resolve_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("hd2d.resolve_layout"),
            bind_group_layouts: &[&resolve_input_bgl],
            push_constant_ranges: &[],
        });
        let resolve_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("hd2d.resolve_pipeline"),
            layout: Some(&resolve_layout),
            vertex: wgpu::VertexState {
                module: &resolve_shader,
                entry_point: Some("vs_fullscreen"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &resolve_shader,
                entry_point: Some("fs_resolve_2x"),
                targets: &gbuf_targets,
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: StageGBuffer::DEPTH_FORMAT,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::Always,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        // 4. 3D Deferred Lighting + Shadow + Contact AO pipeline
        let lit_params_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("hd2d.lit_params_bgl"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::FRAGMENT),
                uniform_entry(1, wgpu::ShaderStages::FRAGMENT),
                uniform_entry(2, wgpu::ShaderStages::FRAGMENT),
            ],
        });
        let lit_gbuf_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("hd2d.lit_gbuf_bgl"),
            entries: &[
                tex_2d_entry(0, wgpu::TextureSampleType::Float { filterable: false }),
                tex_2d_entry(1, wgpu::TextureSampleType::Float { filterable: false }),
                tex_2d_entry(2, wgpu::TextureSampleType::Float { filterable: false }),
                tex_2d_entry(3, wgpu::TextureSampleType::Depth),
                tex_2d_entry(4, wgpu::TextureSampleType::Depth),
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                    count: None,
                },
            ],
        });
        let lit_uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("hd2d.lit_uniform_buf"),
            size: std::mem::size_of::<Hd2DLightingUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let lit_mat_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("hd2d.lit_mat_buf"),
            size: std::mem::size_of::<MaterialTableGpu>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let lit_lights_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("hd2d.lit_lights_buf"),
            size: std::mem::size_of::<PointLights3DUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let lit_params_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("hd2d.lit_params_bg"),
            layout: &lit_params_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: lit_uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: lit_mat_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: lit_lights_buf.as_entire_binding(),
                },
            ],
        });
        let lit_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shaders/hd2d_lighting.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/hd2d_lighting.wgsl").into()),
        });
        let lit_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("hd2d.lit_layout"),
            bind_group_layouts: &[&lit_params_bgl, &lit_gbuf_bgl],
            push_constant_ranges: &[],
        });
        let lit_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("hd2d.lit_pipeline"),
            layout: Some(&lit_layout),
            vertex: wgpu::VertexState {
                module: &lit_shader,
                entry_point: Some("vs_fullscreen"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &lit_shader,
                entry_point: Some("fs_lighting_3d"),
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

        // 5. 3D Water SSR + Emissive Bloom + ACES Tonemap pipeline
        let ocean_currents_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("hd2d.ocean_currents_512"),
            size: wgpu::Extent3d {
                width: OCEAN_CURRENTS_SIZE,
                height: OCEAN_CURRENTS_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let ocean_currents_view =
            ocean_currents_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let ocean_currents_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("hd2d.ocean_currents_sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        let water_params_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("hd2d.water_params_bgl"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::FRAGMENT),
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
                uniform_entry(3, wgpu::ShaderStages::FRAGMENT),
                uniform_entry(4, wgpu::ShaderStages::FRAGMENT),
            ],
        });
        let water_input_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("hd2d.water_input_bgl"),
            entries: &[
                tex_2d_entry(0, wgpu::TextureSampleType::Float { filterable: false }),
                tex_2d_entry(1, wgpu::TextureSampleType::Depth),
                tex_2d_entry(2, wgpu::TextureSampleType::Float { filterable: false }),
                tex_2d_entry(3, wgpu::TextureSampleType::Uint),
                tex_2d_entry(4, wgpu::TextureSampleType::Float { filterable: true }),
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let water_uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("hd2d.water_uniform_buf"),
            size: std::mem::size_of::<Water3DUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let water_zones_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("hd2d.water_zones_buf"),
            size: (MAX_WATER_ZONES * std::mem::size_of::<WaterZoneGpu>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let water_ripples_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("hd2d.water_ripples_buf"),
            size: (MAX_ACTIVE_RIPPLES * std::mem::size_of::<WaterRippleGpu>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let water_mat_outlines_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("hd2d.water_mat_outlines_buf"),
            size: std::mem::size_of::<MaterialOutlineTableGpu>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let water_params_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("hd2d.water_params_bg"),
            layout: &water_params_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: water_uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: water_zones_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: water_ripples_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: water_mat_outlines_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: lit_lights_buf.as_entire_binding(),
                },
            ],
        });
        let water_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shaders/hd2d_water_post.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/hd2d_water_post.wgsl").into()),
        });
        let water_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("hd2d.water_layout"),
            bind_group_layouts: &[&water_params_bgl, &water_input_bgl],
            push_constant_ranges: &[],
        });
        let water_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("hd2d.water_pipeline"),
            layout: Some(&water_layout),
            vertex: wgpu::VertexState {
                module: &water_shader,
                entry_point: Some("vs_fullscreen"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &water_shader,
                entry_point: Some("fs_water_post_3d"),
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

        let lit_gbuf_bg = create_lit_gbuf_bg(device, &lit_gbuf_bgl, gbuf, &shadow_view, &shadow_sampler);
        let water_input_bg = create_water_input_bg(
            device,
            &water_input_bgl,
            gbuf,
            &ocean_currents_view,
            &ocean_currents_sampler,
        );

        let init_vcap = 16_384usize;
        let init_icap = 32_768usize;
        let init_bcap = 128usize;
        let mesh_vb = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("hd2d.mesh_vb"),
            size: (init_vcap * std::mem::size_of::<Vertex3D>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mesh_ib = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("hd2d.mesh_ib"),
            size: (init_icap * std::mem::size_of::<u32>()) as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let billboard_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("hd2d.billboard_buf"),
            size: (init_bcap * std::mem::size_of::<BillboardInstanceGpu>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            shadow_mesh_pipeline,
            shadow_billboard_pipeline,
            shadow_uniform_buf,
            shadow_uniform_bg,
            _shadow_tex: shadow_tex,
            shadow_view,
            shadow_sampler,
            gbuf_mesh_pipeline,
            gbuf_billboard_pipeline,
            cam_uniform_buf,
            cam_uniform_bg,
            mat_albedo_tex,
            mat_aux_tex,
            mat_bg,
            mat_uploaded: false,
            ss_gbuf,
            resolve_pipeline,
            resolve_input_bgl,
            resolve_input_bg,
            lit_pipeline,
            lit_uniform_buf,
            lit_mat_buf,
            lit_lights_buf,
            lit_params_bg,
            lit_gbuf_bgl,
            lit_gbuf_bg,
            water_pipeline,
            water_uniform_buf,
            water_zones_buf,
            water_ripples_buf,
            water_mat_outlines_buf,
            water_params_bg,
            water_input_bgl,
            water_input_bg,
            ocean_currents_tex,
            ocean_currents_view,
            ocean_currents_sampler,
            ocean_uploaded: false,
            mesh_vb,
            mesh_vb_cap: init_vcap,
            mesh_ib,
            mesh_ib_cap: init_icap,
            billboard_buf,
            billboard_cap: init_bcap,
            custom_meshes: HashMap::new(),
            extra_meshes: Vec::new(),
            skip_procedural_scene: false,
            supersample_2x: true,
            bloom_strength: 0.72,
            outline_strength: 0.85,
            fog_density: 0.012,
            shimmer_strength: 0.0,
            shimmer_speed: 0.35,
            studio_backdrop: false,
        }
    }

    pub fn rebind_gbuffer(&mut self, device: &wgpu::Device, gbuf: &StageGBuffer) {
        let want_w = gbuf.width.max(2) * 2;
        let want_h = gbuf.height.max(2) * 2;
        if self.ss_gbuf.width != want_w || self.ss_gbuf.height != want_h {
            self.ss_gbuf = SsGBuffer::new(device, gbuf.width, gbuf.height);
            self.resolve_input_bg =
                create_resolve_input_bg(device, &self.resolve_input_bgl, &self.ss_gbuf);
        }
        self.lit_gbuf_bg = create_lit_gbuf_bg(
            device,
            &self.lit_gbuf_bgl,
            gbuf,
            &self.shadow_view,
            &self.shadow_sampler,
        );
        self.water_input_bg = create_water_input_bg(
            device,
            &self.water_input_bgl,
            gbuf,
            &self.ocean_currents_view,
            &self.ocean_currents_sampler,
        );
    }

    pub fn register_gltf_mesh(&mut self, key: impl Into<String>, path: &Path) -> EngineResult<()> {
        let mesh = load_gltf_or_glb(path, 0, 0)?;
        self.custom_meshes.insert(key.into(), mesh);
        Ok(())
    }

    pub fn register_vox_mesh(
        &mut self,
        key: impl Into<String>,
        path: &Path,
        opts: &VoxLoadOptions,
    ) -> EngineResult<()> {
        let mesh = load_vox_mesh(path, opts)?;
        self.custom_meshes.insert(key.into(), mesh);
        Ok(())
    }

    pub fn vram_bytes(&self) -> u64 {
        let shadow_bytes = (SHADOW_MAP_SIZE as u64) * (SHADOW_MAP_SIZE as u64) * 4;
        let mat_bytes =
            (MAT_TEX_SIZE as u64) * (MAT_TEX_SIZE as u64) * (MAT_LAYER_COUNT as u64) * 4 * 2;
        let ocean_bytes = (OCEAN_CURRENTS_SIZE as u64) * (OCEAN_CURRENTS_SIZE as u64) * 4;
        shadow_bytes + mat_bytes + ocean_bytes + self.ss_gbuf.vram_bytes()
    }

    fn ensure_material_atlas_uploaded(&mut self, queue: &wgpu::Queue) {
        if !self.ocean_uploaded {
            let ocean_rgba = build_ocean_currents_rgba8();
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.ocean_currents_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &ocean_rgba,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(OCEAN_CURRENTS_SIZE * 4),
                    rows_per_image: Some(OCEAN_CURRENTS_SIZE),
                },
                wgpu::Extent3d {
                    width: OCEAN_CURRENTS_SIZE,
                    height: OCEAN_CURRENTS_SIZE,
                    depth_or_array_layers: 1,
                },
            );
            self.ocean_uploaded = true;
        }
        if self.mat_uploaded {
            return;
        }
        let (albedo, aux) = build_hd2d_material_layers();
        let extent = wgpu::Extent3d {
            width: MAT_TEX_SIZE,
            height: MAT_TEX_SIZE,
            depth_or_array_layers: MAT_LAYER_COUNT,
        };
        let layout = wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(MAT_TEX_SIZE * 4),
            rows_per_image: Some(MAT_TEX_SIZE),
        };
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.mat_albedo_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &albedo,
            layout,
            extent,
        );
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.mat_aux_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &aux,
            layout,
            extent,
        );
        self.mat_uploaded = true;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        gbuf: &StageGBuffer,
        atlas: &GpuAtlasManager,
        viewport: &ViewportTransform,
        tilemap: &MultiLayerTileMap,
        sim: &SimWorld,
        registry: &AssetRegistry,
        style: &StyleDnaV5,
        lights: &[PointLight25D],
        water_zones: &[WaterZone25D],
        ripples: &[WaterRipple],
        time_sec: f32,
    ) -> (u32, u32) {
        let Some(persp) = viewport.perspective else {
            return (0, 0);
        };
        self.ensure_material_atlas_uploaded(queue);

        // 1. Build 3D multi-face scene geometry + 2D character sprite billboards
        let mut cpu_mesh = if self.skip_procedural_scene {
            CpuMesh3D::new()
        } else {
            build_hd2d_scene_meshes(tilemap, sim, &self.custom_meshes)
        };
        for placed in &self.extra_meshes {
            cpu_mesh.append_transformed(&placed.mesh, placed.transform, Some(placed.entity_id));
        }
        let billboards = collect_character_billboards(viewport, tilemap, sim, registry, atlas);

        if cpu_mesh.vertices.len() > self.mesh_vb_cap {
            let cap = cpu_mesh.vertices.len().next_power_of_two();
            self.mesh_vb = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("hd2d.mesh_vb"),
                size: (cap * std::mem::size_of::<Vertex3D>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.mesh_vb_cap = cap;
        }
        if cpu_mesh.indices.len() > self.mesh_ib_cap {
            let cap = cpu_mesh.indices.len().next_power_of_two();
            self.mesh_ib = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("hd2d.mesh_ib"),
                size: (cap * std::mem::size_of::<u32>()) as u64,
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.mesh_ib_cap = cap;
        }
        if billboards.len() > self.billboard_cap {
            let cap = billboards.len().next_power_of_two();
            self.billboard_buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("hd2d.billboard_buf"),
                size: (cap * std::mem::size_of::<BillboardInstanceGpu>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.billboard_cap = cap;
        }

        if !cpu_mesh.vertices.is_empty() {
            queue.write_buffer(&self.mesh_vb, 0, bytemuck::cast_slice(&cpu_mesh.vertices));
        }
        if !cpu_mesh.indices.is_empty() {
            queue.write_buffer(&self.mesh_ib, 0, bytemuck::cast_slice(&cpu_mesh.indices));
        }
        if !billboards.is_empty() {
            queue.write_buffer(&self.billboard_buf, 0, bytemuck::cast_slice(&billboards));
        }

        // 2. Compute camera & directional sun shadow matrices
        let grade = style.active_grade();
        // Convert engine sun_dir [x=East, y=South, z=Up] -> Y-up render space [x, z, y]
        let sun_dir = Vec3::new(grade.sun_dir[0], grade.sun_dir[2].max(0.22), grade.sun_dir[1])
            .normalize();
        let shadow_center = Vec3::new(persp.target.x, 0.8, persp.target.z);
        let cam_dist = (persp.eye - persp.target).length().max(12.0);
        let shadow_r = (cam_dist * 0.88).clamp(18.0, 36.0);
        let light_eye = shadow_center + sun_dir * (shadow_r * 1.65);
        let light_up = if sun_dir.y.abs() > 0.95 { Vec3::Z } else { Vec3::Y };
        let light_view = Mat4::look_at_rh(light_eye, shadow_center, light_up);
        let light_proj = Mat4::orthographic_rh(
            -shadow_r,
            shadow_r,
            -shadow_r * 0.85,
            shadow_r * 0.85,
            0.5,
            shadow_r * 4.0,
        );
        let light_view_proj = light_proj * light_view;

        // Classic HD-2D upright billboard basis: horizontal right = camera right,
        // up tilted ~12 deg toward camera so pixel art stays crisp at 45-50 deg pitch!
        let cam_right = Vec3::new(persp.right.x, 0.0, persp.right.z).normalize_or_zero();
        let cam_right = if cam_right.length_squared() > 0.01 {
            cam_right
        } else {
            Vec3::X
        };
        let billboard_up = (Vec3::Y - persp.forward * 0.20).normalize();

        let shadow_u = ShadowUniforms {
            light_view_proj: light_view_proj.to_cols_array_2d(),
            cam_right_pad: [cam_right.x, cam_right.y, cam_right.z, 0.0],
            billboard_up_pad: [billboard_up.x, billboard_up.y, billboard_up.z, 0.0],
        };
        queue.write_buffer(&self.shadow_uniform_buf, 0, bytemuck::bytes_of(&shadow_u));

        let cam_u = Camera3DUniforms {
            view_proj: persp.view_proj.to_cols_array_2d(),
            inv_view_proj: persp.inv_view_proj.to_cols_array_2d(),
            cam_right: [cam_right.x, cam_right.y, cam_right.z, 0.0],
            billboard_up: [billboard_up.x, billboard_up.y, billboard_up.z, 0.0],
            cam_forward: [persp.forward.x, persp.forward.y, persp.forward.z, 0.0],
        };
        queue.write_buffer(&self.cam_uniform_buf, 0, bytemuck::bytes_of(&cam_u));

        let mut draws = 0u32;

        // ─── Pass A: Directional 3D Shadow Map (2048x2048 Depth32Float) ──────
        {
            let mut spass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("hd2d.pass_shadow_map"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.shadow_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            if !cpu_mesh.indices.is_empty() {
                spass.set_pipeline(&self.shadow_mesh_pipeline);
                spass.set_bind_group(0, &self.shadow_uniform_bg, &[]);
                spass.set_vertex_buffer(0, self.mesh_vb.slice(..));
                spass.set_index_buffer(self.mesh_ib.slice(..), wgpu::IndexFormat::Uint32);
                spass.draw_indexed(0..cpu_mesh.indices.len() as u32, 0, 0..1);
                draws += 1;
            }
            if !billboards.is_empty() {
                spass.set_pipeline(&self.shadow_billboard_pipeline);
                spass.set_bind_group(0, &self.shadow_uniform_bg, &[]);
                spass.set_bind_group(1, &atlas.bind_group, &[]);
                spass.set_vertex_buffer(0, self.billboard_buf.slice(..));
                spass.draw(0..6, 0..billboards.len() as u32);
                draws += 1;
            }
        }

        // ─── Pass B: 3D Multi-Face Meshes + 2D Upright Character Billboards -> G-Buffer ───
        {
            let (albedo_v, normal_v, height_v, eid_v, depth_v) = if self.supersample_2x {
                (
                    &self.ss_gbuf.albedo_view,
                    &self.ss_gbuf.normal_mat_view,
                    &self.ss_gbuf.world_height_view,
                    &self.ss_gbuf.entity_id_view,
                    &self.ss_gbuf.depth_view,
                )
            } else {
                (
                    &gbuf.rt_albedo_view,
                    &gbuf.rt_normal_mat_view,
                    &gbuf.rt_world_height_view,
                    &gbuf.rt_entity_id_view,
                    &gbuf.depth_view,
                )
            };
            let mut gpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("hd2d.pass_gbuffer_3d"),
                color_attachments: &[
                    Some(wgpu::RenderPassColorAttachment {
                        view: albedo_v,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: normal_v,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: 0.5,
                                g: 0.5,
                                b: 0.0,
                                a: 0.0,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: height_v,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: -4.0,
                                g: 0.0,
                                b: 0.0,
                                a: 0.0,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: eid_v,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                ],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth_v,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            if !cpu_mesh.indices.is_empty() {
                gpass.set_pipeline(&self.gbuf_mesh_pipeline);
                gpass.set_bind_group(0, &self.cam_uniform_bg, &[]);
                gpass.set_bind_group(1, &self.mat_bg, &[]);
                gpass.set_vertex_buffer(0, self.mesh_vb.slice(..));
                gpass.set_index_buffer(self.mesh_ib.slice(..), wgpu::IndexFormat::Uint32);
                gpass.draw_indexed(0..cpu_mesh.indices.len() as u32, 0, 0..1);
                draws += 1;
            }
            if !billboards.is_empty() {
                gpass.set_pipeline(&self.gbuf_billboard_pipeline);
                gpass.set_bind_group(0, &self.cam_uniform_bg, &[]);
                gpass.set_bind_group(1, &self.mat_bg, &[]);
                gpass.set_bind_group(2, &atlas.bind_group, &[]);
                gpass.set_vertex_buffer(0, self.billboard_buf.slice(..));
                gpass.draw(0..6, 0..billboards.len() as u32);
                draws += 1;
            }
        }

        // ─── Pass B.5: 2x Supersampled G-Buffer -> 1x Feature-Priority Resolve ───
        if self.supersample_2x {
            let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("hd2d.pass_resolve_2x"),
                color_attachments: &[
                    Some(wgpu::RenderPassColorAttachment {
                        view: &gbuf.rt_albedo_view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: &gbuf.rt_normal_mat_view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: 0.5,
                                g: 0.5,
                                b: 0.0,
                                a: 0.0,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: &gbuf.rt_world_height_view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: -4.0,
                                g: 0.0,
                                b: 0.0,
                                a: 0.0,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: &gbuf.rt_entity_id_view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                ],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &gbuf.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            rpass.set_pipeline(&self.resolve_pipeline);
            rpass.set_bind_group(0, &self.resolve_input_bg, &[]);
            rpass.draw(0..3, 0..1);
            draws += 1;
        }

        // ─── Pass C: 3D Deferred Lighting + PCF Shadow + Contact AO + 3D Point Lights ───
        let mut lights_gpu = PointLights3DUniforms {
            lights: [PointLight3DGpu::zeroed(); MAX_POINT_LIGHTS_3D],
        };
        let mut num_lights = 0usize;
        for (idx, light) in lights.iter().enumerate() {
            if num_lights >= MAX_POINT_LIGHTS_3D || light.intensity <= 0.0 || light.radius <= 0.0 {
                continue;
            }
            let flicker = if light.flicker_amp > 0.0 && light.flicker_hz > 0.0 {
                1.0 + light.flicker_amp
                    * (time_sec * light.flicker_hz * TAU + idx as f32 * 1.618).sin()
            } else {
                1.0
            };
            let ground_z = sample_hd2d_ground_z(tilemap, light.pos.x, light.pos.y);
            let ly = (ground_z + light.pos.z.max(1.2)).max(light.pos.z);
            lights_gpu.lights[num_lights] = PointLight3DGpu {
                pos_radius: [light.pos.x, ly, light.pos.y, light.radius * 1.15],
                color_intensity: [
                    light.color_rgb[0],
                    light.color_rgb[1],
                    light.color_rgb[2],
                    (light.intensity * flicker * 0.85).max(0.0),
                ],
            };
            num_lights += 1;
        }
        let lit_u = Hd2DLightingUniforms {
            inv_view_proj: persp.inv_view_proj.to_cols_array_2d(),
            light_view_proj: light_view_proj.to_cols_array_2d(),
            cam_eye_fog: [persp.eye.x, persp.eye.y, persp.eye.z, self.fog_density],
            sun_dir_intensity: [sun_dir.x, sun_dir.y, sun_dir.z, grade.sun_intensity * 1.05],
            sun_color_pad: [grade.sun_color[0], grade.sun_color[1], grade.sun_color[2], 0.0],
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
            stage_size_lights: [
                gbuf.width as f32,
                gbuf.height as f32,
                num_lights as f32,
                SHADOW_MAP_SIZE as f32,
            ],
            shimmer_studio: [
                self.shimmer_strength.max(0.0),
                time_sec * self.shimmer_speed,
                if self.studio_backdrop { 1.0 } else { 0.0 },
                time_sec,
            ],
        };
        let mut mats = MaterialTableGpu {
            mats: [[0.82, 0.16, style.global_posterize_steps as f32, 0.18]; 256],
        };
        let mut mat_outlines = MaterialOutlineTableGpu {
            mats: [[0.022, 0.012, 0.020, 0.14]; 256],
        };
        for (&id, resp) in &style.materials {
            let steps = if style.global_posterize_steps >= 2 {
                style.global_posterize_steps as f32
            } else {
                resp.posterize_steps as f32
            };
            mats.mats[id as usize] = [
                resp.roughness,
                resp.specular_strength,
                steps,
                resp.rim_strength,
            ];
            mat_outlines.mats[id as usize] = [
                resp.outline_color[0],
                resp.outline_color[1],
                resp.outline_color[2],
                resp.edge_highlight,
            ];
        }
        queue.write_buffer(&self.lit_uniform_buf, 0, bytemuck::bytes_of(&lit_u));
        queue.write_buffer(&self.lit_mat_buf, 0, bytemuck::bytes_of(&mats));
        queue.write_buffer(&self.lit_lights_buf, 0, bytemuck::bytes_of(&lights_gpu));

        {
            let mut lpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("hd2d.pass_lighting_3d"),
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
            lpass.set_pipeline(&self.lit_pipeline);
            lpass.set_bind_group(0, &self.lit_params_bg, &[]);
            lpass.set_bind_group(1, &self.lit_gbuf_bg, &[]);
            lpass.draw(0..3, 0..1);
            draws += 1;
        }

        // ─── Pass D: 3D Water Plane SSR + Shoreline Foam + Emissive Bloom + Filmic Tonemap ───
        let num_zones = water_zones.len().min(MAX_WATER_ZONES);
        let num_ripples = ripples.len().min(MAX_ACTIVE_RIPPLES);
        let (night_factor, dusk_factor) = match style.time_of_day {
            pppixel_core::TimeOfDay::Day => (0.0f32, 0.0f32),
            pppixel_core::TimeOfDay::Dusk => (0.36f32, 1.0f32),
            pppixel_core::TimeOfDay::Night => (1.0f32, 0.0f32),
        };
        let water_u = Water3DUniforms {
            inv_view_proj: persp.inv_view_proj.to_cols_array_2d(),
            view_proj: persp.view_proj.to_cols_array_2d(),
            cam_eye_time: [persp.eye.x, persp.eye.y, persp.eye.z, time_sec],
            sun_dir_bloom: [sun_dir.x, sun_dir.y, sun_dir.z, self.bloom_strength],
            sun_color_pad: [grade.sun_color[0], grade.sun_color[1], grade.sun_color[2], 0.0],
            sky_ambient_pad: [
                grade.ambient_color[0] * grade.ambient_intensity * 0.85,
                grade.ambient_color[1] * grade.ambient_intensity * 0.92,
                grade.ambient_color[2] * grade.ambient_intensity * 1.15,
                self.outline_strength,
            ],
            semantic_outline_pad: [
                style.semantic_outline_color[0],
                style.semantic_outline_color[1],
                style.semantic_outline_color[2],
                0.0,
            ],
            mood_params: [night_factor, dusk_factor, 1.0, num_lights as f32],
            counts: [num_zones as u32, num_ripples as u32, num_lights as u32, 0],
        };
        queue.write_buffer(&self.water_uniform_buf, 0, bytemuck::bytes_of(&water_u));
        queue.write_buffer(
            &self.water_mat_outlines_buf,
            0,
            bytemuck::bytes_of(&mat_outlines),
        );
        if num_zones > 0 {
            let mut gpu_zones = Vec::with_capacity(num_zones);
            for z in water_zones.iter().take(num_zones) {
                let mut waves = [GerstnerWaveGpu::zeroed(); MAX_GERSTNER_WAVES];
                let wc = z.waves.len().min(MAX_GERSTNER_WAVES);
                for (i, w) in z.waves.iter().take(wc).enumerate() {
                    waves[i] = GerstnerWaveGpu {
                        dir_amp_len: [w.dir_xy[0], w.dir_xy[1], w.amplitude, w.wavelength],
                        steep_speed: [w.steepness, w.speed, 0.0, 0.0],
                    };
                }
                let ocean = z.ocean.sanitized();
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
                    ocean_pixel: [
                        ocean.pixel_grid_size,
                        ocean.dither_strength,
                        ocean.palette_steps,
                        ocean.bathy_steps,
                    ],
                    ocean_surf: [
                        ocean.wave_period,
                        ocean.wave_cycle_sec,
                        ocean.shore_crash_strength,
                        ocean.wall_splash_height,
                    ],
                    waves,
                });
            }
            queue.write_buffer(&self.water_zones_buf, 0, bytemuck::cast_slice(&gpu_zones));
        }
        if num_ripples > 0 {
            let mut gpu_ripples = Vec::with_capacity(num_ripples);
            for r in ripples.iter().take(num_ripples) {
                gpu_ripples.push(WaterRippleGpu {
                    origin_birth_amp: [r.origin_xy[0], r.origin_xy[1], r.birth_time, r.amplitude],
                    wavelength_speed: [r.wavelength, r.speed, 0.0, 0.0],
                });
            }
            queue.write_buffer(&self.water_ripples_buf, 0, bytemuck::cast_slice(&gpu_ripples));
        }
        {
            let mut wpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("hd2d.pass_water_post_3d"),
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
            wpass.set_pipeline(&self.water_pipeline);
            wpass.set_bind_group(0, &self.water_params_bg, &[]);
            wpass.set_bind_group(1, &self.water_input_bg, &[]);
            wpass.draw(0..3, 0..1);
            draws += 1;
        }

        let rendered_count = (cpu_mesh.indices.len() / 3) as u32 + billboards.len() as u32;
        (draws, rendered_count)
    }
}

fn collect_character_billboards(
    viewport: &ViewportTransform,
    tilemap: &MultiLayerTileMap,
    sim: &SimWorld,
    registry: &AssetRegistry,
    atlas: &GpuAtlasManager,
) -> Vec<BillboardInstanceGpu> {
    let ppu = viewport.config.pixels_per_unit.max(8.0);
    let mut out = Vec::new();
    for (&stable_id, &eid) in &sim.stable_index {
        let Some(ent) = sim.entities.get(eid) else {
            continue;
        };
        if !ent.active || !is_billboard_character(sim, eid, ent) {
            continue;
        }
        let asset = ent
            .asset_id
            .and_then(|aid| registry.assets.get(aid))
            .or_else(|| registry.get_by_key(&ent.asset_key).ok().map(|(_, a)| a));
        let Some(asset) = asset else {
            continue;
        };
        let anim = sim.anim_states.get(eid);
        let hit_flash = anim.is_some_and(|a| a.hit_flash_frames > 0);
        let facing = ent.facing;
        let anim_key = anim
            .and_then(|fsm| fsm.anim_set_key.as_deref())
            .unwrap_or(&ent.asset_key);
        let active_anim_frame = anim.and_then(|fsm| {
            registry
                .anim_sets
                .get(anim_key)
                .and_then(|set| set.clips.get(&fsm.clip))
                .and_then(|clip| clip.track_for(fsm.facing))
                .and_then(|track| {
                    if track.is_empty() {
                        None
                    } else {
                        Some(&track[fsm.frame_index.min(track.len() - 1)])
                    }
                })
        });
        let (rect, flip_x) = if let Some(frame) = active_anim_frame {
            let west = matches!(
                facing,
                Facing8::West | Facing8::NorthWest | Facing8::SouthWest
            );
            let has_explicit = registry
                .anim_sets
                .get(anim_key)
                .and_then(|s| anim.and_then(|a| s.clips.get(&a.clip)))
                .is_some_and(|c| c.tracks.contains_key(&facing));
            let fx = if has_explicit {
                frame.flip_x
            } else {
                frame.flip_x ^ west
            };
            (frame.atlas_rect, fx)
        } else {
            (
                asset.body.atlas_rect,
                matches!(
                    facing,
                    Facing8::West | Facing8::NorthWest | Facing8::SouthWest
                ),
            )
        };
        let Some(page_map) = atlas.mapping_for_page(rect.page) else {
            continue;
        };
        let base_y = if ent.pos.z.abs() > 0.01 {
            ent.pos.z
        } else {
            sample_hd2d_ground_z(tilemap, ent.pos.x, ent.pos.y)
        };
        let scale = 1.42_f32;
        let world_w = (rect.width as f32 / ppu) * scale;
        let world_h = (rect.height as f32 / ppu) * scale;
        let enc_flag = if page_map.encoding == SurfaceEncoding::DirectRgba8 {
            1u32
        } else {
            0u32
        };
        let packed_id = pack_entity_id(LAYER_TAG_BODY, stable_id);
        out.push(BillboardInstanceGpu {
            world_base_size: [ent.pos.x, base_y, ent.pos.y, world_w],
            height_flip_flags: [
                world_h,
                if flip_x { 1.0 } else { 0.0 },
                if hit_flash { 1.0 } else { 0.0 },
                0.0,
            ],
            atlas_rect: [rect.x, rect.y, rect.width, rect.height],
            page_enc_id: [
                page_map.color_layer,
                page_map.common_layer,
                enc_flag,
                packed_id,
            ],
        });
    }
    out
}

fn create_resolve_input_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    ss_gbuf: &SsGBuffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("hd2d.resolve_input_bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&ss_gbuf.albedo_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&ss_gbuf.normal_mat_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(&ss_gbuf.world_height_view),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(&ss_gbuf.entity_id_view),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(&ss_gbuf.depth_view),
            },
        ],
    })
}

fn create_lit_gbuf_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    gbuf: &StageGBuffer,
    shadow_view: &wgpu::TextureView,
    shadow_sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("hd2d.lit_gbuf_bg"),
        layout,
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
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(&gbuf.depth_view),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(shadow_view),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::Sampler(shadow_sampler),
            },
        ],
    })
}

fn create_water_input_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    gbuf: &StageGBuffer,
    ocean_view: &wgpu::TextureView,
    ocean_sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("hd2d.water_input_bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&gbuf.rt_lit_color_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&gbuf.depth_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(&gbuf.rt_normal_mat_view),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(&gbuf.rt_entity_id_view),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(ocean_view),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::Sampler(ocean_sampler),
            },
        ],
    })
}

fn uniform_entry(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn tex_2d_entry(binding: u32, sample_type: wgpu::TextureSampleType) -> wgpu::BindGroupLayoutEntry {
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
