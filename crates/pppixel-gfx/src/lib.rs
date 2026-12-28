pub mod atlas_gpu;
pub mod gbuffer;
pub mod gpu_particles;
pub mod mesh_3d;
pub mod native_ui;
pub mod ocean_lut;
pub mod pass_canopy;
pub mod pass_hd2d;
pub mod pass_lighting;
pub mod pass_present;
pub mod pass_relief;
pub mod pass_water_ssr;
pub mod picking;
pub mod vox_loader;

use std::time::Instant;

use pppixel_core::{
    AssetRegistry, Camera25DConfig, CompiledTileSet, EngineError, EngineResult, ErrorStage,
    MultiLayerTileMap, ParticleBurst25D, ParticleEmitter25D, PointLight25D, SimWorld, StyleDnaV5,
    ViewportTransform, WaterZone25D, WindFieldConfig,
};

pub use atlas_gpu::{AtlasPageColorInput, AtlasPageUpload, GpuAtlasManager, GpuPageMapping};
pub use gbuffer::{
    pack_entity_id, unpack_entity_id, DebugViewMode, StageGBuffer, LAYER_TAG_BODY,
    LAYER_TAG_CANOPY, LAYER_TAG_DECAL, LAYER_TAG_GROUND,
};
pub use gbuffer::{with_semantic_outline, ENTITY_FLAG_SEMANTIC_OUTLINE};
pub use gpu_particles::{GpuParticle25DPass, MAX_GPU_EMITTERS_25D, MAX_GPU_PARTICLES_25D};
pub use mesh_3d::{
    build_hd2d_material_layers, build_hd2d_scene_meshes, build_sakura_petals_mesh,
    load_gltf_or_glb, sample_hd2d_ground_z, CpuMesh3D, MatLayer, Vertex3D,
};
pub use ocean_lut::{build_ocean_currents_rgba8, OCEAN_CURRENTS_SIZE};
pub use native_ui::{
    ComputedUiElement, FontAtlas, NativeUiPass, NineSliceStyle, PhysicalRect, RichTextSpan, UiNode,
    UiPointerResult, UiPresentationState, UiWidgetKind, BUILTIN_CJK_PIXEL_FONT_BYTES,
    BUILTIN_CJK_PIXEL_FONT_LICENSE, FONT_ATLAS_SIZE,
};
pub use pass_canopy::CanopyRevealPass;
pub use pass_hd2d::{Hd2DPass, PlacedMesh3D};
pub use pass_lighting::Lighting25DPass;
pub use pass_present::StagePresentPass;
pub use pass_relief::{FrameDrawBatch, ReliefGBufferPass, SpriteInstanceGpu};
pub use pass_water_ssr::{WaterSsrPass, MAX_WATER_ZONES};
pub use picking::{
    create_offscreen_target, readback_rgba8_texture, DebugGpuPicker, GpuDebugPickResult,
};
pub use vox_loader::{load_vox_mesh, VoxLoadOptions, VoxModel, MAT_LAYER_VERTEX_COLOR};
#[cfg(feature = "shader-validation")]
pub use picking::validate_all_wgsl_shaders;

#[derive(Debug, Clone, Default)]
pub struct FrameTelemetry {
    pub pass1_relief_ms: f32,
    pub pass2_canopy_ms: f32,
    pub pass3_lighting_ms: f32,
    pub pass4_water_ssr_ms: f32,
    pub pass5_particles_ms: f32,
    pub pass6_present_ms: f32,
    pub pass7_ui_ms: f32,
    pub total_cpu_ms: f32,
    pub draw_calls: u32,
    pub relief_instances: u32,
    pub canopy_instances: u32,
    pub culled_chunks: u32,
    pub active_gpu_particles: u32,
    pub atlas_pages: u32,
    pub swatch_slots_used: u32,
    pub vram_gbuffer_bytes: u64,
    pub vram_atlas_bytes: u64,
    pub vram_particles_bytes: u64,
    pub vram_font_bytes: u64,
}

impl FrameTelemetry {
    pub fn total_vram_bytes(&self) -> u64 {
        self.vram_gbuffer_bytes
            + self.vram_atlas_bytes
            + self.vram_particles_bytes
            + self.vram_font_bytes
    }
}

pub struct RenderFrameInput<'a> {
    pub viewport: &'a ViewportTransform,
    pub tilemap: &'a MultiLayerTileMap,
    pub tileset: Option<&'a CompiledTileSet>,
    pub sim: &'a SimWorld,
    pub registry: &'a AssetRegistry,
    pub style: &'a StyleDnaV5,
    pub lights: &'a [PointLight25D],
    pub water_zones: &'a [WaterZone25D],
    pub emitters: &'a [ParticleEmitter25D],
    pub bursts: &'a [ParticleBurst25D],
    pub wind: &'a WindFieldConfig,
    pub ui_roots: &'a [UiNode],
    pub debug_mode: DebugViewMode,
    pub dt_sec: f32,
    pub time_sec: f32,
}

/// Modular 7-Pass 2.5D wgpu pixel renderer with native high-res CJK UI.
pub struct Renderer25D {
    pub gbuf: StageGBuffer,
    pub atlas: GpuAtlasManager,
    pub pass_relief: ReliefGBufferPass,
    pub pass_canopy: CanopyRevealPass,
    pub pass_lighting: Lighting25DPass,
    pub pass_water: WaterSsrPass,
    pub pass_hd2d: Hd2DPass,
    pub pass_particles: GpuParticle25DPass,
    pub pass_present: StagePresentPass,
    pub pass_ui: NativeUiPass,
    pub debug_picker: DebugGpuPicker,
    canopy_entity_id_bg: wgpu::BindGroup,
    lighting_gbuf_bg: wgpu::BindGroup,
    water_input_bg: wgpu::BindGroup,
    particles_sim_bg: wgpu::BindGroup,
    particles_render_bg: wgpu::BindGroup,
    present_input_bg: wgpu::BindGroup,
    pub last_ui_elements: Vec<ComputedUiElement>,
    pub last_telemetry: FrameTelemetry,
}

impl Renderer25D {
    pub fn new(
        device: &wgpu::Device,
        camera: &Camera25DConfig,
        target_format: wgpu::TextureFormat,
    ) -> EngineResult<Self> {
        camera.validate()?;
        let gbuf = StageGBuffer::from_camera(device, camera);
        let atlas = GpuAtlasManager::new(device);
        let pass_relief = ReliefGBufferPass::new(device, &atlas.bind_group_layout);
        let pass_canopy = CanopyRevealPass::new(device, &atlas.bind_group_layout);
        let pass_lighting = Lighting25DPass::new(device);
        let pass_water = WaterSsrPass::new(device);
        let pass_hd2d = Hd2DPass::new(device, &atlas.bind_group_layout, &gbuf);
        let pass_particles = GpuParticle25DPass::new(device);
        let pass_present = StagePresentPass::new(device, target_format);
        let pass_ui = NativeUiPass::new(device, target_format)?;
        let debug_picker = DebugGpuPicker::new(device);

        let canopy_entity_id_bg = pass_canopy.create_entity_id_bind_group(device, &gbuf);
        let lighting_gbuf_bg = pass_lighting.create_gbuf_bind_group(device, &gbuf);
        let water_input_bg = pass_water.create_input_bind_group(device, &gbuf);
        let (particles_sim_bg, particles_render_bg) = pass_particles.create_bind_groups(device, &gbuf);
        let present_input_bg = pass_present.create_input_bind_group(device, &gbuf);

        Ok(Self {
            gbuf,
            atlas,
            pass_relief,
            pass_canopy,
            pass_lighting,
            pass_water,
            pass_hd2d,
            pass_particles,
            pass_present,
            pass_ui,
            debug_picker,
            canopy_entity_id_bg,
            lighting_gbuf_bg,
            water_input_bg,
            particles_sim_bg,
            particles_render_bg,
            present_input_bg,
            last_ui_elements: Vec::new(),
            last_telemetry: FrameTelemetry::default(),
        })
    }

    /// Creates a headless wgpu `(Device, Queue)` supporting hardware GPU or Lavapipe software fallback.
    pub async fn create_headless_device() -> EngineResult<(wgpu::Device, wgpu::Queue, wgpu::AdapterInfo)> {
        picking::create_headless_device().await
    }

    pub fn ensure_stage_size(&mut self, device: &wgpu::Device, camera: &Camera25DConfig) {
        if camera.validate().is_err() {
            return;
        }
        let [w, h] = camera.stage_texture_size();
        if self.gbuf.resize_if_needed(device, w, h) {
            self.canopy_entity_id_bg = self
                .pass_canopy
                .create_entity_id_bind_group(device, &self.gbuf);
            self.lighting_gbuf_bg = self.pass_lighting.create_gbuf_bind_group(device, &self.gbuf);
            self.water_input_bg = self.pass_water.create_input_bind_group(device, &self.gbuf);
            let (sbg, rbg) = self.pass_particles.create_bind_groups(device, &self.gbuf);
            self.particles_sim_bg = sbg;
            self.particles_render_bg = rbg;
            self.pass_hd2d.rebind_gbuffer(device, &self.gbuf);
            self.present_input_bg = self.pass_present.create_input_bind_group(device, &self.gbuf);
        }
    }

    /// Registers a `.glb` or `.gltf` 3D mesh for entities matching `asset_key` in `PerspectiveHd2D` mode.
    pub fn register_gltf_mesh(
        &mut self,
        asset_key: impl Into<String>,
        path: &std::path::Path,
    ) -> EngineResult<()> {
        self.pass_hd2d.register_gltf_mesh(asset_key, path)
    }

    /// Registers a MagicaVoxel `.vox` mesh for entities matching `asset_key` in `PerspectiveHd2D` mode.
    pub fn register_vox_mesh(
        &mut self,
        asset_key: impl Into<String>,
        path: &std::path::Path,
        opts: &VoxLoadOptions,
    ) -> EngineResult<()> {
        self.pass_hd2d.register_vox_mesh(asset_key, path, opts)
    }

    /// Executes Passes 1–5 (Stage G-Buffer, Canopy Reveal, 2.5D Lighting, Water SSR/Bloom, GPU Particles).
    pub fn encode_stage_passes(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        input: &RenderFrameInput<'_>,
    ) -> FrameTelemetry {
        self.ensure_stage_size(device, &input.viewport.config);
        let t_total = Instant::now();
        let mut tel = FrameTelemetry::default();

        if input.viewport.is_perspective_hd2d() {
            let t_hd = Instant::now();
            let (hd_draws, prim_count) = self.pass_hd2d.encode(
                device,
                queue,
                encoder,
                &self.gbuf,
                &self.atlas,
                input.viewport,
                input.tilemap,
                input.sim,
                input.registry,
                input.style,
                input.lights,
                input.water_zones,
                &input.sim.active_ripples,
                input.time_sec,
            );
            tel.draw_calls += hd_draws;
            tel.relief_instances = prim_count;
            tel.pass1_relief_ms = elapsed_ms(t_hd);
        } else {
            let t1 = Instant::now();
            let batch = FrameDrawBatch::build(
                input.viewport,
                input.tilemap,
                input.tileset,
                input.sim,
                input.registry,
                &self.atlas,
            );
            tel.relief_instances = batch.relief_instances.len() as u32;
            tel.canopy_instances = batch.canopy_instances.len() as u32;
            tel.culled_chunks = batch.culled_chunks;

            tel.draw_calls += self.pass_relief.encode(
                device,
                queue,
                encoder,
                &self.gbuf,
                &self.atlas,
                &batch.relief_instances,
                batch.y_min,
                batch.y_max,
            );
            tel.pass1_relief_ms = elapsed_ms(t1);

            let t2 = Instant::now();
            tel.draw_calls += self.pass_canopy.encode(
                device,
                queue,
                encoder,
                &self.gbuf,
                &self.atlas,
                &self.canopy_entity_id_bg,
                &batch,
            );
            tel.pass2_canopy_ms = elapsed_ms(t2);

            let t3 = Instant::now();
            tel.draw_calls += self.pass_lighting.encode(
                device,
                queue,
                encoder,
                &self.gbuf,
                &self.lighting_gbuf_bg,
                input.viewport,
                input.style,
                input.lights,
                input.time_sec,
            );
            tel.pass3_lighting_ms = elapsed_ms(t3);

            let t4 = Instant::now();
            tel.draw_calls += self.pass_water.encode(
                queue,
                encoder,
                &self.gbuf,
                &self.water_input_bg,
                input.viewport,
                input.style,
                input.water_zones,
                &input.sim.active_ripples,
                input.time_sec,
            );
            tel.pass4_water_ssr_ms = elapsed_ms(t4);
        }

        let t5 = Instant::now();
        if !input.bursts.is_empty() {
            self.pass_particles.spawn_bursts(queue, input.bursts);
        }
        tel.draw_calls += self.pass_particles.encode(
            queue,
            encoder,
            &self.gbuf,
            &self.particles_sim_bg,
            &self.particles_render_bg,
            input.viewport,
            input.wind,
            input.emitters,
            &input.sim.field_kernels,
            input.dt_sec,
            input.time_sec,
        );
        tel.pass5_particles_ms = elapsed_ms(t5);

        tel.active_gpu_particles = self.pass_particles.active_slot_count();
        tel.atlas_pages = self.atlas.page_count() as u32;
        tel.swatch_slots_used = self.atlas.swatch_count() as u32;
        tel.vram_gbuffer_bytes = self.gbuf.vram_bytes()
            + if input.viewport.is_perspective_hd2d() {
                self.pass_hd2d.vram_bytes()
            } else {
                0
            };
        tel.vram_atlas_bytes = self.atlas.vram_bytes();
        tel.vram_particles_bytes = self.pass_particles.vram_bytes();
        tel.vram_font_bytes = self.pass_ui.vram_bytes();
        tel.total_cpu_ms = elapsed_ms(t_total);
        tel
    }

    /// Full 7-Pass frame render onto `target_view` (`window_size` physical pixels).
    pub fn render_frame(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target_view: &wgpu::TextureView,
        window_size: [u32; 2],
        input: &RenderFrameInput<'_>,
    ) -> FrameTelemetry {
        let t_frame = Instant::now();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("renderer25d.frame_encoder"),
        });
        let mut tel = self.encode_stage_passes(device, queue, &mut encoder, input);

        let t6 = Instant::now();
        tel.draw_calls += self.pass_present.encode(
            queue,
            &mut encoder,
            target_view,
            &self.present_input_bg,
            input.viewport,
            input.debug_mode,
        );
        tel.pass6_present_ms = elapsed_ms(t6);

        let t7 = Instant::now();
        let ui_w = if window_size[0] > 0 {
            window_size[0]
        } else {
            input.viewport.window_size[0].max(1)
        };
        let ui_h = if window_size[1] > 0 {
            window_size[1]
        } else {
            input.viewport.window_size[1].max(1)
        };
        if !input.ui_roots.is_empty() {
            let (elements, ui_draws) = self.pass_ui.encode(
                device,
                queue,
                &mut encoder,
                target_view,
                ui_w,
                ui_h,
                Some(input.viewport),
                input.ui_roots,
                false,
            );
            self.last_ui_elements = elements;
            tel.draw_calls += ui_draws;
        } else {
            self.last_ui_elements.clear();
        }
        tel.pass7_ui_ms = elapsed_ms(t7);
        tel.total_cpu_ms = elapsed_ms(t_frame);

        queue.submit(Some(encoder.finish()));
        self.last_telemetry = tel.clone();
        tel
    }

    /// Layered headless readback: captures only the raw `(W_vis + 2) x (H_vis + 2)` 2.5D stage (`rt_stage_final`).
    pub fn capture_stage(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        input: &RenderFrameInput<'_>,
    ) -> EngineResult<(u32, u32, Vec<u8>)> {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("renderer25d.capture_stage"),
        });
        let tel = self.encode_stage_passes(device, queue, &mut encoder, input);
        if input.debug_mode != DebugViewMode::Final {
            let (tex, view) = create_offscreen_target(
                device,
                "capture_stage.debug_target",
                self.gbuf.width,
                self.gbuf.height,
                self.pass_present.target_format(),
            );
            self.pass_present.encode_stage_debug(
                queue,
                &mut encoder,
                &view,
                &self.present_input_bg,
                [self.gbuf.width, self.gbuf.height],
                input.debug_mode,
            );
            queue.submit(Some(encoder.finish()));
            self.last_telemetry = tel;
            return readback_rgba8_texture(device, queue, &tex, self.gbuf.width, self.gbuf.height);
        }
        queue.submit(Some(encoder.finish()));
        self.last_telemetry = tel;
        readback_rgba8_texture(device, queue, &self.gbuf.rt_stage_final, self.gbuf.width, self.gbuf.height)
    }

    /// Layered headless readback: captures only Pass 7 native CJK UI on a transparent canvas.
    pub fn capture_ui(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        window_size: [u32; 2],
        viewport: Option<&ViewportTransform>,
        ui_roots: &[UiNode],
    ) -> EngineResult<(u32, u32, Vec<u8>)> {
        if window_size[0] == 0 || window_size[1] == 0 {
            return Err(EngineError::Validation {
                stage: ErrorStage::Spatial,
                message: format!(
                    "capture_ui requires non-zero window_size, got {}x{}",
                    window_size[0], window_size[1]
                ),
            });
        }
        let (tex, view) = create_offscreen_target(
            device,
            "capture_ui.target",
            window_size[0],
            window_size[1],
            self.pass_present.target_format(),
        );
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("renderer25d.capture_ui"),
        });
        let (elements, _) = self.pass_ui.encode(
            device,
            queue,
            &mut encoder,
            &view,
            window_size[0],
            window_size[1],
            viewport,
            ui_roots,
            true,
        );
        self.last_ui_elements = elements;
        queue.submit(Some(encoder.finish()));
        readback_rgba8_texture(device, queue, &tex, window_size[0], window_size[1])
    }

    /// Layered headless readback: captures the full 7-Pass composite (Stage + SubpixelPresent + Native CJK UI).
    pub fn capture_composite(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        window_size: [u32; 2],
        input: &RenderFrameInput<'_>,
    ) -> EngineResult<(u32, u32, Vec<u8>)> {
        if window_size[0] == 0 || window_size[1] == 0 {
            return Err(EngineError::Validation {
                stage: ErrorStage::Spatial,
                message: format!(
                    "capture_composite requires non-zero window_size, got {}x{}",
                    window_size[0], window_size[1]
                ),
            });
        }
        let (tex, view) = create_offscreen_target(
            device,
            "capture_composite.target",
            window_size[0],
            window_size[1],
            self.pass_present.target_format(),
        );
        let _ = self.render_frame(device, queue, &view, window_size, input);
        readback_rgba8_texture(device, queue, &tex, window_size[0], window_size[1])
    }

    /// On-demand 1x1 GPU debug entity ID readback at `(stage_x, stage_y)`.
    pub fn debug_pick_stage_px(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        stage_x: u32,
        stage_y: u32,
    ) -> EngineResult<GpuDebugPickResult> {
        self.debug_picker
            .read_blocking(device, queue, &self.gbuf, stage_x, stage_y)
    }
}

#[inline]
fn elapsed_ms(start: Instant) -> f32 {
    start.elapsed().as_secs_f32() * 1000.0
}
pub use pass_present::PresentFilterMode;
pub use vox_loader::VoxAuditMetrics;
