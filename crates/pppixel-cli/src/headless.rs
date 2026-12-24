use std::io::Cursor;
use std::time::Instant;

use pppixel_core::{sha256_hex, DebugView, World, FIXED_PHYSICS_DT};
use pppixel_gfx::PixelRenderer;
use pppixel_script::{step_world_fixed, LuauRuntime, ScriptConfig, ScriptInput};
use serde::{Deserialize, Serialize};

use crate::protocol::CliFailure;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureMode {
    Beauty,
    Turntable,
    Guide,
    Debug,
}

impl CaptureMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "beauty" | "default" => Some(Self::Beauty),
            "turntable" => Some(Self::Turntable),
            "guide" => Some(Self::Guide),
            "debug" => Some(Self::Debug),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CaptureOptions {
    pub mode: CaptureMode,
    pub debug_view: DebugView,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub disable_gi: bool,
    pub frames: u32,
    pub seed: u64,
    pub script_source: Option<String>,
}

impl Default for CaptureOptions {
    fn default() -> Self {
        Self {
            mode: CaptureMode::Beauty,
            debug_view: DebugView::Lit,
            width: None,
            height: None,
            disable_gi: false,
            frames: 0,
            seed: 1,
            script_source: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CaptureOutput {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub png_bytes: Vec<u8>,
    pub pixel_sha256: String,
    pub backend: String,
    pub render_ms: f64,
    pub draw_calls: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeadlessBackendInfo {
    pub backend_label: String,
    pub adapter_name: String,
    pub device_type: String,
    pub is_software_fallback: bool,
}

pub struct HeadlessRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: PixelRenderer,
    info: HeadlessBackendInfo,
}

impl HeadlessRenderer {
    /// Initializes a headless `wgpu` device using explicit fallback chain:
    /// Hardware GPU -> Software Fallback (Vulkan Lavapipe / SwiftShader / DX12 WARP) -> Exit 5.
    pub fn new() -> Result<Self, CliFailure> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::all(),
            ..Default::default()
        });

        let mut fallback_used = false;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: false,
        }))
        .or_else(|| {
            fallback_used = true;
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                compatible_surface: None,
                force_fallback_adapter: true,
            }))
        })
        .ok_or_else(|| {
            CliFailure::render_unavailable(
                "No hardware or software fallback wgpu adapter found (tried Hardware -> Lavapipe/SwiftShader/WARP).",
            )
        })?;

        let adapter_info = adapter.get_info();
        if adapter_info.device_type == wgpu::DeviceType::Cpu {
            fallback_used = true;
        }
        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("pppixel_headless_device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default().using_resolution(adapter.limits()),
                memory_hints: Default::default(),
            },
            None,
        ))
        .map_err(|e| {
            CliFailure::render_unavailable(format!("Failed to request headless wgpu device: {e}"))
        })?;

        let renderer = PixelRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Rgba8Unorm,
            480,
            270,
        );
        let backend_label = format!(
            "{:?} ({}, {:?})",
            adapter_info.backend, adapter_info.name, adapter_info.device_type
        );
        let info = HeadlessBackendInfo {
            backend_label,
            adapter_name: adapter_info.name,
            device_type: format!("{:?}", adapter_info.device_type),
            is_software_fallback: fallback_used,
        };

        Ok(Self {
            device,
            queue,
            renderer,
            info,
        })
    }

    pub fn backend_info(&self) -> &HeadlessBackendInfo {
        &self.info
    }

    pub fn backend_label(&self) -> &str {
        &self.info.backend_label
    }

    pub fn capture_world(
        &mut self,
        base_world: &World,
        opts: &CaptureOptions,
    ) -> Result<CaptureOutput, CliFailure> {
        let t0 = Instant::now();
        let mut world = base_world.clone();
        let req_w = opts
            .width
            .unwrap_or(world.style.camera.virtual_resolution[0])
            .clamp(64, 1920);
        let req_h = opts
            .height
            .unwrap_or(world.style.camera.virtual_resolution[1])
            .clamp(64, 1080);
        world.style.camera.virtual_resolution = [req_w, req_h];
        world.settings.virtual_width = req_w;
        world.settings.virtual_height = req_h;
        if opts.disable_gi {
            world.style.voxel_gi.enabled = false;
        }

        world.sim_epoch = opts.seed;
        self.renderer
            .reset_gpu_particles(&self.queue, opts.seed, opts.seed.wrapping_add(1));

        if opts.frames > 0 {
            if let Some(ref script_src) = opts.script_source {
                let mut rt = LuauRuntime::from_source(
                    script_src,
                    ScriptConfig {
                        seed: opts.seed,
                        ..ScriptConfig::default()
                    },
                )
                .map_err(|e| {
                    CliFailure::sim_error(
                        format!("Failed to initialize Luau script during capture: {e}"),
                        "Fix script syntax or runtime error.",
                    )
                })?;
                let init_out = rt.call_init(&world).map_err(|e| {
                    CliFailure::sim_error(
                        format!("Luau on_init failed during capture: {e}"),
                        "Check on_init() in your scene script.",
                    )
                })?;
                if !init_out.commands.is_empty() {
                    world.apply_commands(&init_out.commands);
                }
                let input = ScriptInput::default();
                for _ in 0..opts.frames {
                    step_world_fixed(&mut world, &mut rt, &input).map_err(|e| {
                        CliFailure::sim_error(
                            format!("Luau on_fixed_update failed during capture: {e}"),
                            "Check on_fixed_update() in your scene script.",
                        )
                    })?;
                    self.renderer.step_gpu_sim_only(
                        &self.device,
                        &self.queue,
                        &world,
                        FIXED_PHYSICS_DT,
                    );
                }
            } else {
                for _ in 0..opts.frames {
                    world.time += FIXED_PHYSICS_DT;
                    world.step_fixed(FIXED_PHYSICS_DT);
                    self.renderer.step_gpu_sim_only(
                        &self.device,
                        &self.queue,
                        &world,
                        FIXED_PHYSICS_DT,
                    );
                }
            }
        }

        let (out_w, out_h, out_rgba, draw_calls) = match opts.mode {
            CaptureMode::Beauty => {
                let (w, h, rgba) = self
                    .renderer
                    .render_to_rgba(&self.device, &self.queue, &world)
                    .map_err(CliFailure::render_unavailable)?;
                (w, h, rgba, self.renderer.last_stats.draw_calls)
            }
            CaptureMode::Debug => {
                world.settings.debug_view = opts.debug_view;
                let (w, h, rgba) = self
                    .renderer
                    .render_to_rgba(&self.device, &self.queue, &world)
                    .map_err(CliFailure::render_unavailable)?;
                (w, h, rgba, self.renderer.last_stats.draw_calls)
            }
            CaptureMode::Turntable => {
                let tile_w = req_w.min(240);
                let tile_h = req_h.min(180);
                world.style.camera.virtual_resolution = [tile_w, tile_h];
                world.settings.virtual_width = tile_w;
                world.settings.virtual_height = tile_h;
                let cols = 4u32;
                let rows = 2u32;
                let sheet_w = tile_w * cols;
                let sheet_h = tile_h * rows;
                let mut sheet = vec![0u8; (sheet_w * sheet_h * 4) as usize];
                let mut total_draws = 0u32;
                for idx in 0..8u32 {
                    world.camera.yaw_deg = (idx as f32) * 45.0;
                    let (tw, th, tile_rgba) = self
                        .renderer
                        .render_to_rgba(&self.device, &self.queue, &world)
                        .map_err(CliFailure::render_unavailable)?;
                    total_draws += self.renderer.last_stats.draw_calls;
                    blit_tile(&mut sheet, sheet_w, &tile_rgba, tw, th, (idx % cols) * tile_w, (idx / cols) * tile_h);
                }
                draw_scale_ruler_overlay(&mut sheet, sheet_w, sheet_h);
                (sheet_w, sheet_h, sheet, total_draws)
            }
            CaptureMode::Guide => {
                let tile_w = req_w.min(240);
                let tile_h = req_h.min(180);
                world.style.camera.virtual_resolution = [tile_w, tile_h];
                world.settings.virtual_width = tile_w;
                world.settings.virtual_height = tile_h;
                world.settings.debug_view = DebugView::Normals;
                // 6 canonical guide views: front, right, back, left, top, iso45
                let views: [(f32, f32); 6] = [
                    (0.0, 10.0),
                    (90.0, 10.0),
                    (180.0, 10.0),
                    (270.0, 10.0),
                    (0.0, 82.0),
                    (45.0, 35.264),
                ];
                let cols = 3u32;
                let rows = 2u32;
                let sheet_w = tile_w * cols;
                let sheet_h = tile_h * rows;
                let mut sheet = vec![0u8; (sheet_w * sheet_h * 4) as usize];
                let mut total_draws = 0u32;
                for (idx, (yaw, pitch)) in views.into_iter().enumerate() {
                    world.camera.yaw_deg = yaw;
                    world.camera.elevation_deg = pitch;
                    let (tw, th, tile_rgba) = self
                        .renderer
                        .render_to_rgba(&self.device, &self.queue, &world)
                        .map_err(CliFailure::render_unavailable)?;
                    total_draws += self.renderer.last_stats.draw_calls;
                    let col = (idx as u32) % cols;
                    let row = (idx as u32) / cols;
                    blit_tile(&mut sheet, sheet_w, &tile_rgba, tw, th, col * tile_w, row * tile_h);
                }
                (sheet_w, sheet_h, sheet, total_draws)
            }
        };

        let render_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let png_bytes = encode_rgba_to_png(out_w, out_h, &out_rgba)?;
        let pixel_sha256 = sha256_hex(&out_rgba);

        Ok(CaptureOutput {
            width: out_w,
            height: out_h,
            rgba: out_rgba,
            png_bytes,
            pixel_sha256,
            backend: self.info.backend_label.clone(),
            render_ms,
            draw_calls,
        })
    }
}

fn blit_tile(
    dst: &mut [u8],
    dst_w: u32,
    src: &[u8],
    src_w: u32,
    src_h: u32,
    ox: u32,
    oy: u32,
) {
    let row_bytes = (src_w as usize) * 4;
    for y in 0..src_h {
        let src_off = (y as usize) * row_bytes;
        let dst_off = (((oy + y) * dst_w + ox) as usize) * 4;
        if src_off + row_bytes <= src.len() && dst_off + row_bytes <= dst.len() {
            dst[dst_off..dst_off + row_bytes].copy_from_slice(&src[src_off..src_off + row_bytes]);
        }
    }
}

/// Draws a crisp 1px character-scale reference bar on the left margin of turntable sheets.
fn draw_scale_ruler_overlay(rgba: &mut [u8], w: u32, h: u32) {
    if w < 12 || h < 32 {
        return;
    }
    let x_bar = 4u32;
    let y_start = 8u32;
    let y_end = h.saturating_sub(8);
    for y in y_start..y_end {
        let tick = (y - y_start) % 16 == 0;
        let bar_w = if tick { 5 } else { 2 };
        for dx in 0..bar_w {
            let off = ((y * w + x_bar + dx) as usize) * 4;
            if off + 4 <= rgba.len() {
                rgba[off] = 240;
                rgba[off + 1] = 228;
                rgba[off + 2] = 170;
                rgba[off + 3] = 255;
            }
        }
    }
}

pub fn encode_rgba_to_png(w: u32, h: u32, rgba: &[u8]) -> Result<Vec<u8>, CliFailure> {
    let mut out = Vec::new();
    {
        let mut cursor = Cursor::new(&mut out);
        let mut encoder = png::Encoder::new(&mut cursor, w, h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header().map_err(|e| {
            CliFailure::asset_error(
                format!("PNG header encode failed: {e}"),
                "Check virtual resolution bounds.",
            )
        })?;
        writer.write_image_data(rgba).map_err(|e| {
            CliFailure::asset_error(
                format!("PNG pixel data encode failed: {e}"),
                "Check RGBA buffer size.",
            )
        })?;
    }
    Ok(out)
}
