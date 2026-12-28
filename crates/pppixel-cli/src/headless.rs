use std::path::{Path, PathBuf};

use glam::{Mat4, Vec2, Vec3};
use image::RgbaImage;
use pppixel_core::{
    sha256_hex, AssetRegistry, Camera25DConfig, CameraProjection, GerstnerWave, LightingGrade,
    MultiLayerTileMap, OceanSurfaceConfig, PointLight25D, SimWorld, StyleDnaV5, TimeOfDay,
    ViewportTransform, WaterZone25D, WindFieldConfig, WorldPos25D, MAX_SWATCH_SLOTS,
};
use pppixel_gfx::{
    build_sakura_petals_mesh, pack_entity_id, CpuMesh3D, DebugViewMode, FrameTelemetry, MatLayer,
    NineSliceStyle, PlacedMesh3D, PresentFilterMode, RenderFrameInput, Renderer25D, UiNode,
    VoxAuditMetrics, VoxLoadOptions, VoxModel, LAYER_TAG_BODY, LAYER_TAG_GROUND,
};
use pppixel_runtime::RuntimeEngine;
use serde::{Deserialize, Serialize};

use crate::protocol::CliFailure;

const VRAM_BUDGET_BYTES: f32 = 512.0 * 1024.0 * 1024.0;
const WATCHDOG_BUDGET_US: u64 = 8_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureLayer {
    Stage,
    Ui,
    Composite,
}

impl CaptureLayer {
    pub fn parse(raw: &str) -> Result<Self, CliFailure> {
        match raw.to_ascii_lowercase().as_str() {
            "stage" => Ok(Self::Stage),
            "ui" => Ok(Self::Ui),
            "composite" => Ok(Self::Composite),
            _ => Err(CliFailure::usage(
                "render capture",
                format!("invalid --layer '{raw}' (expected stage | ui | composite)"),
            )),
        }
    }
}

pub fn parse_debug_mode(raw: &str) -> Result<DebugViewMode, CliFailure> {
    match raw.to_ascii_lowercase().as_str() {
        "final" => Ok(DebugViewMode::Final),
        "albedo" => Ok(DebugViewMode::Albedo),
        "normal" => Ok(DebugViewMode::Normal),
        "height" => Ok(DebugViewMode::Height),
        "canopy" => Ok(DebugViewMode::Canopy),
        "id" | "entity_id" => Ok(DebugViewMode::EntityId),
        "lighting" => Ok(DebugViewMode::Lighting),
        _ => Err(CliFailure::usage(
            "render capture",
            format!(
                "invalid --debug '{raw}' (expected final | albedo | normal | height | canopy | id | lighting)"
            ),
        )),
    }
}

/// Parses either a single debug mode or a comma-separated list (e.g. `normal,height,id`).
pub fn parse_debug_modes(raw: &str) -> Result<Vec<DebugViewMode>, CliFailure> {
    let mut out = Vec::new();
    for part in raw.split(',') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        out.push(parse_debug_mode(trimmed)?);
    }
    if out.is_empty() {
        return Err(CliFailure::usage(
            "render capture",
            "empty --debug list; expected final|albedo|normal|height|canopy|id|lighting",
        ));
    }
    Ok(out)
}

pub fn debug_mode_suffix(mode: DebugViewMode) -> &'static str {
    match mode {
        DebugViewMode::Final => "final",
        DebugViewMode::Albedo => "albedo",
        DebugViewMode::Normal => "normal",
        DebugViewMode::Height => "height",
        DebugViewMode::Canopy => "canopy",
        DebugViewMode::EntityId => "id",
        DebugViewMode::Lighting => "lighting",
    }
}

pub fn derive_multi_debug_out_path(base: &Path, mode: DebugViewMode) -> PathBuf {
    let stem = base
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("capture");
    let ext = base
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("png");
    base.with_file_name(format!("{stem}_{}.{ext}", debug_mode_suffix(mode)))
}
pub fn parse_viewport(raw: &str) -> Result<[u32; 2], CliFailure> {
    let (w_s, h_s) = raw.split_once('x').or_else(|| raw.split_once('X')).ok_or_else(|| {
        CliFailure::usage(
            "render capture",
            format!("invalid --viewport '{raw}' (expected WxH like 1280x720)"),
        )
    })?;
    let w: u32 = w_s.parse().map_err(|_| {
        CliFailure::usage("render capture", format!("invalid viewport width '{w_s}'"))
    })?;
    let h: u32 = h_s.parse().map_err(|_| {
        CliFailure::usage("render capture", format!("invalid viewport height '{h_s}'"))
    })?;
    if w < 64 || h < 64 || w > 8192 || h > 8192 {
        return Err(CliFailure::usage(
            "render capture",
            format!("viewport {w}x{h} out of supported range 64..=8192"),
        ));
    }
    Ok([w, h])
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelemetrySummary {
    pub total_cpu_ms: f32,
    pub pass1_relief_ms: f32,
    pub pass2_canopy_ms: f32,
    pub pass3_lighting_ms: f32,
    pub pass4_water_ssr_ms: f32,
    pub pass5_particles_ms: f32,
    pub pass6_present_ms: f32,
    pub pass7_ui_ms: f32,
    pub draw_calls: u32,
    pub relief_instances: u32,
    pub canopy_instances: u32,
    pub active_particles: u32,
    pub atlas_pages: u32,
    pub swatch_slots_used: u32,
    pub swatch_utilization: f32,
    pub total_vram_bytes: u64,
    pub vram_budget_ratio: f32,
    pub script_step_us: u64,
    pub watchdog_headroom_us: u64,
}

impl TelemetrySummary {
    pub fn from_telemetry(t: &FrameTelemetry, script_step_us: u64) -> Self {
        let vram = t.total_vram_bytes();
        Self {
            total_cpu_ms: t.total_cpu_ms,
            pass1_relief_ms: t.pass1_relief_ms,
            pass2_canopy_ms: t.pass2_canopy_ms,
            pass3_lighting_ms: t.pass3_lighting_ms,
            pass4_water_ssr_ms: t.pass4_water_ssr_ms,
            pass5_particles_ms: t.pass5_particles_ms,
            pass6_present_ms: t.pass6_present_ms,
            pass7_ui_ms: t.pass7_ui_ms,
            draw_calls: t.draw_calls,
            relief_instances: t.relief_instances,
            canopy_instances: t.canopy_instances,
            active_particles: t.active_gpu_particles,
            atlas_pages: t.atlas_pages,
            swatch_slots_used: t.swatch_slots_used,
            swatch_utilization: (t.swatch_slots_used as f32) / (MAX_SWATCH_SLOTS as f32),
            total_vram_bytes: vram,
            vram_budget_ratio: (vram as f32) / VRAM_BUDGET_BYTES,
            script_step_us,
            watchdog_headroom_us: WATCHDOG_BUDGET_US.saturating_sub(script_step_us),
        }
    }
}

impl From<&FrameTelemetry> for TelemetrySummary {
    fn from(t: &FrameTelemetry) -> Self {
        Self::from_telemetry(t, 0)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CaptureSummary {
    pub out_path: String,
    pub layer: CaptureLayer,
    pub width: u32,
    pub height: u32,
    pub pixel_sha256: String,
    pub non_zero_pixels: usize,
    pub backend: String,
    pub adapter: String,
    pub telemetry: TelemetrySummary,
}

pub struct HeadlessGpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub backend_name: String,
    pub adapter_name: String,
}

impl HeadlessGpu {
    pub fn initialize() -> Result<Self, CliFailure> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: false,
        }))
        .or_else(|| {
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                compatible_surface: None,
                force_fallback_adapter: true,
            }))
        })
        .ok_or_else(|| {
            CliFailure::gpu(
                "gpu.init",
                "no compatible hardware or software wgpu adapter found",
            )
        })?;
        let info = adapter.get_info();
        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("pppixel-cli.headless_device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                memory_hints: wgpu::MemoryHints::Performance,
            },
            None,
        ))
        .map_err(|err| CliFailure::gpu("gpu.init", format!("failed to request wgpu device: {err}")))?;
        Ok(Self {
            device,
            queue,
            backend_name: format!("{:?}", info.backend),
            adapter_name: info.name,
        })
    }
}

pub fn render_capture_to_png(
    gpu: &HeadlessGpu,
    engine: &mut RuntimeEngine,
    layer: CaptureLayer,
    viewport_size: [u32; 2],
    debug_mode: DebugViewMode,
    script_step_us: u64,
    out_path: &Path,
) -> Result<CaptureSummary, CliFailure> {
    engine.debug_mode = debug_mode;
    engine.rebuild_ui_nodes(viewport_size);
    let vp = engine.build_viewport(viewport_size[0], viewport_size[1]);

    let mut renderer = Renderer25D::new(
        &gpu.device,
        &engine.scene.camera_config,
        wgpu::TextureFormat::Rgba8UnormSrgb,
    )
    .map_err(|e| CliFailure::from_engine("render capture", &e))?;
    engine
        .upload_assets_to_renderer(&gpu.device, &gpu.queue, &mut renderer)
        .map_err(|e| CliFailure::from_engine("render capture", &e))?;

    let render_in = engine.build_render_input(&vp, 1.0 / 60.0);
    let (w, h, rgba) = match layer {
        CaptureLayer::Stage => renderer.capture_stage(&gpu.device, &gpu.queue, &render_in),
        CaptureLayer::Ui => {
            renderer.capture_ui(&gpu.device, &gpu.queue, viewport_size, Some(&vp), &engine.ui_roots)
        }
        CaptureLayer::Composite => {
            renderer.capture_composite(&gpu.device, &gpu.queue, viewport_size, &render_in)
        }
    }
    .map_err(|e| CliFailure::from_engine("render capture", &e))?;

    let non_zero_pixels = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|px| px[0] != 0 || px[1] != 0 || px[2] != 0 || px[3] != 0)
        .count();
    let pixel_sha256 = sha256_hex(&rgba);

    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|source| {
                CliFailure::from_engine(
                    "render capture",
                    &pppixel_core::EngineError::Io {
                        path: parent.to_path_buf(),
                        source,
                    },
                )
            })?;
        }
    }
    let img = RgbaImage::from_raw(w, h, rgba).ok_or_else(|| {
        CliFailure::gpu(
            "render capture",
            format!("captured buffer dimensions mismatch for {w}x{h}"),
        )
    })?;
    img.save(out_path).map_err(|err| {
        CliFailure::gpu(
            "render capture",
            format!("failed to save PNG '{}': {err}", out_path.display()),
        )
    })?;

    Ok(CaptureSummary {
        out_path: out_path.display().to_string(),
        layer,
        width: w,
        height: h,
        pixel_sha256,
        non_zero_pixels,
        backend: gpu.backend_name.clone(),
        adapter: gpu.adapter_name.clone(),
        telemetry: TelemetrySummary::from_telemetry(&renderer.last_telemetry, script_step_us),
    })
}

#[derive(Debug, Clone)]
pub struct VoxPlacementSpec {
    pub path: PathBuf,
    pub pos: [f32; 3],
    pub yaw_deg: f32,
    pub scale: f32,
    pub bob_strength: f32,
}

impl VoxPlacementSpec {
    /// Parses `<path>` or `<path>@x,y,z[,yaw_deg[,scale[,bob|bob=F32]]]`.
    pub fn parse(raw: &str) -> Result<Self, CliFailure> {
        let (path_str, xform_str) = match raw.rsplit_once('@') {
            Some((p, x)) => (p, Some(x)),
            None => (raw, None),
        };
        if path_str.is_empty() {
            return Err(CliFailure::usage("render vox-preview", "empty --vox path"));
        }
        let mut pos = [0.0f32, 0.9, 0.0];
        let mut yaw_deg = 0.0f32;
        let mut scale = 1.0f32;
        let mut bob_strength = 0.0f32;
        if let Some(xs) = xform_str {
            let parts: Vec<&str> = xs.split(',').map(str::trim).collect();
            if parts.len() < 3 || parts.len() > 6 {
                return Err(CliFailure::usage(
                    "render vox-preview",
                    format!(
                        "invalid --vox transform '{xs}' (expected x,y,z[,yaw_deg[,scale[,bob]]])"
                    ),
                ));
            }
            let parse_f = |s: &str, label: &str| -> Result<f32, CliFailure> {
                s.parse::<f32>().map_err(|_| {
                    CliFailure::usage("render vox-preview", format!("invalid {label} '{s}'"))
                })
            };
            pos[0] = parse_f(parts[0], "x")?;
            pos[1] = parse_f(parts[1], "y")?;
            pos[2] = parse_f(parts[2], "z")?;
            if parts.len() >= 4 {
                yaw_deg = parse_f(parts[3], "yaw_deg")?;
            }
            if parts.len() >= 5 {
                scale = parse_f(parts[4], "scale")?;
            }
            if parts.len() >= 6 {
                let tag = parts[5];
                if tag.eq_ignore_ascii_case("bob") {
                    bob_strength = 1.0;
                } else if let Some(val) = tag
                    .strip_prefix("bob=")
                    .or_else(|| tag.strip_prefix("BOB="))
                {
                    bob_strength = parse_f(val, "bob_strength")?.max(0.0);
                } else {
                    bob_strength = parse_f(tag, "bob_strength")?.max(0.0);
                }
            }
        }
        Ok(Self {
            path: PathBuf::from(path_str),
            pos,
            yaw_deg,
            scale,
            bob_strength,
        })
    }
}

#[derive(Debug, Clone)]
pub struct VoxPreviewOptions {
    pub placements: Vec<VoxPlacementSpec>,
    pub stage_size: [u32; 2],
    pub viewport_size: [u32; 2],
    pub yaw_deg: f32,
    pub pitch_deg: f32,
    pub fov_y_deg: f32,
    pub cam_distance: f32,
    pub target: [f32; 3],
    pub time_of_day: TimeOfDay,
    pub voxel_size: f32,
    pub ao_strength: f32,
    pub outline_strength: f32,
    pub harbor_backdrop: bool,
    pub supersample_2x: bool,
    pub posterize_steps: u8,
    pub present_filter: PresentFilterMode,
    pub studio_backdrop: bool,
    pub shimmer_strength: f32,
    pub sakura_petals: u32,
    pub time_sec: f32,
    pub auto_bob: bool,
    pub frames: u32,
    pub fps: f32,
    pub out_frames_dir: Option<PathBuf>,
    pub ocean_surface: OceanSurfaceConfig,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExplodedPartEntry {
    pub name: String,
    pub vox: String,
    pub base_pos: [f32; 3],
    pub explode_vec: [f32; 3],
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExplodedPartsManifest {
    pub voxel_size: Option<f32>,
    pub parts: Vec<ExplodedPartEntry>,
}

pub fn load_exploded_manifest_placements(
    manifest_path: &Path,
    explode_t: f32,
    origin_offset: [f32; 3],
) -> Result<(Vec<VoxPlacementSpec>, Option<f32>), CliFailure> {
    let raw = std::fs::read_to_string(manifest_path).map_err(|source| {
        CliFailure::from_engine(
            "render vox-preview",
            &pppixel_core::EngineError::Io {
                path: manifest_path.to_path_buf(),
                source,
            },
        )
    })?;
    let manifest: ExplodedPartsManifest = serde_json::from_str(&raw).map_err(|err| {
        CliFailure::usage(
            "render vox-preview",
            format!(
                "invalid exploded manifest '{}': {err}",
                manifest_path.display()
            ),
        )
    })?;
    let base_dir = manifest_path.parent().unwrap_or_else(|| Path::new("."));
    let t = explode_t.clamp(0.0, 2.0);
    let mut out = Vec::with_capacity(manifest.parts.len());
    for part in manifest.parts {
        out.push(VoxPlacementSpec {
            path: base_dir.join(&part.vox),
            pos: [
                origin_offset[0] + part.base_pos[0] + part.explode_vec[0] * t,
                origin_offset[1] + part.base_pos[1] + part.explode_vec[1] * t,
                origin_offset[2] + part.base_pos[2] + part.explode_vec[2] * t,
            ],
            yaw_deg: 0.0,
            scale: 1.0,
            bob_strength: 0.0,
        });
    }
    Ok((out, manifest.voxel_size))
}

#[derive(Debug, Clone, Serialize)]
pub struct VoxModelReport {
    pub path: String,
    pub voxel_dims: [usize; 3],
    pub voxel_count: usize,
    pub vertices: usize,
    pub triangles: usize,
    pub world_size: [f32; 3],
}

#[derive(Debug, Clone, Serialize)]
pub struct VoxPreviewSummary {
    pub out_path: String,
    pub width: u32,
    pub height: u32,
    pub stage_size: [u32; 2],
    pub pixel_sha256: String,
    pub non_zero_pixels: usize,
    pub backend: String,
    pub adapter: String,
    pub models: Vec<VoxModelReport>,
    pub telemetry: TelemetrySummary,
}

#[derive(Debug, Clone)]
pub struct VoxTurntableOptions {
    pub vox_path: PathBuf,
    pub views: u8,
    pub tile_stage: [u32; 2],
    pub tile_viewport: [u32; 2],
    pub time_of_day: TimeOfDay,
    pub voxel_size: f32,
    pub ao_strength: f32,
    pub outline_strength: f32,
    pub supersample_2x: bool,
    pub posterize_steps: u8,
    pub present_filter: PresentFilterMode,
    pub fov_y_deg: f32,
    pub pitch_deg: f32,
    pub cam_distance_override: Option<f32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct VoxAuditSummary {
    pub voxel_dims: [usize; 3],
    pub voxel_count: usize,
    pub bounding_fill_ratio: f32,
    pub palette_colors_used: usize,
    pub emissive_voxel_count: usize,
    pub ground_contact_voxels: usize,
    pub ground_contact_ratio: f32,
    pub connected_components: usize,
    pub floating_components: usize,
    pub largest_component_ratio: f32,
    pub warnings: Vec<String>,
}

impl From<VoxAuditMetrics> for VoxAuditSummary {
    fn from(m: VoxAuditMetrics) -> Self {
        Self {
            voxel_dims: m.voxel_dims,
            voxel_count: m.voxel_count,
            bounding_fill_ratio: m.bounding_fill_ratio,
            palette_colors_used: m.palette_colors_used,
            emissive_voxel_count: m.emissive_voxel_count,
            ground_contact_voxels: m.ground_contact_voxels,
            ground_contact_ratio: m.ground_contact_ratio,
            connected_components: m.connected_components,
            floating_components: m.floating_components,
            largest_component_ratio: m.largest_component_ratio,
            warnings: m.warnings,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TurntableViewReport {
    pub label: String,
    pub yaw_deg: f32,
    pub pitch_deg: f32,
    pub cam_distance: f32,
    pub grid_cell: [u32; 2],
}

#[derive(Debug, Clone, Serialize)]
pub struct VoxTurntableSummary {
    pub out_path: String,
    pub width: u32,
    pub height: u32,
    pub grid: [u32; 2],
    pub tile_viewport: [u32; 2],
    pub tile_stage: [u32; 2],
    pub pixel_sha256: String,
    pub backend: String,
    pub adapter: String,
    pub model: VoxModelReport,
    pub audit: VoxAuditSummary,
    pub views: Vec<TurntableViewReport>,
}

fn build_harbor_backdrop_mesh() -> CpuMesh3D {
    let mut mesh = CpuMesh3D::new();
    let ground_eid = pack_entity_id(LAYER_TAG_GROUND, 1);

    // Deep sandy/slate seabed beneath the entire harbor basin so water depth refraction & foam read naturally.
    mesh.push_oriented_box(
        Vec3::new(0.0, -2.55, 12.0),
        Vec3::new(96.0, 0.35, 64.0),
        0.0,
        [MatLayer::Seabed; 6],
        0,
        0.35,
        [0.48, 0.56, 0.64],
        0.85,
        0.95,
        0.0,
        ground_eid,
    );
    // Organic curved sandy shoals hugging the seawall, jetty & breakwater mole (no sharp box step seam).
    let sandy_shoals: [(f32, f32, f32, f32, [f32; 3]); 7] = [
        (-8.5, 3.6, -1.08, 4.8, [0.84, 0.85, 0.75]),
        (-2.6, 3.9, -0.96, 4.4, [0.88, 0.88, 0.77]),
        (2.4, 3.7, -0.92, 4.2, [0.90, 0.89, 0.78]),
        (6.4, 4.1, -1.04, 4.0, [0.84, 0.85, 0.76]),
        (10.6, 6.8, -1.12, 3.8, [0.80, 0.82, 0.75]),
        (14.5, 6.9, -1.06, 4.0, [0.82, 0.83, 0.75]),
        (3.2, 6.8, -1.52, 5.4, [0.70, 0.76, 0.72]),
    ];
    for &(sx, sz, sy, rad, tint) in &sandy_shoals {
        mesh.push_cylinder(
            Vec3::new(sx, sy - 0.85, sz),
            rad * 1.25,
            rad * 0.95,
            rad * 0.55,
            0.90,
            12,
            MatLayer::Seabed,
            MatLayer::Seabed,
            0,
            tint,
            0.84,
            0.98,
            ground_eid,
        );
    }
    // Submerged reef rocks & harbor shoal boulders catching sunlit caustics beneath the surface.
    let reef_spots: [(f32, f32, f32, f32, [f32; 3]); 7] = [
        (3.8, 3.4, -0.52, 0.95, [0.46, 0.66, 0.60]),
        (5.2, 4.6, -0.62, 0.72, [0.58, 0.68, 0.56]),
        (8.6, 5.4, -0.58, 0.88, [0.42, 0.62, 0.58]),
        (1.4, 5.8, -0.64, 0.68, [0.56, 0.68, 0.58]),
        (10.8, 7.6, -0.46, 1.05, [0.44, 0.58, 0.56]),
        (12.6, 7.4, -0.34, 0.92, [0.48, 0.56, 0.54]),
        (14.8, 7.2, -0.38, 0.86, [0.46, 0.56, 0.54]),
    ];
    for &(rx, rz, ry, rad, tint) in &reef_spots {
        mesh.push_cylinder(
            Vec3::new(rx, ry - 0.55, rz),
            rad * 1.15,
            rad * 0.92,
            rad * 0.55,
            0.65,
            7,
            MatLayer::Seabed,
            MatLayer::Seabed,
            0,
            tint,
            0.72,
            0.96,
            ground_eid,
        );
    }

    // Main elevated warm sandstone/cobble quay terrace (y top = 0.90, spanning wide across frame).
    mesh.push_oriented_box(
        Vec3::new(0.0, -1.5, -9.0),
        Vec3::new(84.0, 2.40, 21.6),
        0.0,
        [
            MatLayer::StoneWall,
            MatLayer::StoneWall,
            MatLayer::StoneWall,
            MatLayer::StoneWall,
            MatLayer::Cobble,
            MatLayer::StoneWall,
        ],
        3,
        0.52,
        [0.72, 0.67, 0.60],
        0.78,
        0.94,
        0.0,
        ground_eid,
    );
    // Cut-stone coping rim along the quay waterfront edge.
    mesh.push_oriented_box(
        Vec3::new(0.0, 0.86, 1.80),
        Vec3::new(84.2, 0.16, 0.60),
        0.0,
        [
            MatLayer::Terrace,
            MatLayer::Terrace,
            MatLayer::Terrace,
            MatLayer::Terrace,
            MatLayer::Terrace,
            MatLayer::StoneWall,
        ],
        3,
        0.65,
        [0.82, 0.77, 0.70],
        0.86,
        0.98,
        0.0,
        ground_eid,
    );
    // Raised rear cobbled promenade behind the guildhall/sail loft.
    mesh.push_oriented_box(
        Vec3::new(0.0, 0.90, -15.5),
        Vec3::new(92.0, 0.55, 14.0),
        0.0,
        [
            MatLayer::StoneWall,
            MatLayer::StoneWall,
            MatLayer::StoneWall,
            MatLayer::StoneWall,
            MatLayer::Terrace,
            MatLayer::StoneWall,
        ],
        3,
        0.5,
        [0.68, 0.64, 0.58],
        0.82,
        0.92,
        0.0,
        ground_eid,
    );
    // Coastal stone parapet & elevated grassy bluff backing the upper promenade.
    mesh.push_oriented_box(
        Vec3::new(0.0, 1.45, -18.5),
        Vec3::new(92.0, 1.10, 12.0),
        0.0,
        [
            MatLayer::StoneWall,
            MatLayer::StoneWall,
            MatLayer::StoneWall,
            MatLayer::StoneWall,
            MatLayer::Grass,
            MatLayer::StoneWall,
        ],
        3,
        0.48,
        [0.66, 0.72, 0.56],
        0.74,
        0.92,
        0.0,
        ground_eid,
    );

    // Stone lighthouse mole / eastern breakwater bastion extending forward into the harbor.
    mesh.push_oriented_box(
        Vec3::new(13.2, -1.5, 3.0),
        Vec3::new(8.4, 2.40, 7.6),
        0.0,
        [
            MatLayer::StoneWall,
            MatLayer::StoneWall,
            MatLayer::StoneWall,
            MatLayer::StoneWall,
            MatLayer::Cobble,
            MatLayer::StoneWall,
        ],
        3,
        0.52,
        [0.72, 0.67, 0.60],
        0.78,
        0.94,
        0.0,
        ground_eid,
    );
    mesh.push_oriented_box(
        Vec3::new(13.2, 0.86, 6.82),
        Vec3::new(8.6, 0.16, 0.55),
        0.0,
        [MatLayer::Terrace; 6],
        3,
        0.65,
        [0.82, 0.77, 0.70],
        0.86,
        0.98,
        0.0,
        ground_eid,
    );

    // Timber boarding jetty extending from the central quay out toward the anchored frigate.
    let pier_eid = pack_entity_id(LAYER_TAG_GROUND, 2);
    mesh.push_oriented_box(
        Vec3::new(-0.2, 0.36, 3.85),
        Vec3::new(4.6, 0.18, 4.2),
        0.0,
        [MatLayer::PierWood; 6],
        1,
        0.65,
        [0.78, 0.70, 0.60],
        0.84,
        1.0,
        0.0,
        pier_eid,
    );
    // Heavy timber pier pilings descending into the harbor water.
    for &px in &[-2.25f32, -0.2, 1.85] {
        for &pz in &[2.15f32, 3.85, 5.65] {
            mesh.push_cylinder(
                Vec3::new(px, -1.45, pz),
                0.15,
                0.14,
                0.13,
                2.15,
                8,
                MatLayer::OakBark,
                MatLayer::PierWood,
                1,
                [0.72, 0.62, 0.52],
                0.65,
                0.95,
                pier_eid,
            );
        }
    }
    // Stone steps linking the quay (y=0.90) down to the timber boarding jetty (y=0.54).
    for step in 0..3 {
        let sy = 0.54 + (2 - step) as f32 * 0.13;
        let sz = 1.95 + step as f32 * 0.34;
        mesh.push_oriented_box(
            Vec3::new(-0.2, sy - 0.16, sz),
            Vec3::new(2.2, 0.16, 0.36),
            0.0,
            [MatLayer::StairStone; 6],
            3,
            0.8,
            [0.82, 0.78, 0.72],
            0.82,
            1.0,
            0.0,
            ground_eid,
        );
    }

    mesh
}

fn build_vox_preview_style(time_of_day: TimeOfDay) -> StyleDnaV5 {
    StyleDnaV5 {
        time_of_day,
        day: LightingGrade {
            sun_dir: [-0.52, -0.38, 0.76],
            sun_color: [1.0, 0.96, 0.88],
            sun_intensity: 1.28,
            ambient_color: [0.56, 0.70, 0.88],
            ambient_intensity: 0.62,
            shadow_tint: [0.46, 0.50, 0.66],
        },
        dusk: LightingGrade {
            sun_dir: [-0.72, -0.26, 0.36],
            sun_color: [1.0, 0.52, 0.22],
            sun_intensity: 1.48,
            ambient_color: [0.32, 0.34, 0.62],
            ambient_intensity: 0.40,
            shadow_tint: [0.20, 0.18, 0.38],
        },
        night: LightingGrade {
            sun_dir: [-0.46, -0.36, 0.78],
            sun_color: [0.36, 0.52, 0.90],
            sun_intensity: 0.26,
            ambient_color: [0.09, 0.14, 0.30],
            ambient_intensity: 0.24,
            shadow_tint: [0.06, 0.08, 0.20],
        },
        ..StyleDnaV5::default()
    }
}

fn build_vox_preview_water(
    time_of_day: TimeOfDay,
    ocean: &OceanSurfaceConfig,
) -> WaterZone25D {
    let (deep, shallow, refl) = match time_of_day {
        TimeOfDay::Day => ([0.05, 0.22, 0.34], [0.16, 0.52, 0.58], 0.68),
        TimeOfDay::Dusk => ([0.06, 0.16, 0.28], [0.18, 0.36, 0.44], 0.78),
        TimeOfDay::Night => ([0.02, 0.07, 0.15], [0.06, 0.18, 0.28], 0.84),
    };
    WaterZone25D {
        name: "kraken_harbor_basin".to_string(),
        min_xy: [-45.0, 1.5],
        max_xy: [45.0, 42.0],
        water_z: 0.0,
        deep_color_rgb: deep,
        shallow_color_rgb: shallow,
        reflection_intensity: refl,
        reflection_vertical_scale: 0.85,
        foam_shore_width: 0.24,
        ocean: ocean.sanitized(),
        waves: vec![
            GerstnerWave {
                dir_xy: [0.25, 0.96],
                amplitude: 0.024,
                wavelength: 2.8,
                steepness: 0.25,
                speed: 0.8,
            },
            GerstnerWave {
                dir_xy: [-0.62, 0.78],
                amplitude: 0.016,
                wavelength: 1.9,
                steepness: 0.2,
                speed: 0.6,
            },
        ],
    }
}

fn build_vox_preview_lights(time_of_day: TimeOfDay) -> Vec<PointLight25D> {
    let mult = match time_of_day {
        TimeOfDay::Day => 0.25,
        TimeOfDay::Dusk => 1.65,
        TimeOfDay::Night => 2.85,
    };
    vec![
        PointLight25D {
            name: "quay_lantern_post".to_string(),
            pos: WorldPos25D::new(3.9, 2.15, 2.4),
            color_rgb: [1.0, 0.74, 0.32],
            intensity: 1.15 * mult,
            radius: 8.2,
            flicker_amp: 0.0,
            flicker_hz: 0.0,
        },
        PointLight25D {
            name: "guildhall_windows".to_string(),
            pos: WorldPos25D::new(-4.8, -1.8, 3.0),
            color_rgb: [1.0, 0.68, 0.28],
            intensity: 0.95 * mult,
            radius: 7.8,
            flicker_amp: 0.0,
            flicker_hz: 0.0,
        },
        PointLight25D {
            name: "sailloft_windows".to_string(),
            pos: WorldPos25D::new(1.8, -1.6, 2.8),
            color_rgb: [1.0, 0.70, 0.30],
            intensity: 0.90 * mult,
            radius: 7.5,
            flicker_amp: 0.0,
            flicker_hz: 0.0,
        },
        PointLight25D {
            name: "lighthouse_beacon".to_string(),
            pos: WorldPos25D::new(13.0, 2.8, 5.8),
            color_rgb: [1.0, 0.84, 0.42],
            intensity: 1.55 * mult,
            radius: 11.5,
            flicker_amp: 0.0,
            flicker_hz: 0.0,
        },
        PointLight25D {
            name: "lighthouse_mole_spill".to_string(),
            pos: WorldPos25D::new(12.4, 7.2, 2.0),
            color_rgb: [1.0, 0.82, 0.38],
            intensity: 1.25 * mult,
            radius: 9.6,
            flicker_amp: 0.0,
            flicker_hz: 0.0,
        },
        PointLight25D {
            name: "frigate_hull_lantern".to_string(),
            pos: WorldPos25D::new(-1.4, 8.2, 1.8),
            color_rgb: [1.0, 0.72, 0.30],
            intensity: 1.15 * mult,
            radius: 8.6,
            flicker_amp: 0.0,
            flicker_hz: 0.0,
        },
    ]
}

fn eval_ocean_bob_transform(
    base_pos: Vec3,
    yaw_deg: f32,
    scale: f32,
    world_size: [f32; 3],
    bob_strength: f32,
    time_sec: f32,
) -> Mat4 {
    if bob_strength <= 0.0001 {
        return Mat4::from_translation(base_pos)
            * Mat4::from_rotation_y(yaw_deg.to_radians())
            * Mat4::from_scale(Vec3::splat(scale));
    }
    let omega = std::f32::consts::TAU / 4.5;
    let wave_curve = base_pos.x * 0.17
        + 0.95 * (base_pos.x * 0.38 + time_sec * omega * 0.78).sin()
        + 0.38 * (base_pos.x * 0.82 - time_sec * omega).cos();
    let phase_primary =
        ((base_pos.z - wave_curve + 1.2) / 6.1) * std::f32::consts::TAU + time_sec * omega;
    let phase_cross =
        (base_pos.x * 0.44 - base_pos.z * 0.33) * 1.25 + time_sec * omega * 2.0;

    let footprint = world_size[0].hypot(world_size[2]).max(1.2);
    let size_damping = (4.2 / footprint).clamp(0.42, 1.35);
    let strength = bob_strength * size_damping;

    let heave = (0.095 * phase_primary.sin() + 0.035 * phase_cross.sin()) * strength;
    let roll = (0.072 * (phase_primary + 0.55).sin() + 0.028 * phase_cross.cos()) * strength;
    let pitch = (0.042 * phase_primary.cos() + 0.018 * (phase_cross + 0.8).sin()) * strength;
    let yaw_sway =
        (0.024 * (phase_primary + 1.2).sin() + 0.012 * phase_cross.cos()) * strength;

    let (rot_x, rot_z) = if world_size[0] >= world_size[2] {
        (roll, pitch)
    } else {
        (pitch, roll)
    };
    let pivot_y = (-base_pos.y).clamp(0.08, (world_size[1] * 0.25).max(0.12));
    let pivot = Vec3::new(0.0, pivot_y, 0.0);
    let bob_pos = Vec3::new(base_pos.x, base_pos.y + heave, base_pos.z);

    Mat4::from_translation(bob_pos + pivot)
        * Mat4::from_rotation_y(yaw_deg.to_radians() + yaw_sway)
        * Mat4::from_rotation_z(rot_z)
        * Mat4::from_rotation_x(rot_x)
        * Mat4::from_translation(-pivot)
        * Mat4::from_scale(Vec3::splat(scale))
}

pub fn render_vox_preview_to_png(
    gpu: &HeadlessGpu,
    opts: &VoxPreviewOptions,
    out_path: &Path,
) -> Result<VoxPreviewSummary, CliFailure> {
    if opts.placements.is_empty() {
        return Err(CliFailure::usage(
            "render vox-preview",
            "at least one --vox <path>[@x,y,z,yaw,scale] is required",
        ));
    }

    let cam_cfg = Camera25DConfig {
        virtual_width: opts.stage_size[0],
        virtual_height: opts.stage_size[1],
        pixels_per_unit: 32.0,
        foreshorten_y: 0.65,
        height_scale_y: 1.0,
        projection: CameraProjection::PerspectiveHd2D,
        fov_y_deg: opts.fov_y_deg,
        pitch_deg: opts.pitch_deg,
        yaw_deg: opts.yaw_deg,
        cam_distance: opts.cam_distance,
        target_z: opts.target[1],
    };
    let vp = ViewportTransform::new(
        cam_cfg.clone(),
        Vec2::new(opts.target[0], opts.target[2]),
        opts.viewport_size[0],
        opts.viewport_size[1],
    );

    let mut renderer = Renderer25D::new(
        &gpu.device,
        &cam_cfg,
        wgpu::TextureFormat::Rgba8UnormSrgb,
    )
    .map_err(|e| CliFailure::from_engine("render vox-preview", &e))?;
    renderer.pass_hd2d.skip_procedural_scene = true;
    renderer.pass_hd2d.supersample_2x = opts.supersample_2x;
    renderer.pass_hd2d.outline_strength = opts.outline_strength;
    renderer.pass_hd2d.shimmer_strength = opts.shimmer_strength;
    renderer.pass_hd2d.studio_backdrop = opts.studio_backdrop;
    renderer.pass_present.filter_mode = opts.present_filter;
    renderer.pass_hd2d.fog_density = if opts.studio_backdrop {
        0.0
    } else {
        match opts.time_of_day {
            TimeOfDay::Day => 0.005,
            TimeOfDay::Dusk => 0.009,
            TimeOfDay::Night => 0.011,
        }
    };
    renderer.pass_hd2d.bloom_strength = match opts.time_of_day {
        TimeOfDay::Day => 0.45,
        TimeOfDay::Dusk => 0.85,
        TimeOfDay::Night => 1.15,
    };

    if opts.harbor_backdrop && !opts.studio_backdrop {
        renderer.pass_hd2d.extra_meshes.push(PlacedMesh3D {
            mesh: build_harbor_backdrop_mesh(),
            transform: Mat4::IDENTITY,
            entity_id: pack_entity_id(LAYER_TAG_GROUND, 1),
        });
    }

    let mut reports = Vec::with_capacity(opts.placements.len());
    let mut animated_slots: Vec<(usize, Vec3, f32, f32, [f32; 3], f32)> = Vec::new();
    for (idx, spec) in opts.placements.iter().enumerate() {
        let model = VoxModel::from_path(&spec.path)
            .map_err(|e| CliFailure::from_engine("render vox-preview", &e))?;
        let eid = pack_entity_id(LAYER_TAG_BODY, 100 + idx as u32);
        let mesh = model.to_greedy_mesh(&VoxLoadOptions {
            voxel_size: opts.voxel_size,
            ao_strength: opts.ao_strength,
            detect_warm_emissive: true,
            entity_id: eid,
            mat_id: 2,
        });
        let world_size = [
            model.size[0] as f32 * opts.voxel_size * spec.scale,
            model.size[1] as f32 * opts.voxel_size * spec.scale,
            model.size[2] as f32 * opts.voxel_size * spec.scale,
        ];
        reports.push(VoxModelReport {
            path: spec.path.display().to_string(),
            voxel_dims: model.size,
            voxel_count: model.voxel_count,
            vertices: mesh.vertices.len(),
            triangles: mesh.indices.len() / 3,
            world_size,
        });
        let effective_bob = if spec.bob_strength > 0.0 {
            spec.bob_strength
        } else if opts.auto_bob
            && opts.harbor_backdrop
            && !opts.studio_backdrop
            && spec.pos[1] < 0.25
        {
            1.0
        } else {
            0.0
        };
        let base_pos = Vec3::from_array(spec.pos);
        let xform = eval_ocean_bob_transform(
            base_pos,
            spec.yaw_deg,
            spec.scale,
            world_size,
            effective_bob,
            opts.time_sec,
        );
        let mesh_slot = renderer.pass_hd2d.extra_meshes.len();
        renderer.pass_hd2d.extra_meshes.push(PlacedMesh3D {
            mesh,
            transform: xform,
            entity_id: eid,
        });
        if effective_bob > 0.0 {
            animated_slots.push((
                mesh_slot,
                base_pos,
                spec.yaw_deg,
                spec.scale,
                world_size,
                effective_bob,
            ));
        }
    }

    let petal_slot = if opts.sakura_petals > 0 {
        let petal_center = Vec3::new(opts.target[0], opts.target[1], opts.target[2]);
        let petal_spread = Vec3::new(3.8, 3.2, 2.2);
        let petal_mesh = build_sakura_petals_mesh(
            opts.time_sec,
            opts.sakura_petals,
            petal_center,
            petal_spread,
            pack_entity_id(LAYER_TAG_BODY, 5000),
        );
        let slot = renderer.pass_hd2d.extra_meshes.len();
        renderer.pass_hd2d.extra_meshes.push(PlacedMesh3D {
            mesh: petal_mesh,
            transform: Mat4::IDENTITY,
            entity_id: pack_entity_id(LAYER_TAG_BODY, 5000),
        });
        Some(slot)
    } else {
        None
    };

    let mut style = build_vox_preview_style(opts.time_of_day);
    style.global_posterize_steps = opts.posterize_steps;
    let lights = if opts.studio_backdrop {
        vec![
            PointLight25D {
                name: "studio_key_warm".to_string(),
                pos: WorldPos25D::new(opts.target[0] - 3.5, opts.target[2] + 4.8, opts.target[1] + 2.8),
                color_rgb: [1.0, 0.94, 0.90],
                intensity: 1.55,
                radius: 18.0,
                flicker_amp: 0.0,
                flicker_hz: 0.0,
            },
            PointLight25D {
                name: "studio_rim_rose".to_string(),
                pos: WorldPos25D::new(opts.target[0] + 4.2, opts.target[2] - 3.6, opts.target[1] + 1.8),
                color_rgb: [0.95, 0.72, 0.92],
                intensity: 1.15,
                radius: 16.0,
                flicker_amp: 0.0,
                flicker_hz: 0.0,
            },
        ]
    } else if opts.harbor_backdrop {
        build_vox_preview_lights(opts.time_of_day)
    } else {
        Vec::new()
    };
    let water_zones = if opts.harbor_backdrop && !opts.studio_backdrop {
        vec![build_vox_preview_water(opts.time_of_day, &opts.ocean_surface)]
    } else {
        Vec::new()
    };
    let tilemap = MultiLayerTileMap::new(1, 1, 1.0, "default");
    let sim = SimWorld::new(42);
    let registry = AssetRegistry::new();
    let wind = WindFieldConfig::default();
    let total_frames = opts.frames.max(1);
    let fps = opts.fps.max(1.0);
    let frames_dir = if total_frames > 1 {
        let dir = opts.out_frames_dir.clone().unwrap_or_else(|| {
            out_path
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join("frames")
        });
        std::fs::create_dir_all(&dir).map_err(|source| {
            CliFailure::from_engine(
                "render vox-preview",
                &pppixel_core::EngineError::Io {
                    path: dir.clone(),
                    source,
                },
            )
        })?;
        Some(dir)
    } else {
        None
    };
    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|source| {
                CliFailure::from_engine(
                    "render vox-preview",
                    &pppixel_core::EngineError::Io {
                        path: parent.to_path_buf(),
                        source,
                    },
                )
            })?;
        }
    }

    let mut first_w = opts.viewport_size[0];
    let mut first_h = opts.viewport_size[1];
    let mut first_sha256 = String::new();
    let mut first_non_zero = 0usize;
    for frame_idx in 0..total_frames {
        let frame_time = opts.time_sec + frame_idx as f32 / fps;
        if frame_idx > 0 {
            for &(slot, base_pos, yaw_deg, scale, world_size, bob_strength) in &animated_slots {
                renderer.pass_hd2d.extra_meshes[slot].transform = eval_ocean_bob_transform(
                    base_pos,
                    yaw_deg,
                    scale,
                    world_size,
                    bob_strength,
                    frame_time,
                );
            }
            if let Some(slot) = petal_slot {
                let petal_center = Vec3::new(opts.target[0], opts.target[1], opts.target[2]);
                let petal_spread = Vec3::new(3.8, 3.2, 2.2);
                renderer.pass_hd2d.extra_meshes[slot].mesh = build_sakura_petals_mesh(
                    frame_time,
                    opts.sakura_petals,
                    petal_center,
                    petal_spread,
                    pack_entity_id(LAYER_TAG_BODY, 5000),
                );
            }
        }
        let render_in = RenderFrameInput {
            viewport: &vp,
            tilemap: &tilemap,
            tileset: None,
            sim: &sim,
            registry: &registry,
            style: &style,
            lights: &lights,
            water_zones: &water_zones,
            emitters: &[],
            bursts: &[],
            wind: &wind,
            ui_roots: &[],
            debug_mode: DebugViewMode::Final,
            dt_sec: 1.0 / fps,
            time_sec: frame_time,
        };
        let (w, h, rgba) = renderer
            .capture_composite(&gpu.device, &gpu.queue, opts.viewport_size, &render_in)
            .map_err(|e| CliFailure::from_engine("render vox-preview", &e))?;
        if frame_idx == 0 {
            first_w = w;
            first_h = h;
            first_non_zero = rgba
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|px| px[0] != 0 || px[1] != 0 || px[2] != 0 || px[3] != 0)
                .count();
            first_sha256 = sha256_hex(&rgba);
        }
        let img = RgbaImage::from_raw(w, h, rgba).ok_or_else(|| {
            CliFailure::gpu(
                "render vox-preview",
                format!("captured buffer dimensions mismatch for {w}x{h}"),
            )
        })?;
        if frame_idx == 0 {
            img.save(out_path).map_err(|err| {
                CliFailure::gpu(
                    "render vox-preview",
                    format!("failed to save PNG '{}': {err}", out_path.display()),
                )
            })?;
        }
        if let Some(dir) = &frames_dir {
            let frame_path = dir.join(format!("frame_{frame_idx:04}.png"));
            img.save(&frame_path).map_err(|err| {
                CliFailure::gpu(
                    "render vox-preview",
                    format!("failed to save PNG '{}': {err}", frame_path.display()),
                )
            })?;
        }
    }
    let (w, h, pixel_sha256, non_zero_pixels) =
        (first_w, first_h, first_sha256, first_non_zero);

    Ok(VoxPreviewSummary {
        out_path: out_path.display().to_string(),
        width: w,
        height: h,
        stage_size: opts.stage_size,
        pixel_sha256,
        non_zero_pixels,
        backend: gpu.backend_name.clone(),
        adapter: gpu.adapter_name.clone(),
        models: reports,
        telemetry: TelemetrySummary::from_telemetry(&renderer.last_telemetry, 0),
    })
}

fn build_studio_plinth_mesh(footprint_extent: f32) -> CpuMesh3D {
    let mut mesh = CpuMesh3D::new();
    let ground_eid = pack_entity_id(LAYER_TAG_GROUND, 1);
    let top_span = (footprint_extent * 2.4).max(3.2);
    let wide_floor = (footprint_extent * 10.0).max(24.0);

    mesh.push_oriented_box(
        Vec3::new(0.0, -0.44, 0.0),
        Vec3::new(wide_floor, 0.40, wide_floor),
        0.0,
        [MatLayer::StoneWall; 6],
        3,
        0.35,
        [0.44, 0.47, 0.53],
        0.84,
        0.96,
        0.0,
        ground_eid,
    );

    let plinth_eid = pack_entity_id(LAYER_TAG_GROUND, 2);
    mesh.push_oriented_box(
        Vec3::new(0.0, -0.14, 0.0),
        Vec3::new(top_span, 0.14, top_span),
        0.0,
        [
            MatLayer::StoneWall,
            MatLayer::StoneWall,
            MatLayer::StoneWall,
            MatLayer::StoneWall,
            MatLayer::Terrace,
            MatLayer::StoneWall,
        ],
        3,
        0.48,
        [0.64, 0.65, 0.68],
        0.88,
        0.98,
        0.0,
        plinth_eid,
    );

    mesh
}

fn make_view_badge_ui(label: &str) -> UiNode {
    let style = NineSliceStyle {
        bg_color: [14, 18, 28, 224],
        border_outer: [216, 180, 114, 255],
        border_inner: [58, 48, 36, 255],
        border_px: 2,
    };
    let mut panel = UiNode::panel("turntable_badge", style);
    panel.padding_px = 7.0;
    panel.screen_offset = Some([10, 10]);
    panel.children.push(UiNode::label(
        "turntable_badge_text",
        label,
        14,
        [246, 240, 224, 255],
    ));
    panel
}

pub fn render_vox_turntable_to_png(
    gpu: &HeadlessGpu,
    opts: &VoxTurntableOptions,
    out_path: &Path,
) -> Result<VoxTurntableSummary, CliFailure> {
    let model = VoxModel::from_path(&opts.vox_path)
        .map_err(|e| CliFailure::from_engine("render vox-turntable", &e))?;
    let audit_metrics = model.audit(true);
    let body_eid = pack_entity_id(LAYER_TAG_BODY, 100);
    let mesh = model.to_greedy_mesh(&VoxLoadOptions {
        voxel_size: opts.voxel_size,
        ao_strength: opts.ao_strength,
        detect_warm_emissive: true,
        entity_id: body_eid,
        mat_id: 2,
    });

    let world_size = [
        model.size[0] as f32 * opts.voxel_size,
        model.size[1] as f32 * opts.voxel_size,
        model.size[2] as f32 * opts.voxel_size,
    ];
    let model_report = VoxModelReport {
        path: opts.vox_path.display().to_string(),
        voxel_dims: model.size,
        voxel_count: model.voxel_count,
        vertices: mesh.vertices.len(),
        triangles: mesh.indices.len() / 3,
        world_size,
    };

    let tile_w = opts.tile_viewport[0].max(64);
    let tile_h = opts.tile_viewport[1].max(64);
    let stage_w = opts.tile_stage[0].max(64);
    let stage_h = opts.tile_stage[1].max(64);

    let aspect = tile_w as f32 / tile_h as f32;
    let fov_y_deg = opts.fov_y_deg.clamp(18.0, 65.0);
    let half_fov_v = fov_y_deg.to_radians() * 0.5;
    let half_fov_h = (half_fov_v.tan() * aspect).atan();
    let limiting_half_fov = half_fov_v.min(half_fov_h).max(0.12);
    let radius = 0.5
        * (world_size[0] * world_size[0]
            + world_size[1] * world_size[1]
            + world_size[2] * world_size[2])
            .sqrt()
            .max(0.45);
    let auto_dist = ((radius / limiting_half_fov.sin()) * 1.24).clamp(2.2, 115.0);
    let base_dist = opts
        .cam_distance_override
        .unwrap_or(auto_dist)
        .clamp(2.0, 120.0);
    let target_y = world_size[1] * 0.46;
    let base_pitch = opts.pitch_deg.clamp(15.0, 75.0);

    type TurntablePreset = (&'static str, f32, f32, f32);
    let (cols, rows, presets): (u32, u32, Vec<TurntablePreset>) = if opts.views <= 4 {
        (
            2,
            2,
            vec![
                ("1 · FRONT (0°)", 0.0, base_pitch, base_dist),
                (
                    "2 · 3/4 HERO (35°)",
                    35.0,
                    (base_pitch + 4.0).clamp(15.0, 80.0),
                    base_dist * 1.04,
                ),
                ("3 · RIGHT (90°)", 90.0, base_pitch, base_dist),
                (
                    "4 · BACK 3/4 (-145°)",
                    -145.0,
                    (base_pitch + 6.0).clamp(15.0, 80.0),
                    base_dist * 1.04,
                ),
            ],
        )
    } else {
        (
            3,
            2,
            vec![
                ("1 · FRONT (0°)", 0.0, base_pitch, base_dist),
                (
                    "2 · 3/4 HERO (35°)",
                    35.0,
                    (base_pitch + 4.0).clamp(15.0, 80.0),
                    base_dist * 1.04,
                ),
                ("3 · RIGHT (90°)", 90.0, base_pitch, base_dist),
                ("4 · BACK (180°)", 180.0, base_pitch, base_dist),
                ("5 · LEFT (-90°)", -90.0, base_pitch, base_dist),
                ("6 · TOP 3/4 (30°)", 30.0, 66.0, base_dist * 1.08),
            ],
        )
    };

    let initial_cam = Camera25DConfig {
        virtual_width: stage_w,
        virtual_height: stage_h,
        pixels_per_unit: 32.0,
        foreshorten_y: 0.65,
        height_scale_y: 1.0,
        projection: CameraProjection::PerspectiveHd2D,
        fov_y_deg,
        pitch_deg: base_pitch,
        yaw_deg: 0.0,
        cam_distance: base_dist,
        target_z: target_y,
    };
    let mut renderer = Renderer25D::new(
        &gpu.device,
        &initial_cam,
        wgpu::TextureFormat::Rgba8UnormSrgb,
    )
    .map_err(|e| CliFailure::from_engine("render vox-turntable", &e))?;
    renderer.pass_hd2d.skip_procedural_scene = true;
    renderer.pass_hd2d.supersample_2x = opts.supersample_2x;
    renderer.pass_hd2d.outline_strength = opts.outline_strength;
    renderer.pass_present.filter_mode = opts.present_filter;
    renderer.pass_hd2d.fog_density = 0.002;
    renderer.pass_hd2d.bloom_strength = match opts.time_of_day {
        TimeOfDay::Day => 0.40,
        TimeOfDay::Dusk => 0.85,
        TimeOfDay::Night => 1.15,
    };

    let plinth_mesh = build_studio_plinth_mesh(world_size[0].max(world_size[2]));
    renderer.pass_hd2d.extra_meshes.push(PlacedMesh3D {
        mesh: plinth_mesh,
        transform: Mat4::IDENTITY,
        entity_id: pack_entity_id(LAYER_TAG_GROUND, 1),
    });
    renderer.pass_hd2d.extra_meshes.push(PlacedMesh3D {
        mesh,
        transform: Mat4::IDENTITY,
        entity_id: body_eid,
    });

    let mut style = build_vox_preview_style(opts.time_of_day);
    style.global_posterize_steps = opts.posterize_steps;
    let tilemap = MultiLayerTileMap::new(1, 1, 1.0, "default");
    let sim = SimWorld::new(42);
    let registry = AssetRegistry::new();
    let wind = WindFieldConfig::default();
    let lights = if audit_metrics.emissive_voxel_count > 0 && opts.time_of_day != TimeOfDay::Day {
        vec![PointLight25D {
            name: "turntable_emissive_bounce".to_string(),
            pos: WorldPos25D::new(0.0, 0.0, (world_size[1] * 0.55).max(0.4)),
            color_rgb: [1.0, 0.74, 0.34],
            intensity: if opts.time_of_day == TimeOfDay::Night { 1.45 } else { 0.85 },
            radius: (radius * 4.0).max(4.5),
            flicker_amp: 0.0,
            flicker_hz: 0.0,
        }]
    } else {
        Vec::new()
    };

    let gap: u32 = 4;
    let sheet_w = cols * tile_w + (cols - 1) * gap;
    let sheet_h = rows * tile_h + (rows - 1) * gap;
    let mut sheet = RgbaImage::from_pixel(sheet_w, sheet_h, image::Rgba([16, 19, 26, 255]));
    let mut view_reports = Vec::with_capacity(presets.len());

    for (idx, (label, yaw_deg, pitch_deg, dist)) in presets.iter().enumerate() {
        let col = (idx as u32) % cols;
        let row = (idx as u32) / cols;
        let cam_cfg = Camera25DConfig {
            yaw_deg: *yaw_deg,
            pitch_deg: *pitch_deg,
            cam_distance: dist.clamp(2.0, 120.0),
            ..initial_cam.clone()
        };
        let vp = ViewportTransform::new(cam_cfg, Vec2::ZERO, tile_w, tile_h);
        let badge = make_view_badge_ui(label);
        let ui_roots = [badge];
        let render_in = RenderFrameInput {
            viewport: &vp,
            tilemap: &tilemap,
            tileset: None,
            sim: &sim,
            registry: &registry,
            style: &style,
            lights: &lights,
            water_zones: &[],
            emitters: &[],
            bursts: &[],
            wind: &wind,
            ui_roots: &ui_roots,
            debug_mode: DebugViewMode::Final,
            dt_sec: 1.0 / 60.0,
            time_sec: 1.0,
        };
        let (w, h, rgba) = renderer
            .capture_composite(&gpu.device, &gpu.queue, [tile_w, tile_h], &render_in)
            .map_err(|e| CliFailure::from_engine("render vox-turntable", &e))?;
        let tile_img = RgbaImage::from_raw(w, h, rgba).ok_or_else(|| {
            CliFailure::gpu(
                "render vox-turntable",
                format!("captured tile buffer mismatch for {w}x{h}"),
            )
        })?;
        let ox = col * (tile_w + gap);
        let oy = row * (tile_h + gap);
        image::imageops::overlay(&mut sheet, &tile_img, ox as i64, oy as i64);
        view_reports.push(TurntableViewReport {
            label: (*label).to_string(),
            yaw_deg: *yaw_deg,
            pitch_deg: *pitch_deg,
            cam_distance: dist.clamp(2.0, 120.0),
            grid_cell: [col, row],
        });
    }

    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|source| {
                CliFailure::from_engine(
                    "render vox-turntable",
                    &pppixel_core::EngineError::Io {
                        path: parent.to_path_buf(),
                        source,
                    },
                )
            })?;
        }
    }
    sheet.save(out_path).map_err(|err| {
        CliFailure::gpu(
            "render vox-turntable",
            format!("failed to save PNG '{}': {err}", out_path.display()),
        )
    })?;
    let pixel_sha256 = sha256_hex(sheet.as_raw());

    Ok(VoxTurntableSummary {
        out_path: out_path.display().to_string(),
        width: sheet_w,
        height: sheet_h,
        grid: [cols, rows],
        tile_viewport: [tile_w, tile_h],
        tile_stage: [stage_w, stage_h],
        pixel_sha256,
        backend: gpu.backend_name.clone(),
        adapter: gpu.adapter_name.clone(),
        model: model_report,
        audit: audit_metrics.into(),
        views: view_reports,
    })
}

/// Computes global luminance SSIM in `[0.0, 1.0]` between two same-sized RGBA images for
/// cross-backend visual regression comparisons.
pub fn compute_ssim_rgba(a: &RgbaImage, b: &RgbaImage) -> f32 {
    if a.dimensions() != b.dimensions() || a.width() == 0 || a.height() == 0 {
        return 0.0;
    }
    let n = (a.width() as f64) * (a.height() as f64);
    let luma = |px: &image::Rgba<u8>| -> f64 {
        0.299 * (px[0] as f64) + 0.587 * (px[1] as f64) + 0.114 * (px[2] as f64)
    };
    let mut mean_a = 0.0;
    let mut mean_b = 0.0;
    for (pa, pb) in a.pixels().zip(b.pixels()) {
        mean_a += luma(pa);
        mean_b += luma(pb);
    }
    mean_a /= n;
    mean_b /= n;

    let mut var_a = 0.0;
    let mut var_b = 0.0;
    let mut cov = 0.0;
    for (pa, pb) in a.pixels().zip(b.pixels()) {
        let da = luma(pa) - mean_a;
        let db = luma(pb) - mean_b;
        var_a += da * da;
        var_b += db * db;
        cov += da * db;
    }
    var_a /= n;
    var_b /= n;
    cov /= n;

    let c1 = (0.01_f64 * 255.0).powi(2);
    let c2 = (0.03_f64 * 255.0).powi(2);
    let num = (2.0 * mean_a * mean_b + c1) * (2.0 * cov + c2);
    let den = (mean_a * mean_a + mean_b * mean_b + c1) * (var_a + var_b + c2);
    (num / den).clamp(0.0, 1.0) as f32
}
