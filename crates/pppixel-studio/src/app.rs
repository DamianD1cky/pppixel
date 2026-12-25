use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use glam::Vec2;
use pppixel_core::{EngineError, EngineResult, ErrorStage};
use pppixel_gfx::Renderer25D;
use pppixel_runtime::{InputCollector, FIXED_DT_SEC};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

use crate::export::export_desktop_pppak_v3;
use crate::hot_reload::HotReloadWatcher;
use crate::session::{LogLevel, StudioSession};
use crate::ui::draw_studio_ui;

struct ViewportTarget {
    width: u32,
    height: u32,
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    egui_tex_id: egui::TextureId,
}

struct StudioGpu {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    renderer: Renderer25D,
    egui_ctx: egui::Context,
    egui_state: egui_winit::State,
    egui_renderer: egui_wgpu::Renderer,
    viewport: ViewportTarget,
}

impl StudioGpu {
    fn ensure_viewport_size(&mut self, w: u32, h: u32) {
        let w = w.clamp(160, 3840);
        let h = h.clamp(120, 2160);
        if self.viewport.width == w && self.viewport.height == h {
            return;
        }
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("studio_viewport_target"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.egui_renderer.update_egui_texture_from_wgpu_texture(
            &self.device,
            &view,
            wgpu::FilterMode::Nearest,
            self.viewport.egui_tex_id,
        );
        self.viewport.width = w;
        self.viewport.height = h;
        self.viewport._texture = texture;
        self.viewport.view = view;
    }
}

struct StudioApp {
    session: StudioSession,
    watcher: Option<HotReloadWatcher>,
    input: InputCollector,
    gpu: Option<StudioGpu>,
    last_viewport_rect_phys: Option<[f32; 4]>,
    last_frame: Instant,
    accumulator_sec: f32,
    fatal_error: Option<String>,
}

impl StudioApp {
    fn new(mut session: StudioSession) -> Self {
        let watcher = match HotReloadWatcher::watch(&session.project_root) {
            Ok(w) => Some(w),
            Err(err) => {
                session.logs.push(
                    LogLevel::Error,
                    "hot_reload",
                    format!("failed to start filesystem watcher: {err}"),
                );
                None
            }
        };
        Self {
            session,
            watcher,
            input: InputCollector::default(),
            gpu: None,
            last_viewport_rect_phys: None,
            last_frame: Instant::now(),
            accumulator_sec: 0.0,
            fatal_error: None,
        }
    }

    fn init_gpu(&mut self, event_loop: &ActiveEventLoop) -> EngineResult<()> {
        let attrs = Window::default_attributes()
            .with_title(format!(
                "PPPixel 2.5D Studio — {}",
                self.session.engine.project.project_name
            ))
            .with_inner_size(LogicalSize::new(1440, 860));
        let window = Arc::new(
            event_loop
                .create_window(attrs)
                .map_err(|err| EngineError::Validation {
                    stage: ErrorStage::Spatial,
                    message: format!("failed to create studio window: {err}"),
                })?,
        );
        let size = window.inner_size();
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
        let surface = instance
            .create_surface(window.clone())
            .map_err(|err| EngineError::Validation {
                stage: ErrorStage::Spatial,
                message: format!("failed to create wgpu surface: {err}"),
            })?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        }))
        .ok_or_else(|| EngineError::Validation {
            stage: ErrorStage::Spatial,
            message: "no compatible wgpu adapter found".to_string(),
        })?;
        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("pppixel-studio.device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                memory_hints: wgpu::MemoryHints::Performance,
            },
            None,
        ))
        .map_err(|err| EngineError::Validation {
            stage: ErrorStage::Spatial,
            message: format!("failed to request wgpu device: {err}"),
        })?;

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(wgpu::TextureFormat::is_srgb)
            .unwrap_or(caps.formats[0]);
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);

        let mut renderer = Renderer25D::new(
            &device,
            &self.session.engine.scene.camera_config,
            wgpu::TextureFormat::Rgba8UnormSrgb,
        )?;
        self.session
            .engine
            .upload_assets_to_renderer(&device, &queue, &mut renderer)?;

        let egui_ctx = egui::Context::default();
        let egui_state = egui_winit::State::new(
            egui_ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            window.theme(),
            None,
        );
        let mut egui_renderer = egui_wgpu::Renderer::new(&device, format, None, 1, false);
        let vp_w = 960u32;
        let vp_h = 540u32;
        let vp_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("studio_viewport_target"),
            size: wgpu::Extent3d {
                width: vp_w,
                height: vp_h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let vp_view = vp_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let egui_tex_id =
            egui_renderer.register_native_texture(&device, &vp_view, wgpu::FilterMode::Nearest);

        self.gpu = Some(StudioGpu {
            window,
            surface,
            device,
            queue,
            config,
            renderer,
            egui_ctx,
            egui_state,
            egui_renderer,
            viewport: ViewportTarget {
                width: vp_w,
                height: vp_h,
                _texture: vp_tex,
                view: vp_view,
                egui_tex_id,
            },
        });
        Ok(())
    }

    fn render_frame(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last_frame).as_secs_f32().clamp(0.0, 0.1);
        self.last_frame = now;

        let (saw_fs_event, fs_errors) = self
            .watcher
            .as_ref()
            .map(HotReloadWatcher::drain_pending)
            .unwrap_or((false, Vec::new()));
        for err in fs_errors {
            self.session.logs.push(
                LogLevel::Error,
                "hot_reload",
                format!("filesystem watcher error: {err}"),
            );
        }
        if saw_fs_event {
            let rep = self.session.poll_hot_reload();
            if rep.gpu_reupload_needed {
                if let Some(gpu) = &mut self.gpu {
                    if let Err(err) = self.session.engine.upload_assets_to_renderer(
                        &gpu.device,
                        &gpu.queue,
                        &mut gpu.renderer,
                    ) {
                        self.session.logs.push(
                            LogLevel::Error,
                            "gpu",
                            format!("atlas GPU re-upload failed: {err}"),
                        );
                    }
                }
            }
        }

        let (vp_w, vp_h) = match &self.gpu {
            Some(g) => (g.viewport.width, g.viewport.height),
            None => return,
        };

        if self.session.playing {
            self.accumulator_sec += dt;
            let mut steps = 0;
            while self.accumulator_sec >= FIXED_DT_SEC && steps < 4 {
                let vp = self.session.engine.build_viewport(vp_w, vp_h);
                let inp = self.input.build_frame(Some(&vp));
                if let Err(err) = self.session.engine.step_fixed(&inp) {
                    self.session
                        .logs
                        .push(LogLevel::Error, "sim", format!("step error: {err}"));
                    self.session.playing = false;
                    break;
                }
                self.accumulator_sec -= FIXED_DT_SEC;
                steps += 1;
            }
        }

        self.session.engine.rebuild_ui_nodes([vp_w, vp_h]);
        let vp = self.session.engine.build_viewport(vp_w, vp_h);

        let Some(gpu) = &mut self.gpu else {
            return;
        };
        let render_in = self.session.engine.build_render_input(&vp, dt);
        let tel = gpu.renderer.render_frame(
            &gpu.device,
            &gpu.queue,
            &gpu.viewport.view,
            [gpu.viewport.width, gpu.viewport.height],
            &render_in,
        );
        self.session.engine.last_telemetry = tel;

        let raw_input = gpu.egui_state.take_egui_input(&gpu.window);
        let mut ui_res = Default::default();
        let full_output = gpu.egui_ctx.run(raw_input, |ctx| {
            ui_res = draw_studio_ui(
                ctx,
                &mut self.session,
                &vp,
                gpu.viewport.egui_tex_id,
                [gpu.viewport.width, gpu.viewport.height],
            );
        });
        gpu.egui_state
            .handle_platform_output(&gpu.window, full_output.platform_output);

        let frame = match gpu.surface.get_current_texture() {
            Ok(f) => f,
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                gpu.surface.configure(&gpu.device, &gpu.config);
                return;
            }
            Err(_) => return,
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let tris = gpu
            .egui_ctx
            .tessellate(full_output.shapes, full_output.pixels_per_point);
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [gpu.config.width, gpu.config.height],
            pixels_per_point: full_output.pixels_per_point,
        };
        for (id, delta) in &full_output.textures_delta.set {
            gpu.egui_renderer
                .update_texture(&gpu.device, &gpu.queue, *id, delta);
        }
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("studio_egui_encoder"),
            });
        gpu.egui_renderer
            .update_buffers(&gpu.device, &gpu.queue, &mut encoder, &tris, &screen);
        {
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("studio_egui_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.08,
                            g: 0.09,
                            b: 0.11,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            gpu.egui_renderer
                .render(&mut pass.forget_lifetime(), &tris, &screen);
        }
        gpu.queue.submit(Some(encoder.finish()));
        frame.present();
        for id in &full_output.textures_delta.free {
            gpu.egui_renderer.free_texture(id);
        }

        if let Some([u, v]) = ui_res.picked_viewport_uv {
            let phys = Vec2::new(
                u * gpu.viewport.width as f32,
                v * gpu.viewport.height as f32,
            );
            if let Some(stage_px) = vp.phys_to_stage_px(phys) {
                self.session.pick_at_stage_px(stage_px, &vp);
            }
        }
        if let Some(rect) = ui_res.viewport_rect_phys {
            self.last_viewport_rect_phys = Some(rect);
        }
        if let Some([nw, nh]) = ui_res.viewport_size {
            gpu.ensure_viewport_size(nw, nh);
        }
        if ui_res.request_save {
            if let Err(err) = self.session.save_scene() {
                self.session
                    .logs
                    .push(LogLevel::Error, "store", format!("save failed: {err}"));
            }
        }
        if ui_res.request_export {
            let dist = self.session.project_root.join("dist");
            match export_desktop_pppak_v3(&self.session.project_root, &dist) {
                Ok(rep) => {
                    self.session.logs.push(
                        LogLevel::Info,
                        "export",
                        format!(
                            "exported PPPAK v3 '{}' ({} entries, {} bytes)",
                            rep.pak_path.display(),
                            rep.entry_count,
                            rep.pak_bytes
                        ),
                    );
                }
                Err(err) => {
                    self.session
                        .logs
                        .push(LogLevel::Error, "export", format!("export failed: {err}"));
                }
            }
        }
    }
}

impl ApplicationHandler for StudioApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_none() {
            if let Err(err) = self.init_gpu(event_loop) {
                self.fatal_error = Some(err.to_string());
                event_loop.exit();
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        if let Some(gpu) = &mut self.gpu {
            let resp = gpu.egui_state.on_window_event(&gpu.window, &event);
            if self.session.playing {
                match &event {
                    WindowEvent::CursorMoved { position, .. } => {
                        let (mx, my) = if let Some([rx, ry, rw, rh]) = self.last_viewport_rect_phys
                        {
                            let lx = (position.x as f32 - rx) * (gpu.viewport.width as f32 / rw);
                            let ly = (position.y as f32 - ry) * (gpu.viewport.height as f32 / rh);
                            (lx, ly)
                        } else {
                            (position.x as f32, position.y as f32)
                        };
                        self.input.set_mouse_phys(mx, my);
                    }
                    WindowEvent::MouseInput { state, button, .. } => {
                        let down = *state == ElementState::Pressed;
                        let name = match button {
                            MouseButton::Left => "MouseLeft",
                            MouseButton::Right => "MouseRight",
                            MouseButton::Middle => "MouseMiddle",
                            _ => "MouseOther",
                        };
                        if !down || !resp.consumed {
                            self.input.set_mouse_button(name, down);
                        }
                    }
                    _ => {}
                }
            }
            if resp.consumed {
                return;
            }
        }
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(sz) => {
                if let Some(gpu) = &mut self.gpu {
                    gpu.config.width = sz.width.max(1);
                    gpu.config.height = sz.height.max(1);
                    gpu.surface.configure(&gpu.device, &gpu.config);
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.input
                    .set_mouse_phys(position.x as f32, position.y as f32);
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let down = state == ElementState::Pressed;
                let name = match button {
                    MouseButton::Left => "MouseLeft",
                    MouseButton::Right => "MouseRight",
                    MouseButton::Middle => "MouseMiddle",
                    _ => "MouseOther",
                };
                self.input.set_mouse_button(name, down);
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    let down = event.state == ElementState::Pressed;
                    if down && code == KeyCode::Space && !self.session.playing {
                        self.session.playing = true;
                    }
                    self.input.set_key(&format!("{code:?}"), down);
                }
            }
            WindowEvent::RedrawRequested => {
                self.render_frame();
                if let Some(gpu) = &self.gpu {
                    gpu.window.request_redraw();
                }
            }
            _ => {}
        }
    }
}

pub fn launch_studio(project_root: PathBuf) -> EngineResult<()> {
    let session = StudioSession::open(&project_root)?;
    let event_loop = EventLoop::new().map_err(|err| EngineError::Validation {
        stage: ErrorStage::Spatial,
        message: format!("failed to initialize winit event loop: {err}"),
    })?;
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = StudioApp::new(session);
    event_loop
        .run_app(&mut app)
        .map_err(|err| EngineError::Validation {
            stage: ErrorStage::Spatial,
            message: format!("studio event loop error: {err}"),
        })?;
    if let Some(err) = app.fatal_error {
        return Err(EngineError::Validation {
            stage: ErrorStage::Spatial,
            message: err,
        });
    }
    Ok(())
}
