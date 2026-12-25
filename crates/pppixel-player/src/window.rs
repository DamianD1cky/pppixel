use std::sync::Arc;
use std::time::Instant;

use pppixel_core::{EngineError, EngineResult, ErrorStage};
use pppixel_gfx::{DebugViewMode, Renderer25D};
use pppixel_runtime::{ActiveToast, InputCollector, RuntimeEngine, FIXED_DT_SEC};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

use crate::PlayerLaunchConfig;

struct GpuState {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    renderer: Renderer25D,
}

struct PlayerApp {
    launch: PlayerLaunchConfig,
    engine: RuntimeEngine,
    input: InputCollector,
    gpu: Option<GpuState>,
    accumulator_sec: f32,
    last_frame: Instant,
    fps_mark: Instant,
    fps_frames: u32,
    fatal_error: Option<String>,
}

impl PlayerApp {
    fn new(launch: PlayerLaunchConfig, engine: RuntimeEngine) -> Self {
        let now = Instant::now();
        Self {
            launch,
            engine,
            input: InputCollector::default(),
            gpu: None,
            accumulator_sec: 0.0,
            last_frame: now,
            fps_mark: now,
            fps_frames: 0,
            fatal_error: None,
        }
    }

    fn init_gpu(&mut self, event_loop: &ActiveEventLoop) -> EngineResult<()> {
        let title = self
            .launch
            .title_override
            .clone()
            .unwrap_or_else(|| format!("PPPixel 2.5D — {}", self.engine.project.project_name));
        let attrs = Window::default_attributes()
            .with_title(title)
            .with_inner_size(LogicalSize::new(
                self.launch.window_width,
                self.launch.window_height,
            ));
        let window = Arc::new(
            event_loop
                .create_window(attrs)
                .map_err(|err| EngineError::Validation {
                    stage: ErrorStage::Spatial,
                    message: format!("failed to create native window: {err}"),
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
            message: "no compatible wgpu graphics adapter found".to_string(),
        })?;
        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("pppixel-player.device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                memory_hints: wgpu::MemoryHints::Performance,
            },
            None,
        ))
        .map_err(|err| EngineError::Validation {
            stage: ErrorStage::Spatial,
            message: format!("failed to open wgpu device: {err}"),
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

        let mut renderer = Renderer25D::new(&device, &self.engine.scene.camera_config, format)?;
        self.engine
            .upload_assets_to_renderer(&device, &queue, &mut renderer)?;

        self.gpu = Some(GpuState {
            window,
            surface,
            device,
            queue,
            config,
            renderer,
        });
        Ok(())
    }

    fn tick_and_render(&mut self) {
        let now = Instant::now();
        let frame_dt = (now - self.last_frame).as_secs_f32().clamp(0.0, 0.1);
        self.last_frame = now;
        self.accumulator_sec += frame_dt;

        let (win_w, win_h) = match &self.gpu {
            Some(g) => (g.config.width, g.config.height),
            None => return,
        };

        let mut steps = 0;
        while self.accumulator_sec >= FIXED_DT_SEC && steps < 4 {
            if steps == 0 {
                self.input.poll_gamepad();
                if let Some(gpu) = &mut self.gpu {
                    if self.input.gamepad_just_pressed("LeftBumper") {
                        gpu.renderer
                            .pass_ui
                            .presentation
                            .cycle_focus(&gpu.renderer.last_ui_elements, -1);
                    }
                    if self.input.gamepad_just_pressed("RightBumper") {
                        gpu.renderer
                            .pass_ui
                            .presentation
                            .cycle_focus(&gpu.renderer.last_ui_elements, 1);
                    }
                    if self.input.gamepad_just_pressed("South") {
                        if let Some(intent) = gpu
                            .renderer
                            .pass_ui
                            .presentation
                            .activate_focused(&gpu.renderer.last_ui_elements)
                        {
                            self.input.push_ui_intent(intent);
                            self.input.consume_gamepad_press("South");
                        }
                    }
                }
            }
            let vp = self.engine.build_viewport(win_w, win_h);
            let input_frame = self.input.build_frame(Some(&vp));
            if let Err(err) = self.engine.step_fixed(&input_frame) {
                tracing::error!(error_code = err.error_code(), error = %err, "simulation step error");
            }
            self.accumulator_sec -= FIXED_DT_SEC;
            steps += 1;
        }
        if steps >= 4 && self.accumulator_sec > FIXED_DT_SEC {
            self.accumulator_sec = FIXED_DT_SEC;
        }

        self.engine.rebuild_ui_nodes([win_w, win_h]);
        let vp = self.engine.build_viewport(win_w, win_h);

        let Some(gpu) = &mut self.gpu else {
            return;
        };
        let frame = match gpu.surface.get_current_texture() {
            Ok(f) => f,
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                gpu.surface.configure(&gpu.device, &gpu.config);
                return;
            }
            Err(err) => {
                tracing::warn!(error = %err, "surface acquire skipped frame");
                return;
            }
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let render_in = self.engine.build_render_input(&vp, frame_dt);
        let telemetry = gpu.renderer.render_frame(
            &gpu.device,
            &gpu.queue,
            &view,
            [gpu.config.width, gpu.config.height],
            &render_in,
        );
        self.engine.last_telemetry = telemetry;
        frame.present();

        self.fps_frames += 1;
        if self.fps_mark.elapsed().as_secs_f32() >= 1.0 {
            let fps = self.fps_frames as f32 / self.fps_mark.elapsed().as_secs_f32();
            gpu.window.set_title(&format!(
                "PPPixel 2.5D — {} | {:.0} FPS | {:.2} ms",
                self.engine.project.project_name, fps, self.engine.last_telemetry.total_cpu_ms
            ));
            self.fps_frames = 0;
            self.fps_mark = Instant::now();
        }
    }
}

impl ApplicationHandler for PlayerApp {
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
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(new_size) => {
                if let Some(gpu) = &mut self.gpu {
                    gpu.config.width = new_size.width.max(1);
                    gpu.config.height = new_size.height.max(1);
                    gpu.surface.configure(&gpu.device, &gpu.config);
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.input.set_mouse_phys(position.x as f32, position.y as f32);
                if let Some(gpu) = &mut self.gpu {
                    let res = gpu.renderer.pass_ui.presentation.handle_pointer(
                        &gpu.renderer.last_ui_elements,
                        position.x as i32,
                        position.y as i32,
                        false,
                    );
                    if let Some(intent) = res.intent {
                        self.input.push_ui_intent(intent);
                    }
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let pressed = state == ElementState::Pressed;
                let name = match button {
                    MouseButton::Left => "MouseLeft",
                    MouseButton::Right => "MouseRight",
                    MouseButton::Middle => "MouseMiddle",
                    _ => "MouseOther",
                };
                if button == MouseButton::Left {
                    if let (Some([mx, my]), Some(gpu)) = (self.input.mouse_phys(), &mut self.gpu) {
                        let res = gpu.renderer.pass_ui.presentation.handle_pointer(
                            &gpu.renderer.last_ui_elements,
                            mx as i32,
                            my as i32,
                            pressed,
                        );
                        if let Some(intent) = res.intent {
                            self.input.push_ui_intent(intent);
                        }
                        if res.consumed {
                            if !pressed {
                                self.input.set_mouse_button(name, false);
                            }
                            return;
                        }
                    }
                }
                self.input.set_mouse_button(name, pressed);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let dy = match delta {
                    winit::event::MouseScrollDelta::LineDelta(_, y) => -(y * 28.0) as i32,
                    winit::event::MouseScrollDelta::PixelDelta(pos) => -(pos.y as i32),
                };
                if dy != 0 {
                    if let Some(gpu) = &mut self.gpu {
                        gpu.renderer
                            .pass_ui
                            .presentation
                            .scroll_by(&gpu.renderer.last_ui_elements, dy);
                    }
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let pressed = event.state == ElementState::Pressed;
                if let PhysicalKey::Code(code) = event.physical_key {
                    if pressed {
                        match code {
                            KeyCode::F1 => self.engine.debug_mode = DebugViewMode::Final,
                            KeyCode::F2 => self.engine.debug_mode = DebugViewMode::Albedo,
                            KeyCode::F3 => self.engine.debug_mode = DebugViewMode::Normal,
                            KeyCode::F4 => self.engine.debug_mode = DebugViewMode::Height,
                            KeyCode::F5 => {
                                match self.engine.save_slot("quicksave") {
                                    Ok(path) => {
                                        tracing::info!(path = %path.display(), "quicksave written");
                                        self.engine.ui_state.toast = Some(ActiveToast {
                                            text: "快速存档已保存 (quicksave)".to_string(),
                                            remaining_sec: 2.2,
                                        });
                                    }
                                    Err(err) => {
                                        tracing::error!(error = %err, "quicksave failed");
                                        self.engine.ui_state.toast = Some(ActiveToast {
                                            text: format!("存档失败: {err}"),
                                            remaining_sec: 3.0,
                                        });
                                    }
                                }
                            }
                            KeyCode::F6 => self.engine.debug_mode = DebugViewMode::Canopy,
                            KeyCode::F7 => self.engine.debug_mode = DebugViewMode::EntityId,
                            KeyCode::F8 => self.engine.debug_mode = DebugViewMode::Lighting,
                            KeyCode::F9 => {
                                match self.engine.load_slot("quicksave") {
                                    Ok(()) => {
                                        tracing::info!("quicksave loaded");
                                        self.engine.ui_state.toast = Some(ActiveToast {
                                            text: "已读取快速存档 (quicksave)".to_string(),
                                            remaining_sec: 2.2,
                                        });
                                    }
                                    Err(err) => {
                                        tracing::error!(error = %err, "quickload failed");
                                        self.engine.ui_state.toast = Some(ActiveToast {
                                            text: format!("读档失败: {err}"),
                                            remaining_sec: 3.0,
                                        });
                                    }
                                }
                            }
                            KeyCode::Tab => {
                                if let Some(gpu) = &mut self.gpu {
                                    gpu.renderer
                                        .pass_ui
                                        .presentation
                                        .cycle_focus(&gpu.renderer.last_ui_elements, 1);
                                }
                            }
                            KeyCode::Enter | KeyCode::NumpadEnter => {
                                if let Some(gpu) = &mut self.gpu {
                                    if let Some(intent) = gpu
                                        .renderer
                                        .pass_ui
                                        .presentation
                                        .activate_focused(&gpu.renderer.last_ui_elements)
                                    {
                                        self.input.push_ui_intent(intent);
                                        return;
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    self.input.set_key(&format!("{code:?}"), pressed);
                }
            }
            WindowEvent::RedrawRequested => {
                self.tick_and_render();
                if let Some(gpu) = &self.gpu {
                    gpu.window.request_redraw();
                }
            }
            _ => {}
        }
    }
}

pub fn run_native_window(launch: PlayerLaunchConfig, engine: RuntimeEngine) -> EngineResult<()> {
    let event_loop = EventLoop::new().map_err(|err| EngineError::Validation {
        stage: ErrorStage::Spatial,
        message: format!("failed to initialize winit event loop: {err}"),
    })?;
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = PlayerApp::new(launch, engine);
    event_loop
        .run_app(&mut app)
        .map_err(|err| EngineError::Validation {
            stage: ErrorStage::Spatial,
            message: format!("window event loop error: {err}"),
        })?;
    if let Some(msg) = app.fatal_error {
        return Err(EngineError::Validation {
            stage: ErrorStage::Spatial,
            message: msg,
        });
    }
    Ok(())
}
