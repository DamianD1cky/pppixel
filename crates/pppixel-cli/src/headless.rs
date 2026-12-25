use std::path::{Path, PathBuf};

use image::RgbaImage;
use pppixel_core::{sha256_hex, MAX_SWATCH_SLOTS};
use pppixel_gfx::{DebugViewMode, FrameTelemetry, Renderer25D};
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
