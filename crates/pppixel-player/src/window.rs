use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use pppixel_core::{DebugView, World, FIXED_PHYSICS_DT};
use pppixel_gfx::PixelRenderer;
use pppixel_script::{
    step_world_fixed, LuauRuntime, ScriptConfig, ScriptInput, DEFAULT_PLAYABLE_SCRIPT,
};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

use crate::{load_world_from_source, LoadedProjectScene};

struct GpuState {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    renderer: PixelRenderer,
    backend_name: String,
}

struct NativePlayerApp {
    source_path: PathBuf,
    scene_override: Option<String>,
    title: String,
    scene_name: String,
    world: World,
    script_runtime: Option<LuauRuntime>,
    script_error_logged: bool,
    sim_accumulator: f32,
    gpu: Option<GpuState>,
    keys: HashSet<KeyCode>,
    just_pressed: BTreeSet<String>,
    last_frame: Instant,
    fps_mark: Instant,
    frames: u32,
    init_error: Option<String>,
}

impl NativePlayerApp {
    fn new(source_path: PathBuf, scene_override: Option<String>, loaded: LoadedProjectScene) -> Self {
        let now = Instant::now();
        let src = loaded
            .script_source
            .as_deref()
            .unwrap_or(DEFAULT_PLAYABLE_SCRIPT);
        let script_runtime = match LuauRuntime::from_source(src, ScriptConfig::default()) {
            Ok(rt) => Some(rt),
            Err(err) => {
                eprintln!("Luau script initialization failed: {err}");
                None
            }
        };
        Self {
            source_path,
            scene_override,
            title: loaded.title,
            scene_name: loaded.scene_name,
            world: loaded.world,
            script_runtime,
            script_error_logged: false,
            sim_accumulator: 0.0,
            gpu: None,
            keys: HashSet::new(),
            just_pressed: BTreeSet::new(),
            last_frame: now,
            fps_mark: now,
            frames: 0,
            init_error: None,
        }
    }

    fn init_gpu(&mut self, window: Arc<Window>) -> Result<(), String> {
        let size = window.inner_size();
        let width = size.width.max(320);
        let height = size.height.max(180);

        let instance = wgpu::Instance::default();
        let surface = instance
            .create_surface(Arc::clone(&window))
            .map_err(|e| format!("Failed to create wgpu surface: {e}"))?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        }))
        .ok_or_else(|| "No compatible GPU adapter found".to_string())?;

        let backend_name = format!("{:?}", adapter.get_info().backend);
        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("pppixel_native_device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default().using_resolution(adapter.limits()),
                memory_hints: wgpu::MemoryHints::default(),
            },
            None,
        ))
        .map_err(|e| format!("Failed to open GPU device: {e}"))?;

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|fmt| fmt.is_srgb())
            .unwrap_or(caps.formats[0]);
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width,
            height,
            present_mode: wgpu::PresentMode::AutoVsync,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);

        let renderer = PixelRenderer::new(
            &device,
            &queue,
            format,
            self.world.style.camera.virtual_resolution[0],
            self.world.style.camera.virtual_resolution[1],
        );
        self.gpu = Some(GpuState {
            window,
            surface,
            device,
            queue,
            config,
            renderer,
            backend_name,
        });
        Ok(())
    }

    fn build_script_input(&mut self) -> ScriptInput {
        let mut move_x = 0.0f32;
        let mut move_z = 0.0f32;
        if self.keys.contains(&KeyCode::KeyW) || self.keys.contains(&KeyCode::ArrowUp) {
            move_z -= 1.0;
        }
        if self.keys.contains(&KeyCode::KeyS) || self.keys.contains(&KeyCode::ArrowDown) {
            move_z += 1.0;
        }
        if self.keys.contains(&KeyCode::KeyA) || self.keys.contains(&KeyCode::ArrowLeft) {
            move_x -= 1.0;
        }
        if self.keys.contains(&KeyCode::KeyD) || self.keys.contains(&KeyCode::ArrowRight) {
            move_x += 1.0;
        }
        let keys_down = self
            .keys
            .iter()
            .map(|k| format!("{k:?}"))
            .collect::<BTreeSet<_>>();
        let keys_just_pressed = std::mem::take(&mut self.just_pressed);
        ScriptInput {
            keys_down,
            keys_just_pressed,
            move_x,
            move_z,
            mouse_x: 0.0,
            mouse_y: 0.0,
        }
    }

    fn reload_scene(&mut self) {
        match load_world_from_source(&self.source_path, self.scene_override.as_deref()) {
            Ok(loaded) => {
                self.title = loaded.title;
                self.scene_name = loaded.scene_name;
                let next_epoch = self.world.sim_epoch.wrapping_add(1);
                self.world = loaded.world;
                self.world.sim_epoch = next_epoch;
                let src = loaded
                    .script_source
                    .as_deref()
                    .unwrap_or(DEFAULT_PLAYABLE_SCRIPT);
                self.script_runtime = match LuauRuntime::from_source(src, ScriptConfig::default()) {
                    Ok(rt) => Some(rt),
                    Err(err) => {
                        eprintln!("Luau reload failed: {err}");
                        None
                    }
                };
                self.script_error_logged = false;
                self.sim_accumulator = 0.0;
            }
            Err(err) => {
                eprintln!("Reload failed: {err}");
            }
        }
    }

    fn render_frame(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last_frame).as_secs_f32().clamp(0.001, 0.05);
        self.last_frame = now;

        self.sim_accumulator = (self.sim_accumulator + dt).min(FIXED_PHYSICS_DT * 4.0);
        let mut input = self.build_script_input();
        while self.sim_accumulator >= FIXED_PHYSICS_DT {
            self.sim_accumulator -= FIXED_PHYSICS_DT;
            if let Some(rt) = self.script_runtime.as_mut() {
                if let Err(err) = step_world_fixed(&mut self.world, rt, &input) {
                    if !self.script_error_logged {
                        eprintln!("Luau runtime error: {err}");
                        self.script_error_logged = true;
                    }
                    self.world.step(FIXED_PHYSICS_DT);
                }
            } else {
                self.world.step(FIXED_PHYSICS_DT);
            }
            input.keys_just_pressed.clear();
        }

        let Some(gpu) = self.gpu.as_mut() else {
            return;
        };
        let frame = match gpu.surface.get_current_texture() {
            Ok(frame) => frame,
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                gpu.surface.configure(&gpu.device, &gpu.config);
                return;
            }
            Err(wgpu::SurfaceError::OutOfMemory) => {
                eprintln!("Fatal: GPU out of memory");
                return;
            }
            Err(_) => return,
        };

        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        gpu.renderer.render(
            &gpu.device,
            &gpu.queue,
            &view,
            gpu.config.width,
            gpu.config.height,
            &self.world,
        );
        frame.present();

        self.frames += 1;
        let elapsed = (now - self.fps_mark).as_secs_f32();
        if elapsed >= 0.6 {
            let fps = (self.frames as f32 / elapsed).round() as u32;
            gpu.window.set_title(&format!(
                "PPPixel v3.0 · {} [{}] · {} FPS · {} · {}×{}px",
                self.title,
                self.scene_name,
                fps,
                gpu.backend_name,
                self.world.settings.virtual_width,
                self.world.settings.virtual_height
            ));
            self.frames = 0;
            self.fps_mark = now;
        }
    }
}

impl ApplicationHandler for NativePlayerApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title(format!("PPPixel v3.0 · {} [{}]", self.title, self.scene_name))
            .with_inner_size(LogicalSize::new(1280.0, 720.0));
        match event_loop.create_window(attrs) {
            Ok(win) => {
                let window = Arc::new(win);
                if let Err(err) = self.init_gpu(window) {
                    self.init_error = Some(err);
                    event_loop.exit();
                }
            }
            Err(err) => {
                self.init_error = Some(format!("Failed to create native window: {err}"));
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
                if let Some(gpu) = self.gpu.as_mut() {
                    if new_size.width > 0 && new_size.height > 0 {
                        gpu.config.width = new_size.width;
                        gpu.config.height = new_size.height;
                        gpu.surface.configure(&gpu.device, &gpu.config);
                    }
                }
            }
            WindowEvent::KeyboardInput { event: key_ev, .. } => {
                if let PhysicalKey::Code(code) = key_ev.physical_key {
                    match key_ev.state {
                        ElementState::Pressed => {
                            self.keys.insert(code);
                            if !key_ev.repeat {
                                self.just_pressed.insert(format!("{code:?}"));
                                match code {
                                    KeyCode::Escape => event_loop.exit(),
                                    KeyCode::F1 => {
                                        self.world.physics.show_colliders =
                                            !self.world.physics.show_colliders;
                                    }
                                    KeyCode::F2 => {
                                        self.world.settings.night =
                                            if self.world.settings.night > 0.45 { 0.14 } else { 0.78 };
                                    }
                                    KeyCode::F3 => {
                                        self.world.settings.debug_view =
                                            match self.world.settings.debug_view {
                                                DebugView::Lit => DebugView::Normals,
                                                DebugView::Normals => DebugView::Depth,
                                                DebugView::Depth => DebugView::Albedo,
                                                DebugView::Albedo => DebugView::Wetness,
                                                DebugView::Wetness => DebugView::Lit,
                                            };
                                    }
                                    KeyCode::KeyR => self.reload_scene(),
                                    _ => {}
                                }
                            }
                        }
                        ElementState::Released => {
                            self.keys.remove(&code);
                        }
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let dy = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(pos) => (pos.y as f32) * 0.05,
                };
                if dy.abs() > 1e-4 {
                    let factor = if dy > 0.0 { 1.08 } else { 0.92 };
                    self.world.camera.zoom = (self.world.camera.zoom * factor).clamp(0.45, 3.0);
                }
            }
            WindowEvent::RedrawRequested => {
                self.render_frame();
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(gpu) = self.gpu.as_ref() {
            gpu.window.request_redraw();
        }
    }
}

pub fn run_native_player(source_path: &Path, scene_override: Option<&str>) -> Result<(), String> {
    let loaded = load_world_from_source(source_path, scene_override)?;
    let event_loop = EventLoop::new().map_err(|e| format!("Failed to create event loop: {e}"))?;
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = NativePlayerApp::new(
        source_path.to_path_buf(),
        scene_override.map(str::to_string),
        loaded,
    );
    event_loop
        .run_app(&mut app)
        .map_err(|e| format!("Native player loop exited with error: {e}"))?;
    if let Some(err) = app.init_error {
        return Err(err);
    }
    Ok(())
}
