use std::sync::mpsc;

use pppixel_core::{EngineError, EngineResult, ErrorStage};

use crate::gbuffer::{unpack_entity_id, StageGBuffer};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpuDebugPickResult {
    pub layer_tag: u8,
    pub stable_id: u32,
    pub raw_packed: u32,
}

/// On-demand asynchronous 1x1 GPU Staging Buffer readback of `rt_entity_id`.
/// Intended strictly for Studio G-Buffer debug inspection; 60Hz gameplay picking uses
/// `pppixel_core::pick_entity_at_stage_px` on CPU with zero GPU stalls.
pub struct DebugGpuPicker {
    staging_buf: wgpu::Buffer,
    pending_rx: Option<mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>>,
}

impl DebugGpuPicker {
    pub fn new(device: &wgpu::Device) -> Self {
        let staging_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("picking.staging_1x1"),
            size: wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        Self {
            staging_buf,
            pending_rx: None,
        }
    }

    /// Enqueues a 1x1 texel copy from `rt_entity_id` at `(stage_x, stage_y)`.
    pub fn enqueue_pick(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        gbuf: &StageGBuffer,
        stage_x: u32,
        stage_y: u32,
    ) -> EngineResult<()> {
        if self.pending_rx.is_some() {
            return Err(EngineError::Validation {
                stage: ErrorStage::Spatial,
                message: "a debug GPU pick readback is already in flight".to_string(),
            });
        }
        let x = stage_x.min(gbuf.width.saturating_sub(1));
        let y = stage_y.min(gbuf.height.saturating_sub(1));
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &gbuf.rt_entity_id,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &self.staging_buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
                    rows_per_image: Some(1),
                },
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        Ok(())
    }

    /// Starts async buffer mapping after the command buffer has been submitted.
    pub fn request_map(&mut self) {
        if self.pending_rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.staging_buf
            .slice(0..4)
            .map_async(wgpu::MapMode::Read, move |res| {
                let _ = tx.send(res);
            });
        self.pending_rx = Some(rx);
    }

    /// Non-blocking poll; returns `Some(Ok(result))` once GPU readback completes.
    pub fn try_take_result(
        &mut self,
        device: &wgpu::Device,
    ) -> Option<EngineResult<GpuDebugPickResult>> {
        device.poll(wgpu::Maintain::Poll);
        let rx = self.pending_rx.as_ref()?;
        match rx.try_recv() {
            Ok(Ok(())) => {
                let data = self.staging_buf.slice(0..4).get_mapped_range();
                let raw_packed = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
                drop(data);
                self.staging_buf.unmap();
                self.pending_rx = None;
                let (layer_tag, stable_id) = unpack_entity_id(raw_packed);
                Some(Ok(GpuDebugPickResult {
                    layer_tag,
                    stable_id,
                    raw_packed,
                }))
            }
            Ok(Err(err)) => {
                self.pending_rx = None;
                Some(Err(EngineError::Validation {
                    stage: ErrorStage::Spatial,
                    message: format!("GPU pick map_async failed: {err}"),
                }))
            }
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.pending_rx = None;
                Some(Err(EngineError::Validation {
                    stage: ErrorStage::Spatial,
                    message: "GPU pick channel disconnected".to_string(),
                }))
            }
        }
    }

    /// Blocking helper for headless tests / CLI debug inspection.
    pub fn read_blocking(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        gbuf: &StageGBuffer,
        stage_x: u32,
        stage_y: u32,
    ) -> EngineResult<GpuDebugPickResult> {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("picking.read_blocking"),
        });
        self.enqueue_pick(&mut encoder, gbuf, stage_x, stage_y)?;
        queue.submit(Some(encoder.finish()));
        self.request_map();
        device.poll(wgpu::Maintain::Wait);
        self.try_take_result(device).unwrap_or_else(|| {
            Err(EngineError::Validation {
                stage: ErrorStage::Spatial,
                message: "GPU pick readback did not resolve after Wait".to_string(),
            })
        })
    }
}

/// Creates an offscreen RGBA render target texture suitable for layered headless readback.
pub fn create_offscreen_target(
    device: &wgpu::Device,
    label: &str,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

/// Synchronously reads back an RGBA8 or BGRA8 texture into tightly packed RGBA8 CPU bytes (`width * height * 4`).
pub fn readback_rgba8_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
) -> EngineResult<(u32, u32, Vec<u8>)> {
    if width == 0 || height == 0 {
        return Err(EngineError::Validation {
            stage: ErrorStage::Spatial,
            message: format!("readback_rgba8_texture requires non-zero dimensions, got {width}x{height}"),
        });
    }
    let swizzle_bgra = match texture.format() {
        wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba8UnormSrgb => false,
        wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb => true,
        other => {
            return Err(EngineError::Validation {
                stage: ErrorStage::Spatial,
                message: format!(
                    "readback_rgba8_texture supports only RGBA8/BGRA8 formats, got {other:?}"
                ),
            });
        }
    };
    let bpp = 4u32;
    let unpadded = width * bpp;
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let padded = unpadded.div_ceil(align) * align;
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("picking.readback_staging"),
        size: (padded as u64) * (height as u64),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("picking.readback_copy"),
    });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    queue.submit(Some(encoder.finish()));

    let (tx, rx) = mpsc::channel();
    staging.slice(..).map_async(wgpu::MapMode::Read, move |res| {
        let _ = tx.send(res);
    });
    device.poll(wgpu::Maintain::Wait);
    rx.recv()
        .map_err(|_| EngineError::Validation {
            stage: ErrorStage::Spatial,
            message: "texture readback channel closed unexpectedly".to_string(),
        })?
        .map_err(|err| EngineError::Validation {
            stage: ErrorStage::Spatial,
            message: format!("texture readback map_async failed: {err}"),
        })?;

    let mapped = staging.slice(..).get_mapped_range();
    let mut rgba = Vec::with_capacity((unpadded as usize) * (height as usize));
    for row in 0..height as usize {
        let start = row * (padded as usize);
        rgba.extend_from_slice(&mapped[start..start + (unpadded as usize)]);
    }
    drop(mapped);
    staging.unmap();
    if swizzle_bgra {
        for px in rgba.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }
    }
    Ok((width, height, rgba))
}

/// Creates a headless wgpu `(Device, Queue, AdapterInfo)` supporting hardware GPU or software fallback.
pub async fn create_headless_device() -> EngineResult<(wgpu::Device, wgpu::Queue, wgpu::AdapterInfo)> {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
        backends: wgpu::Backends::all(),
        ..Default::default()
    });
    let adapter = match instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: false,
        })
        .await
    {
        Some(a) => a,
        None => instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                compatible_surface: None,
                force_fallback_adapter: true,
            })
            .await
            .ok_or_else(|| EngineError::Validation {
                stage: ErrorStage::Spatial,
                message: "no compatible wgpu adapter found for headless rendering".to_string(),
            })?,
    };
    let info = adapter.get_info();
    let (device, queue) = adapter
        .request_device(
            &wgpu::DeviceDescriptor {
                label: Some("pppixel.headless_device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                memory_hints: wgpu::MemoryHints::Performance,
            },
            None,
        )
        .await
        .map_err(|err| EngineError::Validation {
            stage: ErrorStage::Spatial,
            message: format!("wgpu request_device failed: {err}"),
        })?;
    Ok((device, queue, info))
}

#[cfg(feature = "shader-validation")]
pub fn validate_all_wgsl_shaders() -> EngineResult<()> {
    const SHADERS: [(&str, &str); 13] = [
        ("relief_gbuffer.wgsl", include_str!("shaders/relief_gbuffer.wgsl")),
        ("canopy_reveal.wgsl", include_str!("shaders/canopy_reveal.wgsl")),
        ("lighting_25d.wgsl", include_str!("shaders/lighting_25d.wgsl")),
        ("water_ssr.wgsl", include_str!("shaders/water_ssr.wgsl")),
        ("hd2d_shadow.wgsl", include_str!("shaders/hd2d_shadow.wgsl")),
        ("hd2d_gbuffer.wgsl", include_str!("shaders/hd2d_gbuffer.wgsl")),
        ("hd2d_resolve.wgsl", include_str!("shaders/hd2d_resolve.wgsl")),
        ("hd2d_lighting.wgsl", include_str!("shaders/hd2d_lighting.wgsl")),
        ("hd2d_water_post.wgsl", include_str!("shaders/hd2d_water_post.wgsl")),
        ("particles_sim.wgsl", include_str!("particles_sim.wgsl")),
        ("particles_render.wgsl", include_str!("particles_render.wgsl")),
        ("stage_present.wgsl", include_str!("shaders/stage_present.wgsl")),
        ("ui_native.wgsl", include_str!("native_ui/ui_native.wgsl")),
    ];
    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    );
    for (name, src) in SHADERS {
        let module = naga::front::wgsl::parse_str(src).map_err(|err| EngineError::Validation {
            stage: ErrorStage::Spatial,
            message: format!("WGSL parse failed in {name}: {err}"),
        })?;
        validator
            .validate(&module)
            .map_err(|err| EngineError::Validation {
                stage: ErrorStage::Spatial,
                message: format!("WGSL validation failed in {name}: {err}"),
            })?;
    }
    Ok(())
}
