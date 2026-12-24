use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use bytemuck::{Pod, Zeroable};
use glam::{EulerRot, Mat3, Quat, Vec2, Vec3};
use pppixel_core::field::normalize_dir_xz;
use pppixel_core::{
    compute_palette_binding_version, Entity, MaterialType, NoisePulse, OcclusionHideVolume,
    PaletteConfig, PaletteShadingLut, ParticleEmitter, ParticleShape, ParticleSimMode,
    PixelSpriteAsset, PointLight, PresentScaleMode, SilhouetteMode, TileMap, VoxelModel,
    VoxelPrefab, World, WorldTransform, Zone, FIXED_PHYSICS_DT, MAX_ACTIVE_RIPPLES,
    MAX_GERSTNER_WAVES,
};
use wgpu::util::DeviceExt;

pub mod face_atlas;
pub mod gpu_particles;
pub mod greedy;
pub mod pixel_ui;
pub mod voxel_gi;

use face_atlas::{FaceAtlasCache, FaceAtlasKey};
use gpu_particles::GpuParticlePass;
use greedy::VoxGreedyVertex;
use pixel_ui::PixelUiPass;
use voxel_gi::VoxelGiPass;

/// Validates a WGSL shader string using `naga` prior to hot-reloading GPU pipelines.
pub fn validate_wgsl_source(label: &str, wgsl_src: &str) -> Result<(), String> {
    let module = naga::front::wgsl::parse_str(wgsl_src)
        .map_err(|e| format!("WGSL parse failed ({label}): {}", e.emit_to_string(wgsl_src)))?;
    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    );
    validator
        .validate(&module)
        .map_err(|e| format!("WGSL validation failed ({label}): {}", e.emit_to_string(wgsl_src)))?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotReloadShaderKind {
    SceneAndPresent,
    VoxelGi,
    PixelResolve,
    PixelUi,
    ParticlesSim,
    ParticlesRender,
}

/// Computes the 256-byte aligned row pitch required by `wgpu::CommandEncoder::copy_texture_to_buffer`.
pub fn aligned_bytes_per_row(width: u32) -> u32 {
    let unpadded = width.saturating_mul(4);
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    ((unpadded + align - 1) / align) * align
}

/// Strips 256-byte row padding from a GPU readback buffer into tightly packed `W × H × 4` RGBA bytes.
pub fn unpad_rgba_rows(
    padded: &[u8],
    width: u32,
    height: u32,
    padded_bytes_per_row: u32,
) -> Result<Vec<u8>, String> {
    let unpadded_bpr = (width as usize).saturating_mul(4);
    let padded_bpr = padded_bytes_per_row as usize;
    if padded_bpr < unpadded_bpr {
        return Err(format!(
            "padded_bytes_per_row ({padded_bpr}) < unpadded row ({unpadded_bpr})"
        ));
    }
    let expected_min = padded_bpr.saturating_mul(height as usize);
    if padded.len() < expected_min {
        return Err(format!(
            "readback buffer too short: {} < {}",
            padded.len(),
            expected_min
        ));
    }
    let mut out = vec![0u8; unpadded_bpr * height as usize];
    for row in 0..height as usize {
        let src_start = row * padded_bpr;
        let dst_start = row * unpadded_bpr;
        out[dst_start..dst_start + unpadded_bpr]
            .copy_from_slice(&padded[src_start..src_start + unpadded_bpr]);
    }
    Ok(out)
}

/// Computes exact integer-scaled nearest-neighbor present UV fit `[scale_x, scale_y, 0.0, 0.0]`.
pub fn compute_integer_present_fit(
    surface_w: u32,
    surface_h: u32,
    virtual_w: u32,
    virtual_h: u32,
    mode: PresentScaleMode,
) -> [f32; 4] {
    let sw = surface_w.max(1) as f32;
    let sh = surface_h.max(1) as f32;
    let vw = virtual_w.max(1) as f32;
    let vh = virtual_h.max(1) as f32;

    let scale = match mode {
        PresentScaleMode::IntegerLetterbox => {
            let sx = (surface_w / virtual_w.max(1)).max(1);
            let sy = (surface_h / virtual_h.max(1)).max(1);
            sx.min(sy) as f32
        }
        PresentScaleMode::IntegerCrop => {
            let sx = ((surface_w + virtual_w.max(1) - 1) / virtual_w.max(1)).max(1);
            let sy = ((surface_h + virtual_h.max(1) - 1) / virtual_h.max(1)).max(1);
            sx.max(sy) as f32
        }
    };
    let fit_x = sw / (vw * scale);
    let fit_y = sh / (vh * scale);
    [fit_x, fit_y, 0.0, 0.0]
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SubpixelGbufSample {
    pub ramp_id: u8,
    pub mat_type: MaterialType,
    pub emissive_5b: u8,
    pub depth: f32,
}

/// CPU reference of the Pass 2 2×2 nonlinear feature-preserving resolve (`min(depth)` + `max(emissive)`).
pub fn resolve_2x2_subpixels_cpu(
    samples: [SubpixelGbufSample; 4],
    preserve_emissive_peaks: bool,
) -> SubpixelGbufSample {
    let mut primary = samples[0];
    for s in samples.iter().skip(1) {
        if s.depth < primary.depth {
            primary = *s;
        }
    }
    if preserve_emissive_peaks {
        let mut peak_em = primary.emissive_5b;
        let mut peak_ramp = primary.ramp_id;
        let mut peak_mat = primary.mat_type;
        for s in &samples {
            if s.emissive_5b > peak_em {
                peak_em = s.emissive_5b;
                peak_ramp = s.ramp_id;
                peak_mat = s.mat_type;
            }
        }
        if peak_em > primary.emissive_5b {
            primary.emissive_5b = peak_em;
            primary.ramp_id = peak_ramp;
            primary.mat_type = peak_mat;
        }
    }
    primary
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct Vertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub color_mat: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct GbufSceneVertex {
    pub pos: [f32; 3],
    pub packed_rt0: u32,
    pub packed_rt1: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct VoxInstanceRaw {
    pub pos_scale: [f32; 4],
    pub rot_quat: [f32; 4],
    pub meta_sway: [f32; 4],
    pub bounds_y: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct InstanceRaw {
    pub pos_scale: [f32; 4],
    pub yaw_flash: [f32; 4],
    pub tint: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct SpriteVertex {
    pub pos: [f32; 3],
    pub uv: [f32; 2],
    pub right_vec: [f32; 3],
    pub fwd_vec: [f32; 3],
    pub tint_flash: [f32; 4],
}

#[derive(Debug, Clone, Copy)]
pub struct AtlasUvRect {
    pub u0: f32,
    pub v0: f32,
    pub u1: f32,
    pub v1: f32,
}

#[derive(Debug, Clone)]
pub struct PackedSpriteAtlas {
    pub width: u32,
    pub height: u32,
    pub albedo_rgba: Vec<u8>,
    pub normal_rgba: Vec<u8>,
    pub rects: HashMap<(u32, usize), AtlasUvRect>,
}

/// Shelf-packs all frames of every `PixelSpriteAsset` into a single power-of-two GPU texture atlas
/// alongside an automatically baked 2.5D beveled pixel normal map (1px transparent gutter per frame).
pub fn pack_sprite_atlas(sprites: &[PixelSpriteAsset]) -> PackedSpriteAtlas {
    let mut items: Vec<(u32, usize, u32, u32)> = Vec::new();
    for spr in sprites {
        let fw = (spr.width as u32).max(1);
        let fh = (spr.height as u32).max(1);
        for fidx in 0..spr.frames.len() {
            items.push((spr.id, fidx, fw, fh));
        }
    }
    items.sort_by(|a, b| b.3.cmp(&a.3).then_with(|| b.2.cmp(&a.2)));

    let mut atlas_w = 256u32;
    let mut placements: Vec<(u32, usize, u32, u32, u32, u32)> = Vec::with_capacity(items.len());
    let mut atlas_h = 64u32;
    for attempt in 0..4 {
        placements.clear();
        let mut cursor_x = 1u32;
        let mut cursor_y = 1u32;
        let mut shelf_h = 0u32;
        let mut overflow = false;
        for &(sid, fidx, fw, fh) in &items {
            if fw + 2 > atlas_w {
                overflow = true;
                break;
            }
            if cursor_x + fw + 1 > atlas_w {
                cursor_x = 1;
                cursor_y += shelf_h + 2;
                shelf_h = 0;
            }
            placements.push((sid, fidx, cursor_x, cursor_y, fw, fh));
            cursor_x += fw + 2;
            shelf_h = shelf_h.max(fh);
        }
        let total_h = (cursor_y + shelf_h + 2).next_power_of_two().clamp(64, 2048);
        if !overflow && (total_h <= 2048 || attempt == 3) {
            atlas_h = total_h;
            break;
        }
        atlas_w = (atlas_w * 2).min(2048);
    }

    let mut albedo_rgba = vec![0u8; (atlas_w * atlas_h * 4) as usize];
    let mut normal_rgba = vec![0u8; (atlas_w * atlas_h * 4) as usize];
    for px in normal_rgba.chunks_exact_mut(4) {
        px[0] = 128;
        px[1] = 128;
        px[2] = 255;
        px[3] = 255;
    }

    let sprite_map: HashMap<u32, &PixelSpriteAsset> = sprites.iter().map(|s| (s.id, s)).collect();
    let mut rects = HashMap::with_capacity(placements.len());

    for (sid, fidx, ox, oy, fw, fh) in placements {
        let Some(spr) = sprite_map.get(&sid) else {
            continue;
        };
        for y in 0..fh {
            for x in 0..fw {
                let c = spr.get_pixel(fidx, x as i32, y as i32);
                let dst = (((oy + y) * atlas_w + (ox + x)) * 4) as usize;
                if dst + 4 <= albedo_rgba.len() {
                    albedo_rgba[dst..dst + 4].copy_from_slice(&c);
                    if c[3] >= 128 {
                        let l = if spr.get_pixel(fidx, x as i32 - 1, y as i32)[3] >= 128 { 1.0 } else { 0.0 };
                        let r = if spr.get_pixel(fidx, x as i32 + 1, y as i32)[3] >= 128 { 1.0 } else { 0.0 };
                        let u = if spr.get_pixel(fidx, x as i32, y as i32 - 1)[3] >= 128 { 1.0 } else { 0.0 };
                        let d = if spr.get_pixel(fidx, x as i32, y as i32 + 1)[3] >= 128 { 1.0 } else { 0.0 };
                        let n = Vec3::new((l - r) * 0.58, (d - u) * 0.58 + 0.18, 0.85).normalize();
                        normal_rgba[dst] = ((n.x * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
                        normal_rgba[dst + 1] = ((n.y * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
                        normal_rgba[dst + 2] = ((n.z * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
                        normal_rgba[dst + 3] = 255;
                    }
                }
            }
        }
        rects.insert(
            (sid, fidx),
            AtlasUvRect {
                u0: (ox as f32) / (atlas_w as f32),
                v0: (oy as f32) / (atlas_h as f32),
                u1: ((ox + fw) as f32) / (atlas_w as f32),
                v1: ((oy + fh) as f32) / (atlas_h as f32),
            },
        );
    }

    PackedSpriteAtlas {
        width: atlas_w,
        height: atlas_h,
        albedo_rgba,
        normal_rgba,
        rects,
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SceneUniforms {
    view_proj: [[f32; 4]; 4],
    sun_dir_night: [f32; 4],
    params0: [f32; 4],
    params1: [f32; 4],
    light_pos_rad: [[f32; 4]; 16],
    light_col_int: [[f32; 4]; 16],
    wind_params0: [f32; 4],
    wind_params1: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ResolveUniforms {
    inv_view_proj: [[f32; 4]; 4],
    sun_dir_night: [f32; 4],
    gi_origin_voxel: [f32; 4],
    gi_dims_enabled: [f32; 4],
    silhouette_rgba: [f32; 4],
    compression0: [f32; 4],
    compression1: [f32; 4],
    screen_params: [f32; 4],
    bg_color_grid: [f32; 4],
    light_pos_rad: [[f32; 4]; 16],
    light_col_int: [[f32; 4]; 16],
    light_dir_inner: [[f32; 4]; 16],
    light_outer_wet: [[f32; 4]; 16],
    atmosphere_params: [f32; 4],
    fog_color_pad: [f32; 4],
    tilemap_bounds: [f32; 4],
    water_params: [f32; 4],
    gerstner_waves: [[f32; 4]; 4],
    gerstner_extra: [[f32; 4]; 4],
    ripples_pos_age: [[f32; 4]; 16],
    ripples_meta: [[f32; 4]; 16],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PresentUniforms {
    fit: [f32; 4],
}

#[derive(Debug, Clone, Copy)]
pub struct FrameStats {
    pub vertices: u32,
    pub draw_calls: u32,
    pub virtual_width: u32,
    pub virtual_height: u32,
}

pub struct PixelRenderer {
    surface_format: wgpu::TextureFormat,
    // Pass 0: Compute Voxel GI
    voxel_gi: VoxelGiPass,
    // Pass 0b & Pass 3: Stateful GPU Compute Particles
    gpu_particles: GpuParticlePass,
    // Pass 1: 2x Supersampled Compact Voxel G-Buffer
    gbuf_scene_pipeline: wgpu::RenderPipeline,
    gbuf_vox_pipeline: wgpu::RenderPipeline,
    vox_atlas_bgl: wgpu::BindGroupLayout,
    gbuf_rt0_view: wgpu::TextureView,
    gbuf_rt1_view: wgpu::TextureView,
    gbuf_depth_view: wgpu::TextureView,
    // Pass 2: Nonlinear Feature-Preserving Resolve + 2D Palette Shading LUT
    resolve_pipeline: wgpu::RenderPipeline,
    resolve_bgl: wgpu::BindGroupLayout,
    resolve_bind_group: wgpu::BindGroup,
    resolve_uniform_buf: wgpu::Buffer,
    palette_lut_tex: wgpu::Texture,
    palette_lut_view: wgpu::TextureView,
    tile_surface_tex: wgpu::Texture,
    tile_surface_view: wgpu::TextureView,
    cached_surface_rev: u64,
    cached_surface_dims: (u32, u32),
    cached_palette_lut: PaletteShadingLut,
    cached_palette_sig: u64,
    ramp_quant_cache: HashMap<([u8; 3], u8), u8>,
    // Pass 3: Forward Translucent, Sprites & 3D Gizmos
    overlay_unlit_pipeline: wgpu::RenderPipeline,
    sprite_pipeline: wgpu::RenderPipeline,
    alpha_pipeline: wgpu::RenderPipeline,
    // Pass 4: Built-in Pixel UI
    pixel_ui: PixelUiPass,
    // Pass 5: Integer Nearest-Neighbor Present
    present_pipeline: wgpu::RenderPipeline,
    scene_uniform_buf: wgpu::Buffer,
    scene_bind_group_layout: wgpu::BindGroupLayout,
    scene_bind_group: wgpu::BindGroup,
    sprite_bind_group_layout: wgpu::BindGroupLayout,
    sprite_bind_group: wgpu::BindGroup,
    sprite_atlas_rects: HashMap<(u32, usize), AtlasUvRect>,
    present_uniform_buf: wgpu::Buffer,
    present_bind_group_layout: wgpu::BindGroupLayout,
    present_bind_group: wgpu::BindGroup,
    nearest_sampler: wgpu::Sampler,
    linear_sampler: wgpu::Sampler,
    color_tex: wgpu::Texture,
    color_view: wgpu::TextureView,
    resolved_depth_view: wgpu::TextureView,
    virtual_w: u32,
    virtual_h: u32,
    tilemap_vbo: wgpu::Buffer,
    tilemap_vbo_capacity: usize,
    tilemap_vert_count: u32,
    gbuf_vertex_buf: wgpu::Buffer,
    gbuf_vertex_capacity: usize,
    gbuf_scratch_verts: Vec<GbufSceneVertex>,
    overlay_vertex_buf: wgpu::Buffer,
    overlay_vertex_capacity: usize,
    overlay_scratch_verts: Vec<Vertex>,
    raw_scratch_verts: Vec<Vertex>,
    instance_buf: wgpu::Buffer,
    instance_capacity: usize,
    instance_scratch: Vec<VoxInstanceRaw>,
    sprite_vbo: wgpu::Buffer,
    sprite_vbo_capacity: usize,
    sprite_scratch: Vec<SpriteVertex>,
    alpha_vertex_buf: wgpu::Buffer,
    alpha_vertex_capacity: usize,
    alpha_scratch_verts: Vec<Vertex>,
    cached_tilemap_verts: Vec<GbufSceneVertex>,
    cached_tilemap_rev: u64,
    cached_tilemap_dims: (u32, u32),
    cached_tilemap_palette_sig: u64,
    cached_asset_rev: u64,
    face_atlas_cache: FaceAtlasCache,
    readback_staging: Option<(wgpu::Buffer, u64)>,
    pub last_stats: FrameStats,
}

impl PixelRenderer {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        surface_format: wgpu::TextureFormat,
        virtual_w: u32,
        virtual_h: u32,
    ) -> Self {
        let virtual_w = virtual_w.clamp(160, 1920);
        let virtual_h = virtual_h.clamp(90, 1080);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pppixel_shaders"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders.wgsl").into()),
        });
        let resolve_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pppixel_resolve_shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("pixel_resolve.wgsl").into()),
        });

        let scene_bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("scene_bgl"),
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

        let vox_atlas_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("vox_face_atlas_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let sprite_bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sprite_atlas_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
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

        let present_bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("present_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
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

        let resolve_bgl = create_resolve_bgl(device);
        let (gbuf_scene_pipeline, gbuf_vox_pipeline, overlay_unlit_pipeline, sprite_pipeline, alpha_pipeline, present_pipeline) =
            create_scene_and_present_pipelines(
                device,
                &shader,
                surface_format,
                &scene_bind_group_layout,
                &vox_atlas_bgl,
                &sprite_bind_group_layout,
                &present_bind_group_layout,
            );
        let resolve_pipeline = create_resolve_pipeline(device, &resolve_bgl, &resolve_shader);

        let scene_uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("scene_uniforms"),
            contents: bytemuck::bytes_of(&SceneUniforms::zeroed()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let resolve_uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("resolve_uniforms"),
            contents: bytemuck::bytes_of(&ResolveUniforms::zeroed()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let present_uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("present_uniforms"),
            contents: bytemuck::bytes_of(&PresentUniforms { fit: [1.0, 1.0, 0.0, 0.0] }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let nearest_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("pixel_nearest_sampler"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::FilterMode::Nearest,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });
        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("voxel_gi_linear_sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });

        let scene_bind_group = create_scene_bg(device, &scene_bind_group_layout, &scene_uniform_buf);

        let voxel_gi = VoxelGiPass::new(device, [64, 32, 64], 0.25);
        let pixel_ui = PixelUiPass::new(device, queue, &nearest_sampler);

        let default_palette = PaletteConfig::default();
        let lut_layers = default_palette
            .build_shading_lut_layers()
            .expect("default StyleDna palette must build shading LUT");
        let (palette_lut_tex, palette_lut_view) =
            create_palette_lut_array_texture(device, queue, &lut_layers);
        let cached_palette_lut = lut_layers[0].clone();
        let cached_palette_sig = palette_signature(&default_palette);

        let init_surface_bytes = vec![0u8; 4 * 4 * 4];
        let (tile_surface_tex, tile_surface_view) = create_rgba_texture(
            device,
            queue,
            "tile_surface_field_rgba8",
            4,
            4,
            &init_surface_bytes,
        );

        let gpu_particles = GpuParticlePass::new(
            device,
            &tile_surface_view,
            &voxel_gi.occ_view,
            &palette_lut_view,
            &nearest_sampler,
        );

        let (gbuf_rt0_view, gbuf_rt1_view, gbuf_depth_view) =
            create_gbuffer_targets(device, virtual_w * 2, virtual_h * 2);
        let (color_tex, color_view, resolved_depth_view) =
            create_virtual_targets(device, virtual_w, virtual_h);

        let resolve_bind_group = create_resolve_bg(
            device,
            &resolve_bgl,
            &resolve_uniform_buf,
            &gbuf_rt0_view,
            &gbuf_rt1_view,
            &gbuf_depth_view,
            &palette_lut_view,
            &voxel_gi.radiance_view,
            &nearest_sampler,
            &linear_sampler,
            &tile_surface_view,
        );

        let present_bind_group = create_present_bg(
            device,
            &present_bind_group_layout,
            &color_view,
            &nearest_sampler,
            &present_uniform_buf,
        );

        let gbuf_cap = 32_768usize;
        let gbuf_vertex_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gbuf_scene_vertices"),
            size: (gbuf_cap * std::mem::size_of::<GbufSceneVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let overlay_cap = 8192usize;
        let overlay_vertex_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("overlay_unlit_vertices"),
            size: (overlay_cap * std::mem::size_of::<Vertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let tilemap_vbo_cap = 16_384usize;
        let tilemap_vbo = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("static_tilemap_vbo"),
            size: (tilemap_vbo_cap * std::mem::size_of::<GbufSceneVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let instance_cap = 256usize;
        let instance_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("vox_instance_buf"),
            size: (instance_cap * std::mem::size_of::<VoxInstanceRaw>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sprite_vbo_cap = 1024usize;
        let sprite_vbo = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sprite_atlas_vbo"),
            size: (sprite_vbo_cap * std::mem::size_of::<SpriteVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let (_, init_albedo_view) = create_map_texture(device, 4, 4);
        let (_, init_normal_view) = create_map_texture(device, 4, 4);
        let sprite_bind_group = create_sprite_bg(
            device,
            &sprite_bind_group_layout,
            &init_albedo_view,
            &init_normal_view,
            &nearest_sampler,
        );
        let alpha_cap = 8192usize;
        let alpha_vertex_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("alpha_vertices"),
            size: (alpha_cap * std::mem::size_of::<Vertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            surface_format,
            voxel_gi,
            gpu_particles,
            gbuf_scene_pipeline,
            gbuf_vox_pipeline,
            vox_atlas_bgl,
            gbuf_rt0_view,
            gbuf_rt1_view,
            gbuf_depth_view,
            resolve_pipeline,
            resolve_bgl,
            resolve_bind_group,
            resolve_uniform_buf,
            palette_lut_tex,
            palette_lut_view,
            tile_surface_tex,
            tile_surface_view,
            cached_surface_rev: 0,
            cached_surface_dims: (0, 0),
            cached_palette_lut,
            cached_palette_sig,
            ramp_quant_cache: HashMap::with_capacity(256),
            overlay_unlit_pipeline,
            sprite_pipeline,
            alpha_pipeline,
            pixel_ui,
            present_pipeline,
            scene_uniform_buf,
            scene_bind_group_layout,
            scene_bind_group,
            sprite_bind_group_layout,
            sprite_bind_group,
            sprite_atlas_rects: HashMap::new(),
            present_uniform_buf,
            present_bind_group_layout,
            present_bind_group,
            nearest_sampler,
            linear_sampler,
            color_tex,
            color_view,
            resolved_depth_view,
            virtual_w,
            virtual_h,
            tilemap_vbo,
            tilemap_vbo_capacity: tilemap_vbo_cap,
            tilemap_vert_count: 0,
            gbuf_vertex_buf,
            gbuf_vertex_capacity: gbuf_cap,
            gbuf_scratch_verts: Vec::with_capacity(gbuf_cap),
            overlay_vertex_buf,
            overlay_vertex_capacity: overlay_cap,
            overlay_scratch_verts: Vec::with_capacity(overlay_cap),
            raw_scratch_verts: Vec::with_capacity(16_384),
            instance_buf,
            instance_capacity: instance_cap,
            instance_scratch: Vec::with_capacity(instance_cap),
            sprite_vbo,
            sprite_vbo_capacity: sprite_vbo_cap,
            sprite_scratch: Vec::with_capacity(sprite_vbo_cap),
            alpha_vertex_buf,
            alpha_vertex_capacity: alpha_cap,
            alpha_scratch_verts: Vec::with_capacity(4096),
            cached_tilemap_verts: Vec::with_capacity(16384),
            cached_tilemap_rev: 0,
            cached_tilemap_dims: (0, 0),
            cached_tilemap_palette_sig: 0,
            cached_asset_rev: 0,
            face_atlas_cache: FaceAtlasCache::default_budget(),
            readback_staging: None,
            last_stats: FrameStats {
                vertices: 0,
                draw_calls: 4,
                virtual_width: virtual_w,
                virtual_height: virtual_h,
            },
        }
    }

    /// Hot-reloads a WGSL shader from raw source after strict `naga` validation.
    /// On validation error, the active pipeline stays untouched.
    pub fn reload_wgsl_from_source(
        &mut self,
        device: &wgpu::Device,
        kind: HotReloadShaderKind,
        wgsl_src: &str,
    ) -> Result<(), String> {
        match kind {
            HotReloadShaderKind::SceneAndPresent => {
                validate_wgsl_source("shaders.wgsl", wgsl_src)?;
                let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("pppixel_shaders_reloaded"),
                    source: wgpu::ShaderSource::Wgsl(wgsl_src.into()),
                });
                let (gbuf_s, gbuf_v, overlay, sprite, alpha, present) =
                    create_scene_and_present_pipelines(
                        device,
                        &shader,
                        self.surface_format,
                        &self.scene_bind_group_layout,
                        &self.vox_atlas_bgl,
                        &self.sprite_bind_group_layout,
                        &self.present_bind_group_layout,
                    );
                self.gbuf_scene_pipeline = gbuf_s;
                self.gbuf_vox_pipeline = gbuf_v;
                self.overlay_unlit_pipeline = overlay;
                self.sprite_pipeline = sprite;
                self.alpha_pipeline = alpha;
                self.present_pipeline = present;
                Ok(())
            }
            HotReloadShaderKind::VoxelGi => self.voxel_gi.reload_shader(device, wgsl_src),
            HotReloadShaderKind::PixelResolve => {
                validate_wgsl_source("pixel_resolve.wgsl", wgsl_src)?;
                let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("pppixel_resolve_shader_reloaded"),
                    source: wgpu::ShaderSource::Wgsl(wgsl_src.into()),
                });
                self.resolve_pipeline = create_resolve_pipeline(device, &self.resolve_bgl, &shader);
                Ok(())
            }
            HotReloadShaderKind::PixelUi => self.pixel_ui.reload_shader(device, wgsl_src),
            HotReloadShaderKind::ParticlesSim => {
                self.gpu_particles.reload_sim_shader(device, wgsl_src)
            }
            HotReloadShaderKind::ParticlesRender => {
                self.gpu_particles.reload_render_shader(device, wgsl_src)
            }
        }
    }

    pub fn reset_gpu_particles(&mut self, queue: &wgpu::Queue, epoch: u64, seed: u64) {
        self.gpu_particles.reset_for_epoch(queue, epoch, seed);
    }

    /// Steps only the Pass 0b GPU particle compute shader for deterministic multi-frame headless warmup.
    pub fn step_gpu_sim_only(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        world: &World,
        dt: f32,
    ) {
        if !GpuParticlePass::has_gpu_emitters(world) {
            return;
        }
        self.sync_tile_surface_tex(device, queue, &world.tilemap);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("pppixel_gpu_particle_warmup_step"),
        });
        if world.style.voxel_gi.enabled {
            let xforms = world.resolve_all_world_transforms();
            let az = world.settings.sun_azimuth_deg.to_radians();
            let el = world.settings.sun_elevation_deg.to_radians();
            let sun = Vec3::new(el.cos() * az.sin(), el.sin(), el.cos() * az.cos()).normalize();
            let gi_resized = self
                .voxel_gi
                .execute(device, queue, &mut encoder, world, &xforms, sun);
            if gi_resized {
                self.rebuild_resolve_bg(device);
                self.gpu_particles
                    .rebind_sim(device, &self.tile_surface_view, &self.voxel_gi.occ_view);
            }
        }
        let (gi_origin, gi_voxel_size, gi_dims) = self.voxel_gi.grid_origin_and_size();
        self.gpu_particles.encode_step(
            queue,
            &mut encoder,
            world,
            dt,
            gi_origin,
            gi_voxel_size,
            gi_dims,
        );
        queue.submit(Some(encoder.finish()));
    }

    /// Hot-reloads a WGSL shader file from disk after `naga` validation.
    pub fn reload_wgsl_from_path(
        &mut self,
        device: &wgpu::Device,
        kind: HotReloadShaderKind,
        path: &Path,
    ) -> Result<(), String> {
        let src = std::fs::read_to_string(path)
            .map_err(|e| format!("Failed to read WGSL file {}: {e}", path.display()))?;
        self.reload_wgsl_from_source(device, kind, &src)
    }

    pub fn ensure_virtual_size(&mut self, device: &wgpu::Device, w: u32, h: u32) {
        let w = w.clamp(160, 1920);
        let h = h.clamp(90, 1080);
        if self.virtual_w == w && self.virtual_h == h {
            return;
        }
        self.virtual_w = w;
        self.virtual_h = h;
        let (rt0, rt1, gdepth) = create_gbuffer_targets(device, w * 2, h * 2);
        self.gbuf_rt0_view = rt0;
        self.gbuf_rt1_view = rt1;
        self.gbuf_depth_view = gdepth;
        let (ctex, cv, rdv) = create_virtual_targets(device, w, h);
        self.color_tex = ctex;
        self.color_view = cv;
        self.resolved_depth_view = rdv;
        self.rebuild_resolve_bg(device);
        self.present_bind_group = create_present_bg(
            device,
            &self.present_bind_group_layout,
            &self.color_view,
            &self.nearest_sampler,
            &self.present_uniform_buf,
        );
    }

    fn rebuild_resolve_bg(&mut self, device: &wgpu::Device) {
        self.resolve_bind_group = create_resolve_bg(
            device,
            &self.resolve_bgl,
            &self.resolve_uniform_buf,
            &self.gbuf_rt0_view,
            &self.gbuf_rt1_view,
            &self.gbuf_depth_view,
            &self.palette_lut_view,
            &self.voxel_gi.radiance_view,
            &self.nearest_sampler,
            &self.linear_sampler,
            &self.tile_surface_view,
        );
    }

    fn sync_tile_surface_tex(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        tm: &TileMap,
    ) {
        let dims = (tm.width.max(1), tm.height.max(1));
        if self.cached_surface_rev == tm.revision && self.cached_surface_dims == dims {
            return;
        }
        let bytes = tm.build_surface_field_rgba8();
        if self.cached_surface_dims != dims {
            let (tex, view) = create_rgba_texture(
                device,
                queue,
                "tile_surface_field_rgba8",
                dims.0,
                dims.1,
                &bytes,
            );
            self.tile_surface_tex = tex;
            self.tile_surface_view = view;
            self.cached_surface_dims = dims;
            self.rebuild_resolve_bg(device);
            self.gpu_particles
                .rebind_sim(device, &self.tile_surface_view, &self.voxel_gi.occ_view);
        } else {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.tile_surface_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &bytes,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(dims.0 * 4),
                    rows_per_image: Some(dims.1),
                },
                wgpu::Extent3d {
                    width: dims.0,
                    height: dims.1,
                    depth_or_array_layers: 1,
                },
            );
        }
        self.cached_surface_rev = tm.revision;
    }

    fn sync_palette_lut(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, palette: &PaletteConfig) {
        let sig = palette_signature(palette);
        if sig == self.cached_palette_sig {
            return;
        }
        if let Ok(layers) = palette.build_shading_lut_layers() {
            let (tex, view) = create_palette_lut_array_texture(device, queue, &layers);
            self.palette_lut_tex = tex;
            self.palette_lut_view = view;
            self.cached_palette_lut = layers[0].clone();
            self.cached_palette_sig = sig;
            self.ramp_quant_cache.clear();
            self.rebuild_resolve_bg(device);
            self.gpu_particles
                .rebind_render(device, &self.palette_lut_view, &self.nearest_sampler);
        }
    }

    /// Executes Passes 0..=4 into the internal `W × H` virtual pixel color target.
    fn encode_virtual_passes(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        world: &World,
    ) -> (u32, u32) {
        let target_w = if world.style.camera.virtual_resolution[0] >= 160 {
            world.style.camera.virtual_resolution[0]
        } else {
            world.settings.virtual_width
        };
        let target_h = if world.style.camera.virtual_resolution[1] >= 90 {
            world.style.camera.virtual_resolution[1]
        } else {
            world.settings.virtual_height
        };
        self.ensure_virtual_size(device, target_w, target_h);
        self.sync_palette_lut(device, queue, &world.style.palette);
        self.sync_tile_surface_tex(device, queue, &world.tilemap);

        self.gbuf_scratch_verts.clear();
        self.overlay_scratch_verts.clear();
        self.raw_scratch_verts.clear();
        self.sprite_scratch.clear();
        self.alpha_scratch_verts.clear();
        self.instance_scratch.clear();

        // 1. Rebuild cached static tilemap G-Buffer vertices when tilemap or palette changes
        let tm_dims = (world.tilemap.width, world.tilemap.height);
        if self.cached_tilemap_rev != world.tilemap.revision
            || self.cached_tilemap_dims != tm_dims
            || self.cached_tilemap_palette_sig != self.cached_palette_sig
        {
            self.cached_tilemap_verts.clear();
            self.raw_scratch_verts.clear();
            build_tilemap_mesh(&world.tilemap, &mut self.raw_scratch_verts);
            for v in &self.raw_scratch_verts {
                self.cached_tilemap_verts.push(vertex_to_gbuf_vertex(
                    v,
                    &world.style.palette,
                    &mut self.ramp_quant_cache,
                    0,
                    0,
                    true,
                    false,
                ));
            }
            self.raw_scratch_verts.clear();
            let tm_count = self.cached_tilemap_verts.len();
            if tm_count > self.tilemap_vbo_capacity {
                self.tilemap_vbo_capacity = tm_count.next_power_of_two();
                self.tilemap_vbo = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("static_tilemap_vbo"),
                    size: (self.tilemap_vbo_capacity * std::mem::size_of::<GbufSceneVertex>()) as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
            }
            if tm_count > 0 {
                queue.write_buffer(
                    &self.tilemap_vbo,
                    0,
                    bytemuck::cast_slice(&self.cached_tilemap_verts),
                );
            }
            self.tilemap_vert_count = tm_count as u32;
            self.cached_tilemap_rev = world.tilemap.revision;
            self.cached_tilemap_dims = tm_dims;
            self.cached_tilemap_palette_sig = self.cached_palette_sig;
        }

        if self.cached_asset_rev != world.asset_revision {
            self.face_atlas_cache.clear();
            let packed = pack_sprite_atlas(&world.sprite_assets);
            let (albedo_tex, albedo_view) = create_rgba_texture(
                device,
                queue,
                "sprite_atlas_albedo",
                packed.width,
                packed.height,
                &packed.albedo_rgba,
            );
            let (normal_tex, normal_view) = create_rgba_texture(
                device,
                queue,
                "sprite_atlas_normal",
                packed.width,
                packed.height,
                &packed.normal_rgba,
            );
            let _ = (albedo_tex, normal_tex);
            self.sprite_bind_group = create_sprite_bg(
                device,
                &self.sprite_bind_group_layout,
                &albedo_view,
                &normal_view,
                &self.nearest_sampler,
            );
            self.sprite_atlas_rects = packed.rects;
            self.cached_asset_rev = world.asset_revision;
        }

        let focus_pos = world.focus_position_xz();
        let world_xforms = world.resolve_all_world_transforms();
        let voxel_world_size = world.style.scale.voxel_world_size();
        let palette_binding_ver = compute_palette_binding_version(&world.style.palette);

        let sprite_index: HashMap<u32, usize> = world
            .sprite_assets
            .iter()
            .enumerate()
            .map(|(i, s)| (s.id, i))
            .collect();

        let mut vox_batches: BTreeMap<String, (FaceAtlasKey, Vec<VoxInstanceRaw>)> = BTreeMap::new();

        for ent in &world.entities {
            if !ent.active {
                continue;
            }
            let occluded_by_volume = world.occlusion_volumes.iter().any(|vol| {
                vol.active
                    && !vol.target_tags.is_empty()
                    && vol.contains_xz(focus_pos[0], focus_pos[1])
                    && vol.target_tags.iter().any(|tag| tag == &ent.tag)
            });
            if occluded_by_volume {
                continue;
            }
            let wt = world_xforms
                .get(&ent.id)
                .copied()
                .unwrap_or_else(|| WorldTransform::from_entity(ent));
            let is_sel = world.selected_entity == Some(ent.id);
            let mut rendered_custom = false;
            if let Some(model) = world.resolve_entity_vox(ent) {
                let asset_path = ent
                    .vox_asset
                    .clone()
                    .unwrap_or_else(|| format!("embedded://{}", model.id));
                let key = FaceAtlasKey {
                    asset_path: asset_path.clone(),
                    content_hash: model.content_hash.clone(),
                    voxel_size_bits: voxel_world_size.to_bits(),
                    palette_binding_version: palette_binding_ver.clone(),
                };
                let entry = self.face_atlas_cache.get_or_bake(
                    device,
                    queue,
                    &self.vox_atlas_bgl,
                    &self.nearest_sampler,
                    key.clone(),
                    model,
                    &world.style.palette,
                    voxel_world_size,
                );
                let scale = wt.scale.clamp(0.3, 3.0);
                let rot_q = wt.quat();
                // Push any translucent glass quads to Pass 3 alpha list
                if !entry.glass_vertices.is_empty() {
                    let wp_base = Vec3::from_array(wt.pos);
                    for gv in &entry.glass_vertices {
                        let p = wp_base + rot_q * (Vec3::from_array(gv.pos) * scale);
                        let n = (rot_q * Vec3::from_array(gv.normal)).normalize();
                        self.alpha_scratch_verts.push(Vertex {
                            pos: p.to_array(),
                            normal: n.to_array(),
                            color_mat: gv.color_mat,
                        });
                    }
                }
                let model_min_y = -model.pivot[1] * voxel_world_size;
                let model_height = (model.size[1].max(1) as f32) * voxel_world_size;
                let batch_sort_key = format!("{}#{}", key.asset_path, key.content_hash);
                vox_batches
                    .entry(batch_sort_key)
                    .or_insert_with(|| (key, Vec::new()))
                    .1
                    .push(VoxInstanceRaw {
                        pos_scale: [wt.pos[0], wt.pos[1], wt.pos[2], scale],
                        rot_quat: [rot_q.x, rot_q.y, rot_q.z, rot_q.w],
                        meta_sway: [
                            ent.hit_flash,
                            (ent.id & 0xFFFF) as f32,
                            if ent.emissive > 0.5 { 1.0 } else { 0.0 },
                            ent.sway_strength.clamp(0.0, 4.0),
                        ],
                        bounds_y: [model_min_y, model_height.max(0.05), 0.0, 0.0],
                    });
                self.raw_scratch_verts.clear();
                emit_vox_shadow_and_ring(wt, model, voxel_world_size, is_sel, &mut self.raw_scratch_verts);
                split_raw_verts_to_gbuf_or_overlay(
                    &self.raw_scratch_verts,
                    &world.style.palette,
                    &mut self.ramp_quant_cache,
                    ent.id as u16,
                    false,
                    &mut self.gbuf_scratch_verts,
                    &mut self.overlay_scratch_verts,
                );
                rendered_custom = true;
            }
            if !rendered_custom {
                if let Some(sid) = ent.sprite_id {
                    if let Some(&sidx) = sprite_index.get(&sid) {
                        let spr = &world.sprite_assets[sidx];
                        self.raw_scratch_verts.clear();
                        emit_sprite_atlas_quad(
                            ent,
                            wt,
                            spr,
                            world.time,
                            world.camera.yaw_deg,
                            is_sel,
                            &self.sprite_atlas_rects,
                            &mut self.sprite_scratch,
                            &mut self.raw_scratch_verts,
                        );
                        split_raw_verts_to_gbuf_or_overlay(
                            &self.raw_scratch_verts,
                            &world.style.palette,
                            &mut self.ramp_quant_cache,
                            ent.id as u16,
                            false,
                            &mut self.gbuf_scratch_verts,
                            &mut self.overlay_scratch_verts,
                        );
                        rendered_custom = true;
                    }
                }
            }
            if !rendered_custom {
                let mut posed = ent.clone();
                posed.pos = wt.pos;
                posed.yaw_deg = wt.yaw_deg;
                posed.pitch_deg = wt.pitch_deg;
                posed.roll_deg = wt.roll_deg;
                posed.scale = wt.scale;
                self.raw_scratch_verts.clear();
                build_entity_voxel_mesh(&posed, world.time, is_sel, &mut self.raw_scratch_verts);
                split_raw_verts_to_gbuf_or_overlay(
                    &self.raw_scratch_verts,
                    &world.style.palette,
                    &mut self.ramp_quant_cache,
                    ent.id as u16,
                    ent.hit_flash > 0.35,
                    &mut self.gbuf_scratch_verts,
                    &mut self.overlay_scratch_verts,
                );
            }
        }

        let mut vox_draw_ranges: Vec<(FaceAtlasKey, u32, u32)> = Vec::with_capacity(vox_batches.len());
        for (_, (key, list)) in vox_batches {
            if list.is_empty() {
                continue;
            }
            let start = self.instance_scratch.len() as u32;
            self.instance_scratch.extend_from_slice(&list);
            let end = self.instance_scratch.len() as u32;
            vox_draw_ranges.push((key, start, end));
        }

        self.raw_scratch_verts.clear();
        for zone in &world.zones {
            let is_sel = world.selected_zone.as_deref() == Some(zone.id.as_str());
            build_zone_mesh(zone, world.time, is_sel, &mut self.raw_scratch_verts);
        }
        for volume in &world.occlusion_volumes {
            build_occlusion_volume_mesh(volume, focus_pos, &mut self.raw_scratch_verts);
        }
        if let Some([min_x, min_z, max_x, max_z]) = world.zone_preview {
            push_rect_frame(
                &mut self.raw_scratch_verts,
                min_x,
                min_z,
                max_x,
                max_z,
                0.52,
                0.08,
                [1.0, 0.86, 0.34],
            );
        }
        for light in &world.lights {
            let is_sel = world.selected_light == Some(light.id);
            build_light_marker(light, world.settings.show_light_radii, is_sel, &mut self.raw_scratch_verts);
        }
        for emitter in &world.emitters {
            let is_sel = world.selected_emitter == Some(emitter.id);
            build_particle_emitter_mesh(emitter, world.time, is_sel, &mut self.raw_scratch_verts);
        }
        if !world.nav_path.is_empty() {
            build_nav_path_mesh(&world.nav_path, world.time, &mut self.raw_scratch_verts);
        }
        if world.physics.show_colliders {
            build_collider_gizmos(world, &world_xforms, &mut self.raw_scratch_verts);
            build_trigger_overlays_alpha(world, &world_xforms, &mut self.alpha_scratch_verts);
        }
        split_raw_verts_to_gbuf_or_overlay(
            &self.raw_scratch_verts,
            &world.style.palette,
            &mut self.ramp_quant_cache,
            0xFFFE,
            false,
            &mut self.gbuf_scratch_verts,
            &mut self.overlay_scratch_verts,
        );
        for np in &world.noise_rings {
            build_noise_pulse_mesh_alpha(np, &mut self.alpha_scratch_verts);
        }

        // Upload dynamic vertex/instance buffers
        let gbuf_vert_count = self.gbuf_scratch_verts.len();
        if gbuf_vert_count > self.gbuf_vertex_capacity {
            self.gbuf_vertex_capacity = gbuf_vert_count.next_power_of_two();
            self.gbuf_vertex_buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("gbuf_scene_vertices"),
                size: (self.gbuf_vertex_capacity * std::mem::size_of::<GbufSceneVertex>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        if gbuf_vert_count > 0 {
            queue.write_buffer(
                &self.gbuf_vertex_buf,
                0,
                bytemuck::cast_slice(&self.gbuf_scratch_verts),
            );
        }

        let overlay_vert_count = self.overlay_scratch_verts.len();
        if overlay_vert_count > self.overlay_vertex_capacity {
            self.overlay_vertex_capacity = overlay_vert_count.next_power_of_two();
            self.overlay_vertex_buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("overlay_unlit_vertices"),
                size: (self.overlay_vertex_capacity * std::mem::size_of::<Vertex>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        if overlay_vert_count > 0 {
            queue.write_buffer(
                &self.overlay_vertex_buf,
                0,
                bytemuck::cast_slice(&self.overlay_scratch_verts),
            );
        }

        let instance_count = self.instance_scratch.len();
        if instance_count > self.instance_capacity {
            self.instance_capacity = instance_count.next_power_of_two();
            self.instance_buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("vox_instance_buf"),
                size: (self.instance_capacity * std::mem::size_of::<VoxInstanceRaw>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        if instance_count > 0 {
            queue.write_buffer(
                &self.instance_buf,
                0,
                bytemuck::cast_slice(&self.instance_scratch),
            );
        }

        let sprite_vert_count = self.sprite_scratch.len();
        if sprite_vert_count > self.sprite_vbo_capacity {
            self.sprite_vbo_capacity = sprite_vert_count.next_power_of_two();
            self.sprite_vbo = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("sprite_atlas_vbo"),
                size: (self.sprite_vbo_capacity * std::mem::size_of::<SpriteVertex>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        if sprite_vert_count > 0 {
            queue.write_buffer(
                &self.sprite_vbo,
                0,
                bytemuck::cast_slice(&self.sprite_scratch),
            );
        }

        let alpha_vert_count = self.alpha_scratch_verts.len();
        if alpha_vert_count > self.alpha_vertex_capacity {
            self.alpha_vertex_capacity = alpha_vert_count.next_power_of_two();
            self.alpha_vertex_buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("alpha_vertices"),
                size: (self.alpha_vertex_capacity * std::mem::size_of::<Vertex>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        if alpha_vert_count > 0 {
            queue.write_buffer(
                &self.alpha_vertex_buf,
                0,
                bytemuck::cast_slice(&self.alpha_scratch_verts),
            );
        }

        // 2. Upload scene & resolve uniforms
        let shake_x = (world.time * 67.0).sin() * world.camera_shake * 0.28;
        let shake_z = (world.time * 83.0).cos() * world.camera_shake * 0.28;
        let cam_off = [
            world.camera_look_offset[0] + shake_x,
            world.camera_look_offset[1] + shake_z,
        ];
        let (vp, _) = world.camera.view_proj_offset(self.virtual_w, self.virtual_h, cam_off);
        let inv_vp = vp.inverse();
        let az = world.settings.sun_azimuth_deg.to_radians();
        let el = world.settings.sun_elevation_deg.to_radians();
        let sun = Vec3::new(el.cos() * az.sin(), el.sin(), el.cos() * az.cos()).normalize();

        let mut light_pos_rad = [[0.0f32; 4]; 16];
        let mut light_col_int = [[0.0f32; 4]; 16];
        let mut light_dir_inner = [[0.0, -1.0, 0.0, -2.0f32]; 16];
        let mut light_outer_wet = [[-2.0, 1.0, 0.0, 0.0f32]; 16];
        let lcount = world.lights.len().min(16);
        for (idx, l) in world.lights.iter().take(16).enumerate() {
            let flick = 1.0 + (world.time * 8.3 + (l.id as f32) * 2.1).sin() * l.flicker * 0.35;
            light_pos_rad[idx] = [l.pos[0], l.pos[1], l.pos[2], l.radius];
            light_col_int[idx] = [l.color[0], l.color[1], l.color[2], l.intensity * flick];
            let ldir = Vec3::from_array(l.dir).normalize_or_zero();
            let safe_dir = if ldir.length_squared() > 1e-4 {
                ldir
            } else {
                Vec3::NEG_Y
            };
            let is_spot = l.outer_cone_deg < 179.5;
            let inner_cos = if is_spot {
                l.inner_cone_deg.clamp(1.0, 179.0).to_radians().cos()
            } else {
                -2.0
            };
            let outer_cos = if is_spot {
                l.outer_cone_deg
                    .max(l.inner_cone_deg + 0.5)
                    .clamp(1.5, 179.5)
                    .to_radians()
                    .cos()
            } else {
                -2.0
            };
            light_dir_inner[idx] = [safe_dir.x, safe_dir.y, safe_dir.z, inner_cos];
            light_outer_wet[idx] = [outer_cos, l.wet_specular_boost.clamp(0.0, 8.0), 0.0, 0.0];
        }

        // PASS 0: Compute Shader Voxel GI
        let gi_resized = self
            .voxel_gi
            .execute(device, queue, encoder, world, &world_xforms, sun);
        if gi_resized {
            self.rebuild_resolve_bg(device);
            self.gpu_particles
                .rebind_sim(device, &self.tile_surface_view, &self.voxel_gi.occ_view);
        }
        let (gi_origin, gi_voxel_size, gi_dims) = self.voxel_gi.grid_origin_and_size();

        // PASS 0b: Optional 60Hz GPU Compute Particles
        if GpuParticlePass::has_gpu_emitters(world) {
            self.gpu_particles.encode_step(
                queue,
                encoder,
                world,
                FIXED_PHYSICS_DT,
                gi_origin,
                gi_voxel_size,
                gi_dims,
            );
            self.gpu_particles.prepare_render_uniforms(
                queue,
                vp,
                self.virtual_w,
                self.virtual_h,
                world,
                sun,
            );
        }

        let sf = &world.spatial_field;
        let wind_dir = if sf.enabled {
            normalize_dir_xz(sf.direction_xz)
        } else {
            Vec2::ZERO
        };

        let scene_uni = SceneUniforms {
            view_proj: vp.to_cols_array_2d(),
            sun_dir_night: [sun.x, sun.y, sun.z, world.settings.night],
            params0: [
                world.time,
                world.style.pixel_compression.dither_strength,
                world.style.palette.ramp_steps as f32,
                world.settings.debug_view.as_u32() as f32,
            ],
            params1: [
                if world.settings.show_grid { 1.0 } else { 0.0 },
                lcount as f32,
                self.virtual_w as f32,
                self.virtual_h as f32,
            ],
            light_pos_rad,
            light_col_int,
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
        };
        queue.write_buffer(&self.scene_uniform_buf, 0, bytemuck::bytes_of(&scene_uni));

        let night = world.settings.night;
        let bg_r = 0.08 * (1.0 - night) + 0.025 * night;
        let bg_g = 0.14 * (1.0 - night) + 0.042 * night;
        let bg_b = 0.22 * (1.0 - night) + 0.085 * night;
        let pc = &world.style.pixel_compression;
        let sil_rgb = parse_hex_color_f32(&pc.silhouette_color).unwrap_or([0.17, 0.11, 0.13]);
        let sil_mode = match pc.silhouette_mode {
            SilhouetteMode::TintDarkCool => 0.0,
            SilhouetteMode::SolidColor => 1.0,
            SilhouetteMode::Off => 2.0,
        };
        let ws = &world.water_surface;
        let wave_count = ws.waves.len().min(MAX_GERSTNER_WAVES);
        let mut gerstner_waves = [[0.0f32; 4]; 4];
        let mut gerstner_extra = [[0.0f32; 4]; 4];
        for (wi, w) in ws.waves.iter().take(MAX_GERSTNER_WAVES).enumerate() {
            gerstner_waves[wi] = [w.dir_xz[0], w.dir_xz[1], w.amplitude, w.wavelength.max(0.25)];
            gerstner_extra[wi] = [
                w.speed,
                w.steepness,
                if wi == 0 { ws.foam_shore_width } else { 0.0 },
                0.0,
            ];
        }
        let mut ripples_pos_age = [[0.0f32; 4]; 16];
        let mut ripples_meta = [[0.0f32; 4]; 16];
        for (ri, r) in world.ripples.iter().take(MAX_ACTIVE_RIPPLES).enumerate() {
            ripples_pos_age[ri] = [r.pos_xz[0], r.pos_xz[1], r.age, 1.0];
            ripples_meta[ri] = [r.amplitude, r.radius.max(0.15), r.speed, r.decay.max(0.25)];
        }

        let resolve_uni = ResolveUniforms {
            inv_view_proj: inv_vp.to_cols_array_2d(),
            sun_dir_night: [sun.x, sun.y, sun.z, night],
            gi_origin_voxel: [gi_origin[0], gi_origin[1], gi_origin[2], gi_voxel_size],
            gi_dims_enabled: [
                gi_dims[0] as f32,
                gi_dims[1] as f32,
                gi_dims[2] as f32,
                if world.style.voxel_gi.enabled { 1.0 } else { 0.0 },
            ],
            silhouette_rgba: [sil_rgb[0], sil_rgb[1], sil_rgb[2], sil_mode],
            compression0: [
                pc.silhouette_outline_px as f32,
                if pc.ground_outline { 1.0 } else { 0.0 },
                pc.convex_edge_highlight_steps as f32,
                pc.concave_crease_darken_steps as f32,
            ],
            compression1: [
                if pc.preserve_emissive_peaks { 1.0 } else { 0.0 },
                pc.dither_strength,
                world.style.palette.ramp_steps.max(2) as f32,
                world.settings.debug_view.as_u32() as f32,
            ],
            screen_params: [
                self.virtual_w as f32,
                self.virtual_h as f32,
                lcount as f32,
                world.time,
            ],
            bg_color_grid: [
                bg_r,
                bg_g,
                bg_b,
                if world.settings.show_grid { 1.0 } else { 0.0 },
            ],
            light_pos_rad,
            light_col_int,
            light_dir_inner,
            light_outer_wet,
            atmosphere_params: [
                world.settings.effective_time_of_day(),
                world.settings.fog_density.max(0.0),
                world.settings.global_wetness.clamp(0.0, 1.0),
                if ws.enabled { 1.0 } else { 0.0 },
            ],
            fog_color_pad: [
                world.settings.fog_color[0],
                world.settings.fog_color[1],
                world.settings.fog_color[2],
                ws.water_level_y,
            ],
            tilemap_bounds: [
                0.0,
                0.0,
                world.tilemap.width.max(1) as f32,
                world.tilemap.height.max(1) as f32,
            ],
            water_params: [
                wave_count as f32,
                ws.caustic_intensity.clamp(0.0, 4.0),
                ws.reflection_vertical_scale.clamp(0.15, 2.0),
                ws.reflection_intensity.clamp(0.0, 4.0),
            ],
            gerstner_waves,
            gerstner_extra,
            ripples_pos_age,
            ripples_meta,
        };
        queue.write_buffer(&self.resolve_uniform_buf, 0, bytemuck::bytes_of(&resolve_uni));

        let mut draw_calls = 0u32;
        let mut instanced_total_verts = 0u32;

        // PASS 1: 2x Supersampled Compact Voxel G-Buffer (2W x 2H)
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("pass1_voxel_gbuffer_2x"),
                color_attachments: &[
                    Some(wgpu::RenderPassColorAttachment {
                        view: &self.gbuf_rt0_view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: &self.gbuf_rt1_view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                ],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.gbuf_depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.gbuf_scene_pipeline);
            pass.set_bind_group(0, &self.scene_bind_group, &[]);
            if self.tilemap_vert_count > 0 {
                pass.set_vertex_buffer(0, self.tilemap_vbo.slice(..));
                pass.draw(0..self.tilemap_vert_count, 0..1);
                draw_calls += 1;
            }
            if gbuf_vert_count > 0 {
                pass.set_vertex_buffer(0, self.gbuf_vertex_buf.slice(..));
                pass.draw(0..gbuf_vert_count as u32, 0..1);
                draw_calls += 1;
            }
            if !vox_draw_ranges.is_empty() {
                pass.set_pipeline(&self.gbuf_vox_pipeline);
                pass.set_bind_group(0, &self.scene_bind_group, &[]);
                pass.set_vertex_buffer(1, self.instance_buf.slice(..));
                for (key, start, end) in &vox_draw_ranges {
                    if let Some(gpu_entry) = self.face_atlas_cache.get(key) {
                        if gpu_entry.vertex_count > 0 && *end > *start {
                            pass.set_bind_group(1, &gpu_entry.atlas_bind_group, &[]);
                            pass.set_vertex_buffer(0, gpu_entry.vbo.slice(..));
                            pass.draw(0..gpu_entry.vertex_count, *start..*end);
                            draw_calls += 1;
                            instanced_total_verts += gpu_entry.vertex_count * (*end - *start);
                        }
                    }
                }
            }
        }

        // PASS 2: Nonlinear Feature-Preserving Resolve + Palette Shading LUT (W x H)
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("pass2_pixel_resolve"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.color_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: bg_r as f64,
                            g: bg_g as f64,
                            b: bg_b as f64,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.resolved_depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.resolve_pipeline);
            pass.set_bind_group(0, &self.resolve_bind_group, &[]);
            pass.draw(0..3, 0..1);
            draw_calls += 1;
        }

        // PASS 3: Forward Translucent, 2D Sprites & 3D Gizmo Overlays (W x H, read-only depth)
        let has_gpu_particles = world.settings.debug_view == pppixel_core::DebugView::Lit
            && GpuParticlePass::has_gpu_emitters(world)
            && self.gpu_particles.active_count() > 0;
        if sprite_vert_count > 0
            || overlay_vert_count > 0
            || alpha_vert_count > 0
            || has_gpu_particles
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("pass3_forward_translucent_and_gizmos"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.color_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.resolved_depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            if sprite_vert_count > 0 {
                pass.set_pipeline(&self.sprite_pipeline);
                pass.set_bind_group(0, &self.scene_bind_group, &[]);
                pass.set_bind_group(1, &self.sprite_bind_group, &[]);
                pass.set_vertex_buffer(0, self.sprite_vbo.slice(..));
                pass.draw(0..sprite_vert_count as u32, 0..1);
                draw_calls += 1;
            }
            if overlay_vert_count > 0 {
                pass.set_pipeline(&self.overlay_unlit_pipeline);
                pass.set_bind_group(0, &self.scene_bind_group, &[]);
                pass.set_vertex_buffer(0, self.overlay_vertex_buf.slice(..));
                pass.draw(0..overlay_vert_count as u32, 0..1);
                draw_calls += 1;
            }
            if alpha_vert_count > 0 {
                pass.set_pipeline(&self.alpha_pipeline);
                pass.set_bind_group(0, &self.scene_bind_group, &[]);
                pass.set_vertex_buffer(0, self.alpha_vertex_buf.slice(..));
                pass.draw(0..alpha_vert_count as u32, 0..1);
                draw_calls += 1;
            }
            if has_gpu_particles && self.gpu_particles.draw(&mut pass) {
                draw_calls += 1;
            }
        }

        // PASS 4: Built-in In-Game Pixel UI (W x H)
        let (ui_verts, ui_draws) = self.pixel_ui.render(
            device,
            queue,
            encoder,
            &self.color_view,
            self.virtual_w,
            self.virtual_h,
            &world.ui_commands,
            &self.cached_palette_lut,
        );
        draw_calls += ui_draws;

        let total_verts = self.tilemap_vert_count
            + (gbuf_vert_count + overlay_vert_count + sprite_vert_count + alpha_vert_count) as u32
            + instanced_total_verts
            + ui_verts;
        (total_verts, draw_calls)
    }

    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        surface_view: &wgpu::TextureView,
        surface_w: u32,
        surface_h: u32,
        world: &World,
    ) {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("pppixel_frame_encoder"),
        });
        let (total_verts, mut draw_calls) =
            self.encode_virtual_passes(device, queue, &mut encoder, world);

        let fit = compute_integer_present_fit(
            surface_w,
            surface_h,
            self.virtual_w,
            self.virtual_h,
            world.style.camera.present_scale_mode,
        );
        queue.write_buffer(
            &self.present_uniform_buf,
            0,
            bytemuck::bytes_of(&PresentUniforms { fit }),
        );

        // PASS 5: Integer Nearest-Neighbor Pixel Present
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("pass5_integer_present"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: surface_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.02, g: 0.04, b: 0.07, a: 1.0 }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.present_pipeline);
            pass.set_bind_group(0, &self.present_bind_group, &[]);
            pass.draw(0..3, 0..1);
            draw_calls += 1;
        }

        queue.submit(Some(encoder.finish()));
        self.last_stats = FrameStats {
            vertices: total_verts,
            draw_calls,
            virtual_width: self.virtual_w,
            virtual_height: self.virtual_h,
        };
    }

    /// Headless offscreen render executing Passes 0..=4 and reading back tightly packed `W × H × 4` RGBA8 bytes
    /// with exact 256-byte row alignment.
    pub fn render_to_rgba(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        world: &World,
    ) -> Result<(u32, u32, Vec<u8>), String> {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("pppixel_offscreen_encoder"),
        });
        let (total_verts, draw_calls) =
            self.encode_virtual_passes(device, queue, &mut encoder, world);

        let w = self.virtual_w;
        let h = self.virtual_h;
        let padded_bpr = aligned_bytes_per_row(w);
        let buf_size = (padded_bpr as u64) * (h as u64);
        let need_alloc = match &self.readback_staging {
            Some((_, cap)) => *cap < buf_size,
            None => true,
        };
        if need_alloc {
            let buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("pppixel_readback_staging"),
                size: buf_size,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            self.readback_staging = Some((buf, buf_size));
        }
        let staging = &self.readback_staging.as_ref().unwrap().0;

        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.color_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bpr),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(Some(encoder.finish()));

        let slice = staging.slice(0..buf_size);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        device.poll(wgpu::Maintain::Wait);
        rx.recv()
            .map_err(|e| format!("GPU readback channel failed: {e}"))?
            .map_err(|e| format!("GPU buffer map failed: {e:?}"))?;

        let mapped = slice.get_mapped_range();
        let rgba = unpad_rgba_rows(&mapped, w, h, padded_bpr)?;
        drop(mapped);
        staging.unmap();

        self.last_stats = FrameStats {
            vertices: total_verts,
            draw_calls,
            virtual_width: w,
            virtual_height: h,
        };
        Ok((w, h, rgba))
    }
}

fn parse_hex_color_f32(hex: &str) -> Option<[f32; 3]> {
    let s = hex.trim().trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()? as f32 / 255.0;
    let g = u8::from_str_radix(&s[2..4], 16).ok()? as f32 / 255.0;
    let b = u8::from_str_radix(&s[4..6], 16).ok()? as f32 / 255.0;
    Some([r, g, b])
}

fn palette_signature(palette: &PaletteConfig) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mut mix = |byte: u8| {
        h ^= byte as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    };
    mix(palette.ramp_steps);
    for v in palette.warm_highlight_shift {
        for b in v.to_bits().to_le_bytes() {
            mix(b);
        }
    }
    for v in palette.cool_shadow_shift {
        for b in v.to_bits().to_le_bytes() {
            mix(b);
        }
    }
    for v in palette
        .dusk_highlight_shift
        .into_iter()
        .chain(palette.dusk_shadow_shift)
        .chain(palette.night_highlight_shift)
        .chain(palette.night_shadow_shift)
    {
        for b in v.to_bits().to_le_bytes() {
            mix(b);
        }
    }
    for ramp in &palette.ramps {
        mix(ramp.id);
        mix(ramp.material.as_u8());
        for b in ramp.base.as_bytes() {
            mix(*b);
        }
    }
    h
}

fn encode_normal_idx(n: [f32; 3]) -> u8 {
    let (ax, ay, az) = (n[0].abs(), n[1].abs(), n[2].abs());
    if ax >= ay && ax >= az {
        if n[0] >= 0.0 { 0 } else { 1 }
    } else if ay >= ax && ay >= az {
        if n[1] >= 0.0 { 2 } else { 3 }
    } else if n[2] >= 0.0 {
        4
    } else {
        5
    }
}

fn vertex_to_gbuf_vertex(
    v: &Vertex,
    palette: &PaletteConfig,
    quant_cache: &mut HashMap<([u8; 3], u8), u8>,
    object_id: u16,
    part_id: u16,
    layer_ground: bool,
    hit_flash: bool,
) -> GbufSceneVertex {
    let mat_raw = v.color_mat[3];
    let (mat_type, emissive_5b, mut flags) = if mat_raw > 2.5 && mat_raw < 3.5 {
        (MaterialType::Emissive, 28u8, 0u8)
    } else if mat_raw > 1.5 && mat_raw < 2.5 {
        (MaterialType::Emissive, 26u8, 0x04u8)
    } else if mat_raw > 0.5 && mat_raw < 1.5 {
        (MaterialType::Glass, 4u8, 0x02u8)
    } else {
        (MaterialType::Matte, 0u8, 0u8)
    };
    if hit_flash {
        flags |= 0x08;
    }
    let rgb_u8 = [
        (v.color_mat[0].clamp(0.0, 1.0) * 255.0).round() as u8,
        (v.color_mat[1].clamp(0.0, 1.0) * 255.0).round() as u8,
        (v.color_mat[2].clamp(0.0, 1.0) * 255.0).round() as u8,
    ];
    let cache_key = (rgb_u8, mat_type.as_u8());
    let ramp_id = if let Some(&cached) = quant_cache.get(&cache_key) {
        cached
    } else {
        let resolved = palette
            .quantize_to_ramp(rgb_u8, Some(mat_type))
            .or_else(|| palette.ramps.first().map(|r| r.id))
            .unwrap_or(1);
        if quant_cache.len() < 4096 {
            quant_cache.insert(cache_key, resolved);
        }
        resolved
    };
    let g_byte = (mat_type.as_u8() & 0x03)
        | (if layer_ground { 1u8 } else { 0u8 } << 2)
        | ((emissive_5b & 0x1F) << 3);
    let n_idx = encode_normal_idx(v.normal);
    let a_byte = (n_idx & 0x07) | ((flags & 0x1F) << 3);
    let packed_rt0 = (ramp_id as u32)
        | ((g_byte as u32) << 8)
        | (255u32 << 16)
        | ((a_byte as u32) << 24);
    let packed_rt1 = (object_id as u32) | ((part_id as u32) << 16);
    GbufSceneVertex {
        pos: v.pos,
        packed_rt0,
        packed_rt1,
    }
}

fn split_raw_verts_to_gbuf_or_overlay(
    raw: &[Vertex],
    palette: &PaletteConfig,
    quant_cache: &mut HashMap<([u8; 3], u8), u8>,
    object_id: u16,
    hit_flash: bool,
    gbuf_out: &mut Vec<GbufSceneVertex>,
    overlay_out: &mut Vec<Vertex>,
) {
    for v in raw {
        if v.color_mat[3] > 3.5 {
            overlay_out.push(*v);
        } else {
            gbuf_out.push(vertex_to_gbuf_vertex(
                v,
                palette,
                quant_cache,
                object_id,
                0,
                false,
                hit_flash,
            ));
        }
    }
}

fn create_palette_lut_array_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layers: &[PaletteShadingLut; 3],
) -> (wgpu::Texture, wgpu::TextureView) {
    let w = layers[0].width.max(2);
    let h = 256u32;
    let layer_bytes = (w * h * 4) as usize;
    let mut expanded = vec![0u8; layer_bytes * 3];
    for (layer_idx, lut) in layers.iter().enumerate() {
        let layer_base = layer_idx * layer_bytes;
        for ramp_id in 0..256u32 {
            let src_row =
                (lut.ramp_row_index[ramp_id as usize] as u32).min(lut.height.saturating_sub(1));
            let src_off = (src_row * w * 4) as usize;
            let dst_off = layer_base + (ramp_id * w * 4) as usize;
            let row_bytes = (w * 4) as usize;
            if src_off + row_bytes <= lut.rgba.len() && dst_off + row_bytes <= expanded.len() {
                expanded[dst_off..dst_off + row_bytes]
                    .copy_from_slice(&lut.rgba[src_off..src_off + row_bytes]);
            }
        }
    }
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("palette_shading_lut_256_x3"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 3,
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
            texture: &tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &expanded,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(w * 4),
            rows_per_image: Some(h),
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 3,
        },
    );
    let view = tex.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    });
    (tex, view)
}

fn create_gbuffer_targets(
    device: &wgpu::Device,
    w2: u32,
    h2: u32,
) -> (wgpu::TextureView, wgpu::TextureView, wgpu::TextureView) {
    let size = wgpu::Extent3d {
        width: w2.max(2),
        height: h2.max(2),
        depth_or_array_layers: 1,
    };
    let rt0 = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("gbuf_rt0_2x"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let rt1 = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("gbuf_rt1_2x"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let depth = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("gbuf_depth32f_2x"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    (
        rt0.create_view(&Default::default()),
        rt1.create_view(&Default::default()),
        depth.create_view(&Default::default()),
    )
}

fn create_resolve_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("pixel_resolve_bgl"),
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
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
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
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 4,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2Array,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 5,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D3,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 6,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 7,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 8,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
        ],
    })
}

fn create_resolve_pipeline(
    device: &wgpu::Device,
    bgl: &wgpu::BindGroupLayout,
    shader: &wgpu::ShaderModule,
) -> wgpu::RenderPipeline {
    let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("pixel_resolve_pl"),
        bind_group_layouts: &[bgl],
        push_constant_ranges: &[],
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("pass2_pixel_resolve_pipeline"),
        layout: Some(&pl),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_resolve"),
            buffers: &[],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_resolve"),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba8Unorm,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: true,
            depth_compare: wgpu::CompareFunction::Always,
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        multiview: None,
        cache: None,
    })
}

#[allow(clippy::too_many_arguments)]
fn create_resolve_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uni: &wgpu::Buffer,
    rt0: &wgpu::TextureView,
    rt1: &wgpu::TextureView,
    depth: &wgpu::TextureView,
    palette_lut: &wgpu::TextureView,
    voxel_gi: &wgpu::TextureView,
    nearest_sampler: &wgpu::Sampler,
    linear_sampler: &wgpu::Sampler,
    tile_surface: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("pixel_resolve_bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: uni.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(rt0) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(rt1) },
            wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(depth) },
            wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(palette_lut) },
            wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(voxel_gi) },
            wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::Sampler(nearest_sampler) },
            wgpu::BindGroupEntry { binding: 7, resource: wgpu::BindingResource::Sampler(linear_sampler) },
            wgpu::BindGroupEntry { binding: 8, resource: wgpu::BindingResource::TextureView(tile_surface) },
        ],
    })
}

fn create_scene_and_present_pipelines(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    surface_format: wgpu::TextureFormat,
    scene_bgl: &wgpu::BindGroupLayout,
    vox_atlas_bgl: &wgpu::BindGroupLayout,
    sprite_bgl: &wgpu::BindGroupLayout,
    present_bgl: &wgpu::BindGroupLayout,
) -> (
    wgpu::RenderPipeline,
    wgpu::RenderPipeline,
    wgpu::RenderPipeline,
    wgpu::RenderPipeline,
    wgpu::RenderPipeline,
    wgpu::RenderPipeline,
) {
    let scene_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("scene_pl"),
        bind_group_layouts: &[scene_bgl],
        push_constant_ranges: &[],
    });
    let gbuf_vox_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("gbuf_vox_pl"),
        bind_group_layouts: &[scene_bgl, vox_atlas_bgl],
        push_constant_ranges: &[],
    });
    let sprite_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("sprite_pl"),
        bind_group_layouts: &[scene_bgl, sprite_bgl],
        push_constant_ranges: &[],
    });
    let present_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("present_pl"),
        bind_group_layouts: &[present_bgl],
        push_constant_ranges: &[],
    });

    let gbuf_targets = [
        Some(wgpu::ColorTargetState {
            format: wgpu::TextureFormat::Rgba8Unorm,
            blend: Some(wgpu::BlendState::REPLACE),
            write_mask: wgpu::ColorWrites::ALL,
        }),
        Some(wgpu::ColorTargetState {
            format: wgpu::TextureFormat::Rgba8Unorm,
            blend: Some(wgpu::BlendState::REPLACE),
            write_mask: wgpu::ColorWrites::ALL,
        }),
    ];

    let gbuf_scene_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("pass1_gbuf_scene"),
        layout: Some(&scene_pl),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_gbuffer_scene"),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<GbufSceneVertex>() as wgpu::BufferAddress,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![
                    0 => Float32x3,
                    1 => Uint32,
                    2 => Uint32
                ],
            }],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_gbuffer_scene"),
            targets: &gbuf_targets,
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: Some(wgpu::Face::Back),
            front_face: wgpu::FrontFace::Ccw,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: true,
            depth_compare: wgpu::CompareFunction::LessEqual,
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        multiview: None,
        cache: None,
    });

    let gbuf_vox_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("pass1_gbuf_greedy_vox"),
        layout: Some(&gbuf_vox_pl),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_gbuffer_vox"),
            buffers: &[
                wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<VoxGreedyVertex>() as wgpu::BufferAddress,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![
                        0 => Float32x3,
                        1 => Float32x2,
                        2 => Uint32
                    ],
                },
                wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<VoxInstanceRaw>() as wgpu::BufferAddress,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![
                        3 => Float32x4,
                        4 => Float32x4,
                        5 => Float32x4,
                        6 => Float32x4
                    ],
                },
            ],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_gbuffer_vox"),
            targets: &gbuf_targets,
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: Some(wgpu::Face::Back),
            front_face: wgpu::FrontFace::Ccw,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: true,
            depth_compare: wgpu::CompareFunction::LessEqual,
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        multiview: None,
        cache: None,
    });

    let overlay_unlit_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("pass3_overlay_unlit"),
        layout: Some(&scene_pl),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_scene"),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Vertex>() as wgpu::BufferAddress,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![
                    0 => Float32x3,
                    1 => Float32x3,
                    2 => Float32x4
                ],
            }],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_scene"),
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
            front_face: wgpu::FrontFace::Ccw,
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
    });

    let sprite_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("pass3_sprite_atlas"),
        layout: Some(&sprite_pl),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_sprite"),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<SpriteVertex>() as wgpu::BufferAddress,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![
                    0 => Float32x3,
                    1 => Float32x2,
                    2 => Float32x3,
                    3 => Float32x3,
                    4 => Float32x4
                ],
            }],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_sprite"),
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
            front_face: wgpu::FrontFace::Ccw,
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
    });

    let alpha_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("pass3_alpha_translucent"),
        layout: Some(&scene_pl),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_scene"),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Vertex>() as wgpu::BufferAddress,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![
                    0 => Float32x3,
                    1 => Float32x3,
                    2 => Float32x4
                ],
            }],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_alpha"),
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
    });

    let present_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("pass5_integer_present"),
        layout: Some(&present_pl),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_present"),
            buffers: &[],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_present"),
            targets: &[Some(wgpu::ColorTargetState {
                format: surface_format,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview: None,
        cache: None,
    });

    (
        gbuf_scene_pipeline,
        gbuf_vox_pipeline,
        overlay_unlit_pipeline,
        sprite_pipeline,
        alpha_pipeline,
        present_pipeline,
    )
}

fn create_rgba_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    w: u32,
    h: u32,
    rgba: &[u8],
) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: w.max(1),
            height: h.max(1),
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
            texture: &tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(w.max(1) * 4),
            rows_per_image: Some(h.max(1)),
        },
        wgpu::Extent3d {
            width: w.max(1),
            height: h.max(1),
            depth_or_array_layers: 1,
        },
    );
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

fn create_sprite_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    albedo_view: &wgpu::TextureView,
    normal_view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("sprite_atlas_bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(albedo_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(normal_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

fn create_virtual_targets(
    device: &wgpu::Device,
    w: u32,
    h: u32,
) -> (wgpu::Texture, wgpu::TextureView, wgpu::TextureView) {
    let color_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("pixel_color_rt"),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("pixel_resolved_depth32f_rt"),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let color_view = color_tex.create_view(&Default::default());
    let depth_view = depth_tex.create_view(&Default::default());
    (color_tex, color_view, depth_view)
}

fn create_present_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    color_view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
    uniform_buf: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("present_bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(color_view) },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
            wgpu::BindGroupEntry { binding: 2, resource: uniform_buf.as_entire_binding() },
        ],
    })
}

fn push_quad(out: &mut Vec<Vertex>, p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3, normal: Vec3, color: [f32; 3], mat: f32) {
    let cm = [color[0], color[1], color[2], mat];
    let n = [normal.x, normal.y, normal.z];
    out.push(Vertex { pos: p0.to_array(), normal: n, color_mat: cm });
    out.push(Vertex { pos: p1.to_array(), normal: n, color_mat: cm });
    out.push(Vertex { pos: p2.to_array(), normal: n, color_mat: cm });
    out.push(Vertex { pos: p0.to_array(), normal: n, color_mat: cm });
    out.push(Vertex { pos: p2.to_array(), normal: n, color_mat: cm });
    out.push(Vertex { pos: p3.to_array(), normal: n, color_mat: cm });
}

fn push_box_quat(out: &mut Vec<Vertex>, center: Vec3, half: Vec3, rot: Quat, color: [f32; 3], mat: f32) {
    let x = rot * Vec3::new(half.x, 0.0, 0.0);
    let y = rot * Vec3::new(0.0, half.y, 0.0);
    let z = rot * Vec3::new(0.0, 0.0, half.z);
    let nx = (rot * Vec3::X).normalize();
    let ny = (rot * Vec3::Y).normalize();
    let nz = (rot * Vec3::Z).normalize();

    let side_c = [color[0] * 0.88, color[1] * 0.88, color[2] * 0.88];
    // +Y top
    push_quad(out, center - x + y - z, center - x + y + z, center + x + y + z, center + x + y - z, ny, color, mat);
    // +Z front
    push_quad(out, center - x - y + z, center + x - y + z, center + x + y + z, center - x + y + z, nz, side_c, mat);
    // -Z back
    push_quad(out, center + x - y - z, center - x - y - z, center - x + y - z, center + x + y - z, -nz, side_c, mat);
    // +X right
    push_quad(out, center + x - y + z, center + x - y - z, center + x + y - z, center + x + y + z, nx, side_c, mat);
    // -X left
    push_quad(out, center - x - y - z, center - x - y + z, center - x + y + z, center - x + y - z, -nx, side_c, mat);
}

fn push_box(out: &mut Vec<Vertex>, center: Vec3, half: Vec3, rot_y: f32, color: [f32; 3], mat: f32) {
    push_box_quat(out, center, half, Quat::from_rotation_y(rot_y), color, mat);
}

fn build_tilemap_mesh(tm: &TileMap, out: &mut Vec<Vertex>) {
    let tile_height_at = |gx: i32, gy: i32| -> f32 {
        let Some(idx) = tm.index(gx, gy) else { return -1.0 };
        let t = tm.tiles[idx];
        if t == 0 {
            return -1.0;
        }
        if t == 4 || t == 6 {
            0.16
        } else {
            (tm.heights[idx].max(1) as f32) * 0.35
        }
    };
    for gy in 0..tm.height {
        for gx in 0..tm.width {
            let idx = (gy * tm.width + gx) as usize;
            let tile = tm.tiles[idx];
            if tile == 0 {
                continue;
            }
            let h = if tile == 4 || tile == 6 {
                0.16
            } else {
                (tm.heights[idx].max(1) as f32) * 0.35
            };
            let checker = if (gx + gy) % 2 == 0 { 1.0 } else { 0.94 };
            let (col, mat) = match tile {
                1 => ([0.44 * checker, 0.48 * checker, 0.54 * checker], 0.0), // stone
                2 => ([0.26 * checker, 0.54 * checker, 0.31 * checker], 0.0), // grass
                3 => ([0.58 * checker, 0.40 * checker, 0.24 * checker], 0.0), // wood
                4 => ([0.14, 0.44, 0.62], 1.0),                               // water
                5 => ([0.34 * checker, 0.37 * checker, 0.45 * checker], 0.0), // wall
                6 => ([0.95, 0.35, 0.12], 2.0),                               // lava
                7 => ([0.78 * checker, 0.70 * checker, 0.49 * checker], 0.0), // sand
                _ => ([0.5, 0.5, 0.5], 0.0),
            };
            let x0 = gx as f32;
            let x1 = x0 + 1.0;
            let z0 = gy as f32;
            let z1 = z0 + 1.0;
            let y0 = -0.30;
            let y1 = h;
            let side = [col[0] * 0.88, col[1] * 0.88, col[2] * 0.88];
            push_quad(
                out,
                Vec3::new(x0, y1, z0),
                Vec3::new(x0, y1, z1),
                Vec3::new(x1, y1, z1),
                Vec3::new(x1, y1, z0),
                Vec3::Y,
                col,
                mat,
            );
            let ix = gx as i32;
            let iz = gy as i32;
            if tile_height_at(ix, iz + 1) < h - 1e-3 {
                push_quad(out, Vec3::new(x0, y0, z1), Vec3::new(x1, y0, z1), Vec3::new(x1, y1, z1), Vec3::new(x0, y1, z1), Vec3::Z, side, mat);
            }
            if tile_height_at(ix, iz - 1) < h - 1e-3 {
                push_quad(out, Vec3::new(x1, y0, z0), Vec3::new(x0, y0, z0), Vec3::new(x0, y1, z0), Vec3::new(x1, y1, z0), -Vec3::Z, side, mat);
            }
            if tile_height_at(ix + 1, iz) < h - 1e-3 {
                push_quad(out, Vec3::new(x1, y0, z1), Vec3::new(x1, y0, z0), Vec3::new(x1, y1, z0), Vec3::new(x1, y1, z1), Vec3::X, side, mat);
            }
            if tile_height_at(ix - 1, iz) < h - 1e-3 {
                push_quad(out, Vec3::new(x0, y0, z0), Vec3::new(x0, y0, z1), Vec3::new(x0, y1, z1), Vec3::new(x0, y1, z0), -Vec3::X, side, mat);
            }
        }
    }
}

fn push_ring(out: &mut Vec<Vertex>, center: Vec3, radius: f32, thickness: f32, segs: usize, color: [f32; 3]) {
    for i in 0..segs {
        let a0 = (i as f32 / segs as f32) * std::f32::consts::TAU;
        let a1 = ((i + 1) as f32 / segs as f32) * std::f32::consts::TAU;
        let r_in = (radius - thickness).max(0.05);
        let r_out = radius;
        let p0 = center + Vec3::new(a0.cos() * r_in, 0.0, a0.sin() * r_in);
        let p1 = center + Vec3::new(a0.cos() * r_out, 0.0, a0.sin() * r_out);
        let p2 = center + Vec3::new(a1.cos() * r_out, 0.0, a1.sin() * r_out);
        let p3 = center + Vec3::new(a1.cos() * r_in, 0.0, a1.sin() * r_in);
        push_quad(out, p0, p3, p2, p1, Vec3::Y, color, 4.0);
    }
}

fn build_entity_voxel_mesh(ent: &Entity, time: f32, selected: bool, out: &mut Vec<Vertex>) {
    let base = Vec3::new(ent.pos[0], ent.pos[1], ent.pos[2]);
    let s = ent.scale.clamp(0.3, 3.0);
    let rot = ent.yaw_deg.to_radians();
    let ent_q = Quat::from_euler(
        EulerRot::YXZ,
        ent.yaw_deg.to_radians(),
        ent.pitch_deg.to_radians(),
        ent.roll_deg.to_radians(),
    );
    let has_3d_tilt = ent.pitch_deg.abs() > 1e-3 || ent.roll_deg.abs() > 1e-3;
    let start_idx = out.len();
    let flash = ent.hit_flash.clamp(0.0, 1.0);
    let c = [
        ent.color[0] + (1.0 - ent.color[0]) * flash,
        ent.color[1] + (1.0 - ent.color[1]) * flash,
        ent.color[2] + (1.0 - ent.color[2]) * flash,
    ];
    let em_mat = if flash > 0.35 || ent.emissive > 0.3 { 3.0 } else { 0.0 };

    // Ground contact shadow pad
    push_box(out, base + Vec3::new(0.0, 0.015, 0.0), Vec3::new(0.46 * s, 0.012, 0.46 * s), rot, [0.08, 0.10, 0.14], 0.0);

    match ent.prefab {
        VoxelPrefab::House => {
            // Stone foundation + timber walls
            push_box(out, base + Vec3::new(0.0, 0.14 * s, 0.0), Vec3::new(0.88 * s, 0.14 * s, 0.72 * s), rot, [0.46, 0.47, 0.50], 0.0);
            push_box(out, base + Vec3::new(0.0, 0.68 * s, 0.0), Vec3::new(0.82 * s, 0.42 * s, 0.66 * s), rot, [0.84, 0.76, 0.62], 0.0);
            // Stepped voxel pitched roof (4 slices)
            for step in 0..4 {
                let f = step as f32;
                let ry = (1.18 + f * 0.16) * s;
                let rz = (0.76 - f * 0.16) * s;
                push_box(out, base + Vec3::new(0.0, ry, 0.0), Vec3::new(0.92 * s, 0.09 * s, rz.max(0.12 * s)), rot, c, 0.0);
            }
            // Glowing front windows
            let fwd = Mat3::from_rotation_y(rot) * Vec3::Z;
            let right = Mat3::from_rotation_y(rot) * Vec3::X;
            push_box(out, base + Vec3::new(0.0, 0.66 * s, 0.0) + fwd * (0.67 * s) - right * (0.34 * s), Vec3::new(0.13 * s, 0.14 * s, 0.04 * s), rot, [1.0, 0.82, 0.40], 3.0);
            push_box(out, base + Vec3::new(0.0, 0.66 * s, 0.0) + fwd * (0.67 * s) + right * (0.34 * s), Vec3::new(0.13 * s, 0.14 * s, 0.04 * s), rot, [1.0, 0.82, 0.40], 3.0);
            // Chimney
            push_box(out, base + Vec3::new(0.0, 1.65 * s, 0.0) + right * (0.45 * s) - fwd * (0.2 * s), Vec3::new(0.14 * s, 0.32 * s, 0.14 * s), rot, [0.42, 0.38, 0.38], 0.0);
        }
        VoxelPrefab::Tower => {
            push_box(out, base + Vec3::new(0.0, 0.35 * s, 0.0), Vec3::new(0.68 * s, 0.35 * s, 0.68 * s), rot, [0.44, 0.47, 0.54], 0.0);
            push_box(out, base + Vec3::new(0.0, 1.35 * s, 0.0), Vec3::new(0.54 * s, 0.72 * s, 0.54 * s), rot, c, 0.0);
            push_box(out, base + Vec3::new(0.0, 2.18 * s, 0.0), Vec3::new(0.66 * s, 0.16 * s, 0.66 * s), rot, [0.50, 0.54, 0.62], 0.0);
            // 4 corner crenellations + glowing beacon core
            for (ox, oz) in [(-0.48, -0.48), (0.48, -0.48), (-0.48, 0.48), (0.48, 0.48)] {
                let off = Mat3::from_rotation_y(rot) * Vec3::new(ox * s, 0.0, oz * s);
                push_box(out, base + Vec3::new(0.0, 2.46 * s, 0.0) + off, Vec3::new(0.14 * s, 0.14 * s, 0.14 * s), rot, c, 0.0);
            }
            push_box(out, base + Vec3::new(0.0, 2.52 * s, 0.0), Vec3::new(0.22 * s, 0.22 * s, 0.22 * s), rot, [1.0, 0.72, 0.32], 3.0);
        }
        VoxelPrefab::Tree => {
            push_box(out, base + Vec3::new(0.0, 0.36 * s, 0.0), Vec3::new(0.15 * s, 0.36 * s, 0.15 * s), rot, [0.45, 0.29, 0.18], 0.0);
            for tier in 0..4 {
                let tf = tier as f32;
                let rad = (0.58 - tf * 0.12) * s;
                let shade = 0.85 + tf * 0.07;
                push_box(
                    out,
                    base + Vec3::new(0.0, (0.76 + tf * 0.30) * s, 0.0),
                    Vec3::new(rad, 0.17 * s, rad),
                    rot + tf * 0.2,
                    [c[0] * shade, c[1] * shade, c[2] * shade],
                    0.0,
                );
            }
        }
        VoxelPrefab::Crate => {
            push_box(out, base + Vec3::new(0.0, 0.34 * s, 0.0), Vec3::new(0.36 * s, 0.34 * s, 0.36 * s), rot, c, 0.0);
            push_box(out, base + Vec3::new(0.0, 0.34 * s, 0.0), Vec3::new(0.39 * s, 0.07 * s, 0.39 * s), rot, [0.35, 0.24, 0.15], 0.0);
            push_box(out, base + Vec3::new(0.24 * s, 0.22 * s, 0.28 * s), Vec3::new(0.22 * s, 0.22 * s, 0.22 * s), rot + 0.3, [c[0] * 0.85, c[1] * 0.85, c[2] * 0.85], 0.0);
        }
        VoxelPrefab::Crystal => {
            let bob = (time * 2.8 + ent.id as f32).sin() * 0.12 * s;
            push_box(out, base + Vec3::new(0.0, 0.18 * s, 0.0), Vec3::new(0.42 * s, 0.18 * s, 0.42 * s), rot, [0.38, 0.42, 0.50], 0.0);
            push_box(out, base + Vec3::new(0.0, 0.88 * s + bob, 0.0), Vec3::new(0.22 * s, 0.46 * s, 0.22 * s), rot + time * 0.8, c, 3.0);
            push_box(out, base + Vec3::new(0.0, 1.44 * s + bob, 0.0), Vec3::new(0.11 * s, 0.16 * s, 0.11 * s), rot + time * 0.8, [0.85, 0.98, 1.0], 3.0);
        }
        VoxelPrefab::Hero => {
            let hop = (time * 5.0 + ent.id as f32).sin().abs() * 0.05 * s;
            let r_vec = Mat3::from_rotation_y(rot) * Vec3::X;
            let f_vec = Mat3::from_rotation_y(rot) * Vec3::Z;
            // Boots
            push_box(out, base + Vec3::new(0.0, 0.14 * s, 0.0) - r_vec * (0.11 * s), Vec3::new(0.09 * s, 0.14 * s, 0.10 * s), rot, [0.22, 0.18, 0.16], 0.0);
            push_box(out, base + Vec3::new(0.0, 0.14 * s, 0.0) + r_vec * (0.11 * s), Vec3::new(0.09 * s, 0.14 * s, 0.10 * s), rot, [0.22, 0.18, 0.16], 0.0);
            // Tunic + cape
            push_box(out, base + Vec3::new(0.0, 0.50 * s + hop, 0.0), Vec3::new(0.22 * s, 0.24 * s, 0.16 * s), rot, c, em_mat);
            push_box(out, base + Vec3::new(0.0, 0.48 * s + hop, 0.0) - f_vec * (0.17 * s), Vec3::new(0.20 * s, 0.24 * s, 0.05 * s), rot, [0.88, 0.34, 0.28], 0.0);
            // Head + golden hair/hat
            push_box(out, base + Vec3::new(0.0, 0.88 * s + hop, 0.0), Vec3::new(0.18 * s, 0.17 * s, 0.18 * s), rot, [0.95, 0.80, 0.66], 0.0);
            push_box(out, base + Vec3::new(0.0, 1.04 * s + hop, 0.0), Vec3::new(0.21 * s, 0.07 * s, 0.21 * s), rot, [0.96, 0.78, 0.35], 0.0);
        }
        VoxelPrefab::Mech => {
            let r_vec = Mat3::from_rotation_y(rot) * Vec3::X;
            let f_vec = Mat3::from_rotation_y(rot) * Vec3::Z;
            push_box(out, base + Vec3::new(0.0, 0.25 * s, 0.0) - r_vec * (0.20 * s), Vec3::new(0.12 * s, 0.25 * s, 0.15 * s), rot, [0.28, 0.32, 0.38], 0.0);
            push_box(out, base + Vec3::new(0.0, 0.25 * s, 0.0) + r_vec * (0.20 * s), Vec3::new(0.12 * s, 0.25 * s, 0.15 * s), rot, [0.28, 0.32, 0.38], 0.0);
            push_box(out, base + Vec3::new(0.0, 0.76 * s, 0.0), Vec3::new(0.36 * s, 0.30 * s, 0.28 * s), rot, c, em_mat);
            // Glowing visor
            push_box(out, base + Vec3::new(0.0, 0.82 * s, 0.0) + f_vec * (0.28 * s), Vec3::new(0.22 * s, 0.08 * s, 0.04 * s), rot, [0.36, 0.96, 0.82], 3.0);
            // Shoulder pauldrons
            push_box(out, base + Vec3::new(0.0, 0.88 * s, 0.0) - r_vec * (0.44 * s), Vec3::new(0.12 * s, 0.18 * s, 0.18 * s), rot, [c[0] * 0.8, c[1] * 0.8, c[2] * 0.8], 0.0);
            push_box(out, base + Vec3::new(0.0, 0.88 * s, 0.0) + r_vec * (0.44 * s), Vec3::new(0.12 * s, 0.18 * s, 0.18 * s), rot, [c[0] * 0.8, c[1] * 0.8, c[2] * 0.8], 0.0);
        }
        VoxelPrefab::Pillar => {
            push_box(out, base + Vec3::new(0.0, 0.14 * s, 0.0), Vec3::new(0.42 * s, 0.14 * s, 0.42 * s), rot, [0.46, 0.50, 0.56], 0.0);
            push_box(out, base + Vec3::new(0.0, 0.96 * s, 0.0), Vec3::new(0.28 * s, 0.68 * s, 0.28 * s), rot, c, 0.0);
            push_box(out, base + Vec3::new(0.0, 1.72 * s, 0.0), Vec3::new(0.40 * s, 0.12 * s, 0.40 * s), rot, [0.54, 0.58, 0.66], 0.0);
        }
    }

    if selected {
        push_ring(out, base + Vec3::new(0.0, 0.05, 0.0), 0.72 * s, 0.08, 16, [0.98, 0.82, 0.36]);
    }
    if has_3d_tilt {
        let yaw_inv = Quat::from_rotation_y(-rot);
        let delta_q = (ent_q * yaw_inv).normalize();
        for v in &mut out[start_idx..] {
            let rel = Vec3::from_array(v.pos) - base;
            v.pos = (base + delta_q * rel).to_array();
            v.normal = (delta_q * Vec3::from_array(v.normal)).normalize().to_array();
        }
    }
}

/// Face-culled 3D voxel mesher for Y-up `.vox` models (only exposed faces emitted)
pub fn bake_custom_vox_local_mesh(model: &VoxelModel, voxel_world_size: f32) -> Vec<Vertex> {
    let mut out = Vec::new();
    let sx = model.size[0] as usize;
    let sy = model.size[1] as usize;
    let sz = model.size[2] as usize;
    if sx == 0 || sy == 0 || sz == 0 || model.voxels.is_empty() {
        return out;
    }

    let dense_len = sx.saturating_mul(sy).saturating_mul(sz);
    let dense_occ = if dense_len <= 2_097_152 {
        let mut occ = vec![false; dense_len];
        for v in &model.voxels {
            let (vx, vy, vz) = (v.x as usize, v.y as usize, v.z as usize);
            if vx < sx && vy < sy && vz < sz && v.color[3] > 0 {
                occ[vy * sz * sx + vz * sx + vx] = true;
            }
        }
        Some(occ)
    } else {
        None
    };
    let sparse_occ: Option<HashSet<(u16, u16, u16)>> = if dense_occ.is_none() {
        Some(
            model
                .voxels
                .iter()
                .filter(|v| v.color[3] > 0)
                .map(|v| (v.x, v.y, v.z))
                .collect(),
        )
    } else {
        None
    };

    let is_filled = |x: i32, y: i32, z: i32| -> bool {
        if x < 0 || y < 0 || z < 0 || x >= sx as i32 || y >= sy as i32 || z >= sz as i32 {
            return false;
        }
        if let Some(ref occ) = dense_occ {
            occ[(y as usize) * sz * sx + (z as usize) * sx + (x as usize)]
        } else if let Some(ref set) = sparse_occ {
            set.contains(&(x as u16, y as u16, z as u16))
        } else {
            false
        }
    };

    let cell = voxel_world_size.max(1e-4);
    let px = model.pivot[0];
    let py = model.pivot[1];
    let pz = model.pivot[2];

    let x_vec = Vec3::new(cell, 0.0, 0.0);
    let y_vec = Vec3::new(0.0, cell, 0.0);
    let z_vec = Vec3::new(0.0, 0.0, cell);

    for v in &model.voxels {
        if v.color[3] == 0 {
            continue;
        }
        let vx = v.x as i32;
        let vy = v.y as i32;
        let vz = v.z as i32;
        let lx = (v.x as f32 - px) * cell;
        let ly = (v.y as f32 - py) * cell;
        let lz = (v.z as f32 - pz) * cell;
        let p000 = Vec3::new(lx, ly, lz);
        let p100 = p000 + x_vec;
        let p010 = p000 + y_vec;
        let p110 = p000 + x_vec + y_vec;
        let p001 = p000 + z_vec;
        let p101 = p000 + x_vec + z_vec;
        let p011 = p000 + y_vec + z_vec;
        let p111 = p000 + x_vec + y_vec + z_vec;

        let col = [
            v.color[0] as f32 / 255.0,
            v.color[1] as f32 / 255.0,
            v.color[2] as f32 / 255.0,
        ];
        let side = [col[0] * 0.9, col[1] * 0.9, col[2] * 0.9];
        let bottom = [col[0] * 0.78, col[1] * 0.78, col[2] * 0.78];
        let mat = if v.material == MaterialType::Emissive || v.emissive > 0 {
            3.0
        } else {
            0.0
        };

        if !is_filled(vx, vy + 1, vz) {
            push_quad(&mut out, p010, p011, p111, p110, Vec3::Y, col, mat);
        }
        if !is_filled(vx, vy - 1, vz) {
            push_quad(&mut out, p000, p100, p101, p001, -Vec3::Y, bottom, mat);
        }
        if !is_filled(vx, vy, vz + 1) {
            push_quad(&mut out, p001, p101, p111, p011, Vec3::Z, side, mat);
        }
        if !is_filled(vx, vy, vz - 1) {
            push_quad(&mut out, p100, p000, p010, p110, -Vec3::Z, side, mat);
        }
        if !is_filled(vx + 1, vy, vz) {
            push_quad(&mut out, p101, p100, p110, p111, Vec3::X, side, mat);
        }
        if !is_filled(vx - 1, vy, vz) {
            push_quad(&mut out, p000, p001, p011, p010, -Vec3::X, side, mat);
        }
    }
    out
}

fn emit_vox_shadow_and_ring(
    wt: WorldTransform,
    model: &VoxelModel,
    voxel_world_size: f32,
    selected: bool,
    out: &mut Vec<Vertex>,
) {
    let sx = model.size[0] as f32;
    let sz = model.size[2] as f32;
    let scale = wt.scale.clamp(0.3, 3.0);
    let cell = voxel_world_size.max(1e-4) * scale;
    let base = Vec3::new(wt.pos[0], wt.pos[1], wt.pos[2]);

    push_box(
        out,
        base + Vec3::new(0.0, 0.015, 0.0),
        Vec3::new(
            (sx * 0.5 * cell * 0.92).max(0.1),
            0.012,
            (sz * 0.5 * cell * 0.92).max(0.1),
        ),
        wt.yaw_deg.to_radians(),
        [0.08, 0.10, 0.14],
        0.0,
    );

    if selected {
        push_ring(
            out,
            base + Vec3::new(0.0, 0.05, 0.0),
            ((sx.max(sz) * 0.5) * cell * 1.15).max(0.35),
            0.08,
            16,
            [0.98, 0.82, 0.36],
        );
    }
}

/// HD-2D textured billboard sprite sampling the GPU Texture Atlas + auto-beveled normal map (6 vertices total).
fn emit_sprite_atlas_quad(
    ent: &Entity,
    wt: WorldTransform,
    spr: &PixelSpriteAsset,
    time: f32,
    camera_yaw_deg: f32,
    selected: bool,
    atlas_rects: &HashMap<(u32, usize), AtlasUvRect>,
    sprite_out: &mut Vec<SpriteVertex>,
    gizmo_out: &mut Vec<Vertex>,
) {
    if spr.frames.is_empty() || spr.width == 0 || spr.height == 0 {
        return;
    }
    let frame_idx = ((time * spr.fps.max(0.5)) as usize) % spr.frames.len();
    let Some(&uv) = atlas_rects.get(&(spr.id, frame_idx)) else {
        return;
    };
    let base = Vec3::new(wt.pos[0], wt.pos[1], wt.pos[2]);
    let scale = wt.scale.clamp(0.3, 3.0);
    let world_h = 1.15 * scale;
    let world_w = world_h * ((spr.width as f32) / (spr.height as f32).max(1.0));
    let rot = Mat3::from_rotation_y(camera_yaw_deg.to_radians());
    let right = rot * Vec3::X;
    let fwd = rot * Vec3::Z;
    let up = Vec3::Y;
    let half_w = world_w * 0.5;
    let tint_flash = [ent.color[0], ent.color[1], ent.color[2], ent.hit_flash];

    // Ground shadow ellipse
    push_box(
        gizmo_out,
        base + Vec3::new(0.0, 0.015, 0.0),
        Vec3::new(half_w * 0.65, 0.012, half_w * 0.45),
        camera_yaw_deg.to_radians(),
        [0.07, 0.09, 0.14],
        0.0,
    );

    let p0 = base - right * half_w + up * 0.03;
    let p1 = base + right * half_w + up * 0.03;
    let p2 = p1 + up * world_h;
    let p3 = p0 + up * world_h;
    let rv = right.to_array();
    let fv = fwd.to_array();
    let v0 = SpriteVertex { pos: p0.to_array(), uv: [uv.u0, uv.v1], right_vec: rv, fwd_vec: fv, tint_flash };
    let v1 = SpriteVertex { pos: p1.to_array(), uv: [uv.u1, uv.v1], right_vec: rv, fwd_vec: fv, tint_flash };
    let v2 = SpriteVertex { pos: p2.to_array(), uv: [uv.u1, uv.v0], right_vec: rv, fwd_vec: fv, tint_flash };
    let v3 = SpriteVertex { pos: p3.to_array(), uv: [uv.u0, uv.v0], right_vec: rv, fwd_vec: fv, tint_flash };
    sprite_out.extend_from_slice(&[v0, v1, v2, v0, v2, v3]);

    if selected {
        push_ring(gizmo_out, base + Vec3::new(0.0, 0.05, 0.0), 0.65 * scale, 0.08, 16, [0.98, 0.82, 0.36]);
    }
}

fn build_nav_path_mesh(path: &[[f32; 3]], time: f32, out: &mut Vec<Vertex>) {
    let pulse = 0.78 + 0.22 * (time * 5.0).sin();
    let col = [0.35 * pulse, 0.96 * pulse, 0.78 * pulse];
    for (idx, pt) in path.iter().enumerate() {
        let p = Vec3::new(pt[0], pt[1] + 0.07, pt[2]);
        let is_end = idx == 0 || idx + 1 == path.len();
        let r = if is_end { 0.24 } else { 0.14 };
        push_ring(out, p, r, 0.07, 12, if is_end { [1.0, 0.84, 0.38] } else { col });
        if idx + 1 < path.len() {
            let next = path[idx + 1];
            let q = Vec3::new(next[0], next[1] + 0.07, next[2]);
            let delta = q - p;
            let len = Vec3::new(delta.x, 0.0, delta.z).length();
            if len > 0.01 {
                let side = Vec3::new(-delta.z, 0.0, delta.x).normalize() * 0.06;
                push_quad(out, p - side, p + side, q + side, q - side, Vec3::Y, col, 4.0);
            }
        }
    }
}
fn build_light_marker(light: &PointLight, show_radii: bool, selected: bool, out: &mut Vec<Vertex>) {
    let p = Vec3::new(light.pos[0], light.pos[1], light.pos[2]);
    // Small glowing lantern voxel core
    push_box(out, p, Vec3::new(0.13, 0.16, 0.13), 0.0, light.color, 3.0);
    if show_radii || selected {
        let col = if selected { [0.98, 0.84, 0.38] } else { [light.color[0] * 0.75, light.color[1] * 0.75, light.color[2] * 0.75] };
        push_ring(out, Vec3::new(p.x, 0.40, p.z), light.radius * 0.42, if selected { 0.07 } else { 0.04 }, 24, col);
    }
}

fn hash01(mut seed: u32) -> f32 {
    seed ^= seed >> 16;
    seed = seed.wrapping_mul(0x7feb_352d);
    seed ^= seed >> 15;
    seed = seed.wrapping_mul(0x846c_a68b);
    seed ^= seed >> 16;
    (seed & 0x00ff_ffff) as f32 / 16_777_215.0
}

fn build_particle_emitter_mesh(
    em: &ParticleEmitter,
    time: f32,
    selected: bool,
    out: &mut Vec<Vertex>,
) {
    let origin = Vec3::new(em.pos[0], em.pos[1], em.pos[2]);
    if selected {
        push_ring(out, Vec3::new(origin.x, origin.y.max(0.26) + 0.04, origin.z), 0.55, 0.06, 18, [0.46, 0.96, 0.86]);
    }
    if !em.enabled || em.count == 0 || em.sim_mode == ParticleSimMode::GpuStateful {
        return;
    }
    let life = em.lifetime.clamp(0.2, 8.0);
    let count = em.count.min(200);
    let mat = if em.emissive { 3.0 } else { 0.0 };

    for idx in 0..count {
        let base_seed = em.id.wrapping_mul(4099).wrapping_add(idx.wrapping_mul(131));
        let phase = hash01(base_seed);
        let shifted = time + phase * life;
        let cycle = (shifted / life).floor() as u32;
        let age = shifted - (cycle as f32) * life;
        let u = (age / life).clamp(0.0, 1.0);

        let s = base_seed.wrapping_add(cycle.wrapping_mul(919));
        let rx = hash01(s.wrapping_add(1)) * 2.0 - 1.0;
        let ry = hash01(s.wrapping_add(2)) * 2.0 - 1.0;
        let rz = hash01(s.wrapping_add(3)) * 2.0 - 1.0;
        let vx_r = hash01(s.wrapping_add(4)) * 2.0 - 1.0;
        let vy_r = hash01(s.wrapping_add(5)) * 2.0 - 1.0;
        let vz_r = hash01(s.wrapping_add(6)) * 2.0 - 1.0;

        let spawn = origin + Vec3::new(rx * em.area[0], ry * em.area[1], rz * em.area[2]);
        let vel = Vec3::new(
            em.velocity[0] + vx_r * em.spread,
            em.velocity[1] + vy_r * em.spread * 0.45,
            em.velocity[2] + vz_r * em.spread,
        );
        let mut pos = spawn + vel * age + Vec3::new(0.0, 0.5 * em.gravity * age * age, 0.0);

        if em.preset == "magic" {
            let angle = age * 3.8 + phase * std::f32::consts::TAU;
            let orbit = 0.25 + 0.25 * (1.0 - u);
            pos.x += angle.cos() * orbit;
            pos.z += angle.sin() * orbit;
        } else if em.preset == "snow" {
            pos.x += (time * 1.9 + phase * 12.0).sin() * 0.35;
            pos.z += (time * 1.4 + phase * 9.0).cos() * 0.25;
        }
        pos.y = pos.y.max(0.18);

        let col = [
            em.color_start[0] + (em.color_end[0] - em.color_start[0]) * u,
            em.color_start[1] + (em.color_end[1] - em.color_start[1]) * u,
            em.color_start[2] + (em.color_end[2] - em.color_start[2]) * u,
        ];
        let size = (em.size_start + (em.size_end - em.size_start) * u).max(0.012);

        match em.shape {
            ParticleShape::Cube => {
                let yaw = phase * std::f32::consts::TAU + age * 2.4;
                push_box(out, pos, Vec3::splat(size), yaw, col, mat);
            }
            ParticleShape::Streak => {
                let stretch = (size * 4.4).clamp(0.08, 0.45);
                push_box(out, pos, Vec3::new(size * 0.75, stretch, size * 0.75), 0.0, col, mat);
            }
            ParticleShape::Ring => {
                let thickness = (0.065 * (1.0 - u * 0.65)).max(0.02);
                push_ring(out, Vec3::new(pos.x, origin.y.max(0.22), pos.z), size, thickness, 14, col);
            }
        }
    }
}

fn create_map_texture(device: &wgpu::Device, w: u32, h: u32) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("pppixel_map_occ_fog"),
        size: wgpu::Extent3d { width: w.max(1), height: h.max(1), depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

fn create_scene_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uni: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("scene_bg"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: uni.as_entire_binding(),
        }],
    })
}

fn push_rect_frame(
    out: &mut Vec<Vertex>,
    min_x: f32,
    min_z: f32,
    max_x: f32,
    max_z: f32,
    y: f32,
    thickness: f32,
    color: [f32; 3],
) {
    let x0 = min_x.min(max_x);
    let x1 = min_x.max(max_x);
    let z0 = min_z.min(max_z);
    let z1 = min_z.max(max_z);
    let cx = (x0 + x1) * 0.5;
    let cz = (z0 + z1) * 0.5;
    let hx = ((x1 - x0) * 0.5).max(0.1);
    let hz = ((z1 - z0) * 0.5).max(0.1);
    let t = thickness.max(0.03);
    push_box(out, Vec3::new(cx, y, z0), Vec3::new(hx + t, t * 0.7, t), 0.0, color, 3.0);
    push_box(out, Vec3::new(cx, y, z1), Vec3::new(hx + t, t * 0.7, t), 0.0, color, 3.0);
    push_box(out, Vec3::new(x0, y, cz), Vec3::new(t, t * 0.7, hz + t), 0.0, color, 3.0);
    push_box(out, Vec3::new(x1, y, cz), Vec3::new(t, t * 0.7, hz + t), 0.0, color, 3.0);
    for (px, pz) in [(x0, z0), (x1, z0), (x0, z1), (x1, z1)] {
        push_box(out, Vec3::new(px, y + 0.12, pz), Vec3::new(t * 1.4, 0.18, t * 1.4), 0.0, color, 3.0);
    }
}

fn build_zone_mesh(zone: &Zone, time: f32, selected: bool, out: &mut Vec<Vertex>) {
    let cx = (zone.min_x + zone.max_x) * 0.5;
    let cz = (zone.min_z + zone.max_z) * 0.5;
    let hx = ((zone.max_x - zone.min_x) * 0.5).max(0.25);
    let hz = ((zone.max_z - zone.min_z) * 0.5).max(0.25);

    if selected {
        push_rect_frame(
            out,
            zone.min_x,
            zone.min_z,
            zone.max_x,
            zone.max_z,
            zone.y.max(0.45) + 0.12,
            0.06,
            [1.0, 0.85, 0.36],
        );
    }

    let p = Vec3::new(cx, zone.y, cz);
    let phase = (cx * 1.7 + cz * 0.9).sin();
    let pulse = 0.76 + 0.24 * (time * 4.0 + phase).sin();
    let radius = hx.min(hz).clamp(0.45, 2.2);
    let col = if zone.active {
        [zone.color[0] * pulse, zone.color[1] * pulse, zone.color[2] * pulse]
    } else {
        [0.24, 0.27, 0.32]
    };
    let emissive = if zone.active { 3.0 } else { 0.0 };

    if zone.kind == "area" || zone.kind == "spawn" {
        push_ring(out, p + Vec3::new(0.0, 0.06, 0.0), radius, 0.08, 22, col);
        push_box(out, p + Vec3::new(0.0, 0.12, 0.0), Vec3::new(0.16, 0.12, 0.16), 0.0, col, emissive);
        return;
    }

    // Default generic trigger zone: pedestal beacon + outer boundary ring
    let body_col = if zone.active {
        [0.24 + zone.color[0] * 0.55, 0.24 + zone.color[1] * 0.55, 0.26 + zone.color[2] * 0.55]
    } else {
        [0.26, 0.28, 0.32]
    };
    push_box(out, p + Vec3::new(0.0, 0.18, 0.0), Vec3::new(0.30, 0.18, 0.26), 0.0, body_col, 0.0);
    push_box(out, p + Vec3::new(0.0, 0.38, 0.0), Vec3::new(0.14, 0.06, 0.14), 0.0, col, emissive);
    if zone.active {
        push_ring(out, p + Vec3::new(0.0, 0.06, 0.0), radius, 0.07, 20, col);
    }
}

fn build_occlusion_volume_mesh(
    volume: &OcclusionHideVolume,
    focus_pos: [f32; 2],
    out: &mut Vec<Vertex>,
) {
    if !volume.active || volume.contains_xz(focus_pos[0], focus_pos[1]) {
        return;
    }
    let min_x = volume.min[0].min(volume.max[0]);
    let max_x = volume.min[0].max(volume.max[0]);
    let min_z = volume.min[2].min(volume.max[2]);
    let max_z = volume.min[2].max(volume.max[2]);
    let cap_y = volume.max[1].max(volume.min[1]);
    let cx = (min_x + max_x) * 0.5;
    let cz = (min_z + max_z) * 0.5;
    let rx = ((max_x - min_x) * 0.5 - 0.08).max(0.2);
    let rz = ((max_z - min_z) * 0.5 - 0.08).max(0.2);
    push_box(
        out,
        Vec3::new(cx, cap_y, cz),
        Vec3::new(rx, 0.12, rz),
        0.0,
        volume.color,
        0.0,
    );
    let ridge = [
        (volume.color[0] * 1.18).min(1.0),
        (volume.color[1] * 1.18).min(1.0),
        (volume.color[2] * 1.18).min(1.0),
    ];
    push_box(
        out,
        Vec3::new(cx, cap_y + 0.18, cz),
        Vec3::new(rx * 0.72, 0.08, rz * 0.72),
        0.0,
        ridge,
        0.0,
    );
}

fn build_collider_gizmos(world: &World, xforms: &BTreeMap<u32, WorldTransform>, out: &mut Vec<Vertex>) {
    for ent in &world.entities {
        if (!ent.solid && !ent.is_trigger) || !ent.active {
            continue;
        }
        let wt = xforms
            .get(&ent.id)
            .copied()
            .unwrap_or_else(|| WorldTransform::from_entity(ent));
        let col = if ent.is_trigger {
            [0.86, 0.36, 0.98]
        } else {
            match ent.body_type.as_str() {
                "static" => [0.24, 0.88, 0.98],
                "dynamic" => [0.32, 0.98, 0.60],
                "kinematic" => [0.98, 0.82, 0.28],
                _ => [0.76, 0.80, 0.90],
            }
        };
        let y = wt.pos[1] + 0.14;
        if ent.collider_shape == "box" {
            let hx = ent.half_extents[0].max(0.1) * wt.scale;
            let hz = ent.half_extents[1].max(0.1) * wt.scale;
            push_rect_frame(
                out,
                wt.pos[0] - hx,
                wt.pos[2] - hz,
                wt.pos[0] + hx,
                wt.pos[2] + hz,
                y,
                0.045,
                col,
            );
        } else {
            let r = ent.radius.max(0.1) * wt.scale;
            push_ring(out, Vec3::new(wt.pos[0], y, wt.pos[2]), r, 0.048, 20, col);
        }
        let spd = (ent.vel[0] * ent.vel[0] + ent.vel[2] * ent.vel[2]).sqrt();
        if ent.body_type == "dynamic" && spd > 0.15 {
            let tip = Vec3::new(
                wt.pos[0] + ent.vel[0] * 0.18,
                y + 0.16,
                wt.pos[2] + ent.vel[2] * 0.18,
            );
            push_box(out, tip, Vec3::splat(0.065), 0.0, [1.0, 0.92, 0.36], 4.0);
        }
    }
    for contact in &world.collisions {
        let p = Vec3::new(contact.point[0], 0.34, contact.point[1]);
        let col = if contact.is_trigger {
            [0.88, 0.42, 1.0]
        } else if contact.hit_wall {
            [1.0, 0.56, 0.18]
        } else {
            [1.0, 0.26, 0.24]
        };
        push_ring(out, p, 0.24, 0.045, 14, col);
        push_box(out, p + Vec3::new(0.0, 0.08, 0.0), Vec3::splat(0.065), 0.0, [1.0, 0.94, 0.58], 4.0);
    }
}

fn build_noise_pulse_mesh_alpha(np: &NoisePulse, out: &mut Vec<Vertex>) {
    let u = (np.age / np.duration.max(0.05)).clamp(0.0, 1.0);
    let r = (0.4 + (np.max_radius - 0.4) * u).max(0.3);
    let fade = (1.0 - u).clamp(0.08, 0.85);
    let segs = 24usize;
    let r_in = (r - 0.12).max(0.08);
    let center = Vec3::new(np.pos[0], 0.42, np.pos[2]);
    for i in 0..segs {
        let a0 = (i as f32 / segs as f32) * std::f32::consts::TAU;
        let a1 = ((i + 1) as f32 / segs as f32) * std::f32::consts::TAU;
        let p0 = center + Vec3::new(a0.cos() * r_in, 0.0, a0.sin() * r_in);
        let p1 = center + Vec3::new(a0.cos() * r, 0.0, a0.sin() * r);
        let p2 = center + Vec3::new(a1.cos() * r, 0.0, a1.sin() * r);
        let p3 = center + Vec3::new(a1.cos() * r_in, 0.0, a1.sin() * r_in);
        push_quad(out, p0, p1, p2, p3, Vec3::Y, np.color, fade);
    }
}

fn build_trigger_overlays_alpha(world: &World, xforms: &BTreeMap<u32, WorldTransform>, out: &mut Vec<Vertex>) {
    for ent in &world.entities {
        if !ent.is_trigger || !ent.active {
            continue;
        }
        let wt = xforms
            .get(&ent.id)
            .copied()
            .unwrap_or_else(|| WorldTransform::from_entity(ent));
        let y = wt.pos[1] + 0.16;
        let hx = ent.half_extents[0].max(0.2) * wt.scale;
        let hz = ent.half_extents[1].max(0.2) * wt.scale;
        push_quad(
            out,
            Vec3::new(wt.pos[0] - hx, y, wt.pos[2] - hz),
            Vec3::new(wt.pos[0] - hx, y, wt.pos[2] + hz),
            Vec3::new(wt.pos[0] + hx, y, wt.pos[2] + hz),
            Vec3::new(wt.pos[0] + hx, y, wt.pos[2] - hz),
            Vec3::Y,
            [0.82, 0.36, 0.98],
            0.32,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sprite_atlas_shelf_packing_has_no_overlaps_and_valid_normals() {
        let world = World::template_arpg();
        let atlas = pack_sprite_atlas(&world.sprite_assets);
        assert!(atlas.width.is_power_of_two() && atlas.height.is_power_of_two());
        assert_eq!(atlas.albedo_rgba.len(), (atlas.width * atlas.height * 4) as usize);
        assert_eq!(atlas.normal_rgba.len(), atlas.albedo_rgba.len());
        let expected_frames: usize = world.sprite_assets.iter().map(|s| s.frames.len()).sum();
        assert_eq!(atlas.rects.len(), expected_frames);

        let rects: Vec<AtlasUvRect> = atlas.rects.values().copied().collect();
        for i in 0..rects.len() {
            assert!(rects[i].u0 >= 0.0 && rects[i].u1 <= 1.0 && rects[i].u1 > rects[i].u0);
            assert!(rects[i].v0 >= 0.0 && rects[i].v1 <= 1.0 && rects[i].v1 > rects[i].v0);
            for j in (i + 1)..rects.len() {
                let overlap_x = rects[i].u0 < rects[j].u1 && rects[i].u1 > rects[j].u0;
                let overlap_y = rects[i].v0 < rects[j].v1 && rects[i].v1 > rects[j].v0;
                assert!(!(overlap_x && overlap_y), "atlas frames {i} and {j} overlap");
            }
        }
    }

    #[test]
    fn vox_local_mesher_culls_hidden_interior_faces() {
        let mut model = VoxelModel::new_empty(1, "Solid2x2x2", 4, 4, 4);
        for z in 0..2u16 {
            for y in 0..2u16 {
                for x in 0..2u16 {
                    model.set_voxel(x, y, z, [200, 120, 80, 255]);
                }
            }
        }
        let verts = bake_custom_vox_local_mesh(&model, 1.0 / 16.0);
        assert_eq!(verts.len(), 144);
    }

    #[test]
    fn wgsl_shader_parses_and_validates() {
        validate_wgsl_source("shaders.wgsl", include_str!("shaders.wgsl"))
            .expect("shaders.wgsl validation failed");
        validate_wgsl_source("voxel_gi.wgsl", include_str!("voxel_gi.wgsl"))
            .expect("voxel_gi.wgsl validation failed");
        validate_wgsl_source("pixel_resolve.wgsl", include_str!("pixel_resolve.wgsl"))
            .expect("pixel_resolve.wgsl validation failed");
        validate_wgsl_source("pixel_ui.wgsl", include_str!("pixel_ui.wgsl"))
            .expect("pixel_ui.wgsl validation failed");
        assert!(validate_wgsl_source("broken.wgsl", "fn broken( { }").is_err());
    }

    #[test]
    fn emissive_1_voxel_peak_survives_2x2_resolve() {
        let matte = SubpixelGbufSample {
            ramp_id: 2,
            mat_type: MaterialType::Matte,
            emissive_5b: 0,
            depth: 0.40,
        };
        let lantern_eye = SubpixelGbufSample {
            ramp_id: 4,
            mat_type: MaterialType::Emissive,
            emissive_5b: 30,
            depth: 0.42,
        };
        let resolved = resolve_2x2_subpixels_cpu([matte, matte, lantern_eye, matte], true);
        assert_eq!(resolved.emissive_5b, 30);
        assert_eq!(resolved.ramp_id, 4);
        assert_eq!(resolved.mat_type, MaterialType::Emissive);
        assert!((resolved.depth - 0.40).abs() < 1e-6);

        let disabled = resolve_2x2_subpixels_cpu([matte, matte, lantern_eye, matte], false);
        assert_eq!(disabled.emissive_5b, 0);
        assert_eq!(disabled.ramp_id, 2);
    }

    #[test]
    fn render_to_rgba_256_byte_row_alignment_and_unpad_works() {
        assert_eq!(aligned_bytes_per_row(480), 2048); // 480 * 4 = 1920 -> 2048
        assert_eq!(aligned_bytes_per_row(320), 1280); // 320 * 4 = 1280 -> exact multiple
        assert_eq!(aligned_bytes_per_row(161), 768);  // 161 * 4 = 644 -> 768

        let (w, h) = (161u32, 3u32);
        let bpr = aligned_bytes_per_row(w);
        let mut padded = vec![0xAAu8; (bpr * h) as usize];
        for row in 0..h as usize {
            for col in 0..w as usize {
                let off = row * bpr as usize + col * 4;
                padded[off] = (row as u8) + 1;
                padded[off + 1] = (col & 0xFF) as u8;
                padded[off + 2] = 0x55;
                padded[off + 3] = 0xFF;
            }
        }
        let unpadded = unpad_rgba_rows(&padded, w, h, bpr).unwrap();
        assert_eq!(unpadded.len(), (w * h * 4) as usize);
        for row in 0..h as usize {
            let first = row * (w as usize) * 4;
            assert_eq!(unpadded[first], (row as u8) + 1);
            assert_eq!(unpadded[first + 2], 0x55);
            let last = first + ((w as usize) - 1) * 4;
            assert_eq!(unpadded[last + 1], ((w - 1) & 0xFF) as u8);
        }
    }

    #[test]
    fn integer_present_fit_handles_letterbox_and_crop() {
        let lb = compute_integer_present_fit(1280, 720, 480, 270, PresentScaleMode::IntegerLetterbox);
        // Integer scale = min(1280/480=2, 720/270=2) = 2 -> 960x540 inside 1280x720
        assert!((lb[0] - (1280.0 / 960.0)).abs() < 1e-5);
        assert!((lb[1] - (720.0 / 540.0)).abs() < 1e-5);

        let crop = compute_integer_present_fit(1280, 720, 480, 270, PresentScaleMode::IntegerCrop);
        // Integer scale = max(ceil(1280/480)=3, ceil(720/270)=3) = 3 -> 1440x810
        assert!((crop[0] - (1280.0 / 1440.0)).abs() < 1e-5);
        assert!((crop[1] - (720.0 / 810.0)).abs() < 1e-5);
    }

    #[test]
    fn headless_wgpu_six_pass_render_to_rgba_and_hot_reload_work() {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::all(),
            ..Default::default()
        });
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: None,
            force_fallback_adapter: false,
        }))
        .or_else(|| {
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                compatible_surface: None,
                force_fallback_adapter: true,
            }))
        });
        let Some(adapter) = adapter else {
            return;
        };
        let Ok((device, queue)) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("pppixel_headless_test_device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default().using_resolution(adapter.limits()),
                memory_hints: Default::default(),
            },
            None,
        )) else {
            return;
        };

        let mut world = World::template_arpg();
        world.style.camera.virtual_resolution = [480, 270];
        world.style.voxel_gi.enabled = true;
        world.style.voxel_gi.bounces = 2;
        world.ui_commands.push(pppixel_core::UiRenderCommand::Panel {
            x: 8,
            y: 8,
            w: 140,
            h: 32,
            ramp_id: 2,
            border_ramp_id: Some(3),
            nine_slice: true,
        });
        world.ui_commands.push(pppixel_core::UiRenderCommand::Text {
            x: 16,
            y: 16,
            text: "HP 100 生命".into(),
            ramp_id: 4,
            scale: 1,
        });
        world.ui_commands.push(pppixel_core::UiRenderCommand::Bar {
            x: 16,
            y: 28,
            w: 120,
            h: 6,
            fill_ratio: 0.75,
            fill_ramp_id: 5,
            bg_ramp_id: 2,
        });

        let mut renderer = PixelRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Rgba8Unorm,
            480,
            270,
        );
        let (w, h, rgba) = renderer
            .render_to_rgba(&device, &queue, &world)
            .expect("headless render_to_rgba failed");
        assert_eq!((w, h), (480, 270));
        assert_eq!(rgba.len(), 480 * 270 * 4);
        assert!(renderer.last_stats.draw_calls >= 3);

        let mut unique_rgb = std::collections::HashSet::new();
        for px in rgba.chunks_exact(4) {
            assert_eq!(px[3], 255);
            unique_rgb.insert([px[0], px[1], px[2]]);
        }
        assert!(
            unique_rgb.len() >= 8,
            "expected varied rendered palette colors, got only {}",
            unique_rgb.len()
        );

        // Hot-reload all 4 shaders live and verify broken WGSL is rejected safely.
        renderer
            .reload_wgsl_from_source(
                &device,
                HotReloadShaderKind::SceneAndPresent,
                include_str!("shaders.wgsl"),
            )
            .expect("scene reload failed");
        renderer
            .reload_wgsl_from_source(&device, HotReloadShaderKind::VoxelGi, include_str!("voxel_gi.wgsl"))
            .expect("voxel_gi reload failed");
        renderer
            .reload_wgsl_from_source(
                &device,
                HotReloadShaderKind::PixelResolve,
                include_str!("pixel_resolve.wgsl"),
            )
            .expect("pixel_resolve reload failed");
        renderer
            .reload_wgsl_from_source(&device, HotReloadShaderKind::PixelUi, include_str!("pixel_ui.wgsl"))
            .expect("pixel_ui reload failed");
        assert!(renderer
            .reload_wgsl_from_source(&device, HotReloadShaderKind::PixelResolve, "fn bad(")
            .is_err());

        // Render again after hot-reload to ensure pipelines remain valid.
        let (w2, h2, rgba2) = renderer
            .render_to_rgba(&device, &queue, &world)
            .expect("post-reload render_to_rgba failed");
        assert_eq!((w2, h2), (480, 270));
        assert_eq!(rgba, rgba2);
    }

    fn try_create_headless_gpu() -> Option<(wgpu::Device, wgpu::Queue)> {
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: None,
            force_fallback_adapter: false,
        }))
        .or_else(|| {
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                compatible_surface: None,
                force_fallback_adapter: true,
            }))
        })?;
        pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("pppixel_v4_test_device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default().using_resolution(adapter.limits()),
                memory_hints: Default::default(),
            },
            None,
        ))
        .ok()
    }

    fn mean_luma_center_roi(rgba: &[u8], w: u32, h: u32) -> f32 {
        let mut sum = 0.0f64;
        let mut count = 0u64;
        let x0 = w / 4;
        let x1 = (w * 3) / 4;
        let y0 = h / 4;
        let y1 = (h * 3) / 4;
        for y in y0..y1 {
            for x in x0..x1 {
                let off = ((y * w + x) * 4) as usize;
                sum += 0.299 * (rgba[off] as f64)
                    + 0.587 * (rgba[off + 1] as f64)
                    + 0.114 * (rgba[off + 2] as f64);
                count += 1;
            }
        }
        (sum / count.max(1) as f64) as f32
    }

    #[test]
    fn v4_wetness_specular_water_reflections_and_gpu_particles_headless() {
        validate_wgsl_source("shaders.wgsl", include_str!("shaders.wgsl")).unwrap();
        validate_wgsl_source("pixel_resolve.wgsl", include_str!("pixel_resolve.wgsl")).unwrap();
        let Some((device, queue)) = try_create_headless_gpu() else {
            return;
        };
        let mut renderer = PixelRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm, 320, 180);

        // 1. Wetness spotlight specular boost + DebugView::Wetness
        let mut wet_world = World::template_arpg();
        wet_world.entities.clear();
        wet_world.lights.clear();
        wet_world.style.camera.virtual_resolution = [320, 180];
        wet_world.style.voxel_gi.enabled = false;
        wet_world.settings.night = 0.85;
        wet_world.settings.time_of_day = Some(0.85);
        wet_world.camera.target = [10.0, 10.0];
        wet_world.camera.zoom = 1.6;
        let lid = wet_world.add_light("Spot", [10.0, 2.2, 10.0], [1.0, 0.92, 0.78], 8.0, 3.2, 0.0);
        if let Some(l) = wet_world.lights.iter_mut().find(|l| l.id == lid) {
            l.dir = [0.0, -1.0, 0.0];
            l.inner_cone_deg = 40.0;
            l.outer_cone_deg = 65.0;
            l.wet_specular_boost = 2.6;
        }
        let (_, _, dry_rgba) = renderer.render_to_rgba(&device, &queue, &wet_world).unwrap();
        let dry_luma = mean_luma_center_roi(&dry_rgba, 320, 180);

        for gy in 6..15 {
            for gx in 6..15 {
                wet_world.tilemap.set_wetness(gx, gy, 255);
            }
        }
        let (_, _, wet_rgba) = renderer.render_to_rgba(&device, &queue, &wet_world).unwrap();
        let wet_luma = mean_luma_center_roi(&wet_rgba, 320, 180);
        assert!(
            wet_luma >= dry_luma * 1.15,
            "expected wet spotlight luma ({wet_luma}) >= 1.15x dry ({dry_luma})"
        );

        wet_world.settings.debug_view = pppixel_core::DebugView::Wetness;
        let (_, _, wet_dbg) = renderer.render_to_rgba(&device, &queue, &wet_world).unwrap();
        assert!(wet_dbg.as_chunks::<4>().0.iter().any(|px| px[0] > 200 && px[0] == px[1] && px[1] == px[2]));

        // 2. Analytic water reflections + ripple difference
        let mut water_world = World::template_arpg();
        water_world.entities.clear();
        water_world.lights.clear();
        water_world.style.camera.virtual_resolution = [320, 180];
        water_world.style.voxel_gi.enabled = false;
        water_world.settings.night = 0.9;
        water_world.settings.time_of_day = Some(0.9);
        water_world.water_surface.enabled = true;
        for gy in 4..16 {
            for gx in 4..16 {
                water_world.tilemap.set(gx, gy, 4, 0);
            }
        }
        water_world.camera.target = [10.0, 10.0];
        water_world.camera.zoom = 1.6;
        let (_, _, dark_water) = renderer.render_to_rgba(&device, &queue, &water_world).unwrap();
        let dark_luma = mean_luma_center_roi(&dark_water, 320, 180);

        water_world.add_light("DockLamp", [10.0, 1.8, 10.0], [1.0, 0.85, 0.45], 7.0, 2.8, 0.0);
        let (_, _, lit_water) = renderer.render_to_rgba(&device, &queue, &water_world).unwrap();
        let lit_luma = mean_luma_center_roi(&lit_water, 320, 180);
        assert!(
            lit_luma >= dark_luma * 1.25,
            "expected lit water reflection luma ({lit_luma}) >= 1.25x dark ({dark_luma})"
        );

        pppixel_core::push_ripple(
            &mut water_world.ripples,
            pppixel_core::RippleImpulse {
                pos_xz: [10.0, 10.0],
                age: 0.35,
                amplitude: 0.14,
                radius: 0.65,
                speed: 1.8,
                decay: 0.8,
            },
        );
        let (_, _, ripple_water) = renderer.render_to_rgba(&device, &queue, &water_world).unwrap();
        assert_ne!(lit_water, ripple_water, "ripple impulse should alter water pixels");

        // 3. GPU Compute Particles determinism + hot-reload
        let mut p_world = World::template_arpg();
        p_world.style.camera.virtual_resolution = [320, 180];
        p_world.spatial_field.enabled = true;
        let em_id = p_world.add_emitter("leaves", [10.0, 2.2, 10.0]);
        if let Some(em) = p_world.emitters.iter_mut().find(|e| e.id == em_id) {
            em.max_particles = 2048;
        }
        p_world.sim_epoch = 42;
        renderer.reset_gpu_particles(&queue, p_world.sim_epoch, 43);
        for _ in 0..8 {
            p_world.time += FIXED_PHYSICS_DT;
            renderer.step_gpu_sim_only(&device, &queue, &p_world, FIXED_PHYSICS_DT);
        }
        let (_, _, p_img1) = renderer.render_to_rgba(&device, &queue, &p_world).unwrap();

        p_world.time = 0.0;
        renderer.reset_gpu_particles(&queue, p_world.sim_epoch, 43);
        for _ in 0..8 {
            p_world.time += FIXED_PHYSICS_DT;
            renderer.step_gpu_sim_only(&device, &queue, &p_world, FIXED_PHYSICS_DT);
        }
        let (_, _, p_img2) = renderer.render_to_rgba(&device, &queue, &p_world).unwrap();
        assert!(p_img1 == p_img2, "GPU particles with identical seed must be deterministic");

        renderer
            .reload_wgsl_from_source(
                &device,
                HotReloadShaderKind::ParticlesSim,
                include_str!("particles_sim.wgsl"),
            )
            .unwrap();
        renderer
            .reload_wgsl_from_source(
                &device,
                HotReloadShaderKind::ParticlesRender,
                include_str!("particles_render.wgsl"),
            )
            .unwrap();
        assert!(renderer
            .reload_wgsl_from_source(&device, HotReloadShaderKind::ParticlesSim, "broken wgsl")
            .is_err());
    }
}
