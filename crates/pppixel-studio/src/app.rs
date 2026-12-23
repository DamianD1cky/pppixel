
use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use egui::{Color32, Pos2, Rect, Sense, Stroke, Vec2};
use glam::Vec3;
use pppixel_core::{DebugView, VoxelPrefab};
use pppixel_gfx::PixelRenderer;
use pppixel_script::ScriptInput;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

use crate::export::{export_native_game_bundle, export_pppak_v2};
use crate::session::{GizmoAxis, GizmoTool, PlayState, StudioSession};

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
    pixel_renderer: PixelRenderer,
    egui_ctx: egui::Context,
    egui_state: egui_winit::State,
    egui_renderer: egui_wgpu::Renderer,
    viewport: ViewportTarget,
    backend_name: String,
}

impl StudioGpu {
    fn ensure_viewport_size(&mut self, w: u32, h: u32) {
        let w = w.clamp(160, 2048);
        let h = h.clamp(120, 1440);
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
            format: wgpu::TextureFormat::Rgba8Unorm,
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
    gpu: Option<StudioGpu>,
    keys: HashSet<KeyCode>,
    just_pressed: BTreeSet<String>,
    active_gizmo_axis: Option<GizmoAxis>,
    desired_vp_size: [u32; 2],
    last_frame: Instant,
    fps_mark: Instant,
    frames: u32,
    fps: f32,
    init_error: Option<String>,
}

impl StudioApp {
    fn new(session: StudioSession) -> Self {
        let now = Instant::now();
        Self {
            session,
            gpu: None,
            keys: HashSet::new(),
            just_pressed: BTreeSet::new(),
            active_gizmo_axis: None,
            desired_vp_size: [960, 540],
            last_frame: now,
            fps_mark: now,
            frames: 0,
            fps: 60.0,
            init_error: None,
        }
    }

    fn init_gpu(&mut self, window: Arc<Window>) -> Result<(), String> {
        let size = window.inner_size();
        let width = size.width.max(640);
        let height = size.height.max(400);

        let instance = wgpu::Instance::default();
        let surface = instance
            .create_surface(Arc::clone(&window))
            .map_err(|e| format!("Failed to create wgpu surface: {e}"))?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        }))
        .or_else(|| {
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                compatible_surface: Some(&surface),
                force_fallback_adapter: true,
            }))
        })
        .ok_or_else(|| "No compatible GPU or software fallback adapter found".to_string())?;

        let info = adapter.get_info();
        let backend_name = format!("{:?} ({})", info.backend, info.name);
        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("pppixel_studio_device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default().using_resolution(adapter.limits()),
                memory_hints: Default::default(),
            },
            None,
        ))
        .map_err(|e| format!("Failed to open GPU device: {e}"))?;

        let caps = surface.get_capabilities(&adapter);
        let surface_format = caps
            .formats
            .iter()
            .copied()
            .find(|fmt| fmt.is_srgb())
            .unwrap_or(caps.formats[0]);
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: surface_format,
            width,
            height,
            present_mode: wgpu::PresentMode::AutoVsync,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);

        let vw = self.session.world.style.camera.virtual_resolution[0].clamp(64, 1920);
        let vh = self.session.world.style.camera.virtual_resolution[1].clamp(64, 1080);
        let pixel_renderer =
            PixelRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm, vw, vh);

        let egui_ctx = egui::Context::default();
        let egui_state = egui_winit::State::new(
            egui_ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            window.theme(),
            None,
        );
        let mut egui_renderer = egui_wgpu::Renderer::new(&device, surface_format, None, 1, false);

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
            format: wgpu::TextureFormat::Rgba8Unorm,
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
            pixel_renderer,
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
            backend_name,
        });
        Ok(())
    }

    fn build_script_input(&mut self) -> ScriptInput {
        let mut mx = 0.0f32;
        let mut mz = 0.0f32;
        if self.keys.contains(&KeyCode::KeyW) || self.keys.contains(&KeyCode::ArrowUp) {
            mz -= 1.0;
        }
        if self.keys.contains(&KeyCode::KeyS) || self.keys.contains(&KeyCode::ArrowDown) {
            mz += 1.0;
        }
        if self.keys.contains(&KeyCode::KeyA) || self.keys.contains(&KeyCode::ArrowLeft) {
            mx -= 1.0;
        }
        if self.keys.contains(&KeyCode::KeyD) || self.keys.contains(&KeyCode::ArrowRight) {
            mx += 1.0;
        }
        let pressed: BTreeSet<String> = self
            .keys
            .iter()
            .filter_map(|k| keycode_name(*k).map(String::from))
            .collect();
        let just_pressed = std::mem::take(&mut self.just_pressed);
        ScriptInput {
            move_x: mx,
            move_z: mz,
            keys_down: pressed,
            keys_just_pressed: just_pressed,
            mouse_x: 0.0,
            mouse_y: 0.0,
        }
    }

    fn render_frame(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last_frame).as_secs_f32().clamp(0.001, 0.05);
        self.last_frame = now;

        self.frames += 1;
        let elapsed = (now - self.fps_mark).as_secs_f32();
        if elapsed >= 0.5 {
            self.fps = self.frames as f32 / elapsed;
            self.frames = 0;
            self.fps_mark = now;
        }

        // 1. Poll live filesystem hot reload (.vox / style.dna.json / .scene.json / .luau / .wgsl)
        self.session.poll_hot_reload();

        // 2. Step deterministic Luau + Physics in Play mode
        if self.session.play_state == PlayState::Playing {
            let input = self.build_script_input();
            self.session.tick_play(dt, &input);
        } else {
            self.just_pressed.clear();
        }

        let Some(gpu) = self.gpu.as_mut() else {
            return;
        };

        // 3. Flush queued WGSL shader hot-reloads straight into PixelRenderer
        self.session
            .flush_wgsl_reloads(&mut gpu.pixel_renderer, &gpu.device);

        // 4. Resize offscreen 3D viewport texture if central pane changed
        gpu.ensure_viewport_size(self.desired_vp_size[0], self.desired_vp_size[1]);

        // 5. Render the exact 6-Pass PixelRenderer into the egui native viewport texture
        gpu.pixel_renderer.render(
            &gpu.device,
            &gpu.queue,
            &gpu.viewport.view,
            gpu.viewport.width,
            gpu.viewport.height,
            &self.session.world,
        );

        let vp_tex_id = gpu.viewport.egui_tex_id;
        let vp_w = gpu.viewport.width;
        let vp_h = gpu.viewport.height;
        let backend_name = gpu.backend_name.clone();
        let fps = self.fps;

        // 6. Build egui Director Console layout
        let raw_input = gpu.egui_state.take_egui_input(&gpu.window);
        let full_output = gpu.egui_ctx.run(raw_input, |ctx| {
            draw_director_ui(
                ctx,
                &mut self.session,
                &mut self.active_gizmo_axis,
                &mut self.desired_vp_size,
                vp_tex_id,
                vp_w,
                vp_h,
                &backend_name,
                fps,
            );
        });
        gpu.egui_state
            .handle_platform_output(&gpu.window, full_output.platform_output);

        // 7. Submit egui render pass to window swapchain
        let frame = match gpu.surface.get_current_texture() {
            Ok(f) => f,
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                gpu.surface.configure(&gpu.device, &gpu.config);
                return;
            }
            Err(_) => return,
        };
        let surface_view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let tris = gpu
            .egui_ctx
            .tessellate(full_output.shapes, full_output.pixels_per_point);
        let screen_descriptor = egui_wgpu::ScreenDescriptor {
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
        gpu.egui_renderer.update_buffers(
            &gpu.device,
            &gpu.queue,
            &mut encoder,
            &tris,
            &screen_descriptor,
        );
        {
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("studio_egui_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &surface_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.05,
                            g: 0.06,
                            b: 0.08,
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
                .render(&mut pass.forget_lifetime(), &tris, &screen_descriptor);
        }
        gpu.queue.submit(Some(encoder.finish()));
        frame.present();
        for id in &full_output.textures_delta.free {
            gpu.egui_renderer.free_texture(id);
        }
    }
}

impl ApplicationHandler for StudioApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title(format!("PPPixel Studio v3 — {}", self.session.title))
            .with_inner_size(LogicalSize::new(1440.0, 860.0));
        match event_loop.create_window(attrs) {
            Ok(window) => {
                let window = Arc::new(window);
                if let Err(err) = self.init_gpu(Arc::clone(&window)) {
                    self.init_error = Some(err);
                    event_loop.exit();
                } else {
                    window.request_redraw();
                }
            }
            Err(err) => {
                self.init_error = Some(format!("Failed to create studio window: {err}"));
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
        let consumed = if let Some(gpu) = self.gpu.as_mut() {
            gpu.egui_state.on_window_event(&gpu.window, &event).consumed
        } else {
            false
        };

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
            WindowEvent::KeyboardInput {
                event: key_ev, ..
            } => {
                if let PhysicalKey::Code(code) = key_ev.physical_key {
                    match key_ev.state {
                        ElementState::Pressed => {
                            if !consumed && self.session.play_state == PlayState::Editing {
                                match code {
                                    KeyCode::KeyW => self.session.gizmo_tool = GizmoTool::Translate,
                                    KeyCode::KeyE => self.session.gizmo_tool = GizmoTool::RotateY,
                                    KeyCode::KeyR => self.session.gizmo_tool = GizmoTool::Scale,
                                    KeyCode::Delete | KeyCode::Backspace => {
                                        self.session.delete_selected()
                                    }
                                    _ => {}
                                }
                            }
                            if self.keys.insert(code) {
                                if let Some(name) = keycode_name(code) {
                                    self.just_pressed.insert(name.to_string());
                                }
                            }
                        }
                        ElementState::Released => {
                            self.keys.remove(&code);
                        }
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                self.render_frame();
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(gpu) = &self.gpu {
            gpu.window.request_redraw();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_director_ui(
    ctx: &egui::Context,
    session: &mut StudioSession,
    active_gizmo_axis: &mut Option<GizmoAxis>,
    desired_vp_size: &mut [u32; 2],
    vp_tex_id: egui::TextureId,
    vp_w: u32,
    vp_h: u32,
    backend_name: &str,
    fps: f32,
) {
    // 1. Top StyleDnaBar & Play/Export Toolbar
    egui::TopBottomPanel::top("director_top_bar").show(ctx, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.strong("PPPixel Studio v3");
            ui.separator();

            match session.play_state {
                PlayState::Editing => {
                    if ui.button("▶ Play").clicked() {
                        if let Err(e) = session.enter_play_mode() {
                            session.last_status = e;
                        }
                    }
                }
                PlayState::Playing | PlayState::Paused => {
                    let pause_label = if session.play_state == PlayState::Playing {
                        "⏸ Pause"
                    } else {
                        "▶ Resume"
                    };
                    if ui.button(pause_label).clicked() {
                        session.toggle_pause();
                    }
                    if ui.button("⏹ Stop & Rollback").clicked() {
                        session.stop_play_mode();
                    }
                }
            }

            ui.separator();
            ui.selectable_value(&mut session.gizmo_tool, GizmoTool::Translate, "Move [W]");
            ui.selectable_value(&mut session.gizmo_tool, GizmoTool::RotateY, "Rotate [E]");
            ui.selectable_value(&mut session.gizmo_tool, GizmoTool::Scale, "Scale [R]");
            ui.checkbox(&mut session.gizmo_snap, "Snap");

            ui.separator();
            ui.label("Style:");
            for preset in ["cozy-pastel", "neon-noir", "dungeon-ember"] {
                if ui.small_button(preset).clicked() {
                    session.apply_style_preset(preset);
                }
            }

            ui.separator();
            ui.label("Night:");
            if ui
                .add(egui::Slider::new(&mut session.world.settings.night, 0.0..=1.0).fixed_decimals(2))
                .changed()
            {
                session.dirty = true;
            }
            if ui
                .checkbox(&mut session.world.style.voxel_gi.enabled, "Voxel GI")
                .changed()
            {
                session.dirty = true;
            }

            egui::ComboBox::from_id_salt("debug_view_combo")
                .selected_text(format!("{:?}", session.world.settings.debug_view))
                .width(84.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut session.world.settings.debug_view, DebugView::Lit, "Lit");
                    ui.selectable_value(
                        &mut session.world.settings.debug_view,
                        DebugView::Normals,
                        "Normals",
                    );
                    ui.selectable_value(
                        &mut session.world.settings.debug_view,
                        DebugView::Depth,
                        "Depth",
                    );
                    ui.selectable_value(
                        &mut session.world.settings.debug_view,
                        DebugView::Albedo,
                        "Albedo",
                    );
                });

            ui.separator();
            let save_label = if session.dirty { "💾 Save*" } else { "💾 Save" };
            if ui.button(save_label).clicked() {
                if let Err(e) = session.save_project() {
                    session.last_status = e;
                }
            }
            if ui.button("📦 Export PPPAK").clicked() {
                let out = session.project_root.join("dist/game.pppak");
                match export_pppak_v2(&session.project_root, &out) {
                    Ok(rep) => {
                        session.last_status = format!(
                            "Exported PPPAK v{} ({} bytes, {} entries) -> {}",
                            rep.version,
                            rep.bytes,
                            rep.entry_count,
                            rep.out_path.display()
                        );
                    }
                    Err(e) => session.last_status = format!("PPPAK export failed: {e}"),
                }
            }
            if ui.button("🚀 Export Native").clicked() {
                let out_dir = session.project_root.join("dist/native_game");
                match export_native_game_bundle(&session.project_root, &out_dir) {
                    Ok(rep) => {
                        session.last_status = format!(
                            "Exported Native Bundle (player_bin={}) -> {}",
                            rep.player_binary_copied,
                            rep.out_dir.display()
                        );
                    }
                    Err(e) => session.last_status = format!("Native export failed: {e}"),
                }
            }
        });
    });

    // 2. Bottom Status & Hot-Reload Bar
    egui::TopBottomPanel::bottom("director_status_bar").show(ctx, |ui| {
        ui.horizontal(|ui| {
            let rev = session.manifest.as_ref().map(|m| m.revision).unwrap_or(0);
            ui.label(format!(
                "{:?} | {:.0} FPS | {}x{} | rev {} | {}",
                session.play_state,
                fps,
                session.world.style.camera.virtual_resolution[0],
                session.world.style.camera.virtual_resolution[1],
                rev,
                backend_name
            ));
            ui.separator();
            ui.label(&session.last_status);
        });
    });

    // 3. Left Panel — SceneHierarchy & VOX Assets
    egui::SidePanel::left("scene_hierarchy")
        .default_width(240.0)
        .show(ctx, |ui| {
            ui.heading("Scene Hierarchy");
            ui.horizontal_wrapped(|ui| {
                if ui.small_button("+ Crate").clicked() {
                    session.spawn_prefab_entity(VoxelPrefab::Crate);
                }
                if ui.small_button("+ Hero").clicked() {
                    session.spawn_prefab_entity(VoxelPrefab::Hero);
                }
                if ui.small_button("+ Light").clicked() {
                    session.spawn_point_light();
                }
                if ui.small_button("Delete").clicked() {
                    session.delete_selected();
                }
            });
            ui.separator();

            egui::ScrollArea::vertical()
                .max_height(340.0)
                .show(ui, |ui| {
                    ui.strong(format!("Entities ({})", session.world.entities.len()));
                    for ent in &session.world.entities {
                        let selected = session.world.selected_entity == Some(ent.id);
                        let badge = if ent.vox_asset.is_some() {
                            "[VOX]"
                        } else {
                            "[PRE]"
                        };
                        if ui
                            .selectable_label(selected, format!("#{} {} {}", ent.id, badge, ent.name))
                            .clicked()
                        {
                            session.world.selected_entity = Some(ent.id);
                            session.world.selected_light = None;
                        }
                    }
                    ui.separator();
                    ui.strong(format!("Point Lights ({})", session.world.lights.len()));
                    for light in &session.world.lights {
                        let selected = session.world.selected_light == Some(light.id);
                        if ui
                            .selectable_label(selected, format!("L#{} {}", light.id, light.name))
                            .clicked()
                        {
                            session.world.selected_light = Some(light.id);
                            session.world.selected_entity = None;
                        }
                    }
                });

            ui.separator();
            ui.strong(format!("VOX Assets ({})", session.available_vox_assets.len()));
            let vox_list = session.available_vox_assets.clone();
            egui::ScrollArea::vertical()
                .id_salt("vox_assets_scroll")
                .show(ui, |ui| {
                    for rel in vox_list {
                        ui.horizontal(|ui| {
                            if ui.small_button("+").clicked() {
                                if let Err(e) = session.spawn_vox_entity(&rel) {
                                    session.last_status = e;
                                }
                            }
                            ui.label(rel);
                        });
                    }
                });
        });

    // 4. Right Panel — Inspector & Style DNA Live Controls
    egui::SidePanel::right("director_inspector")
        .default_width(280.0)
        .show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.heading("Inspector");
                if let Some(eid) = session.world.selected_entity {
                    if let Some(ent) = session.world.entities.iter_mut().find(|e| e.id == eid) {
                        ui.label(format!("Entity #{eid}"));
                        if ui.text_edit_singleline(&mut ent.name).changed() {
                            session.dirty = true;
                        }
                        ui.horizontal(|ui| {
                            ui.label("Pos:");
                            let cx = ui
                                .add(egui::DragValue::new(&mut ent.pos[0]).speed(0.05).prefix("X:"))
                                .changed();
                            let cy = ui
                                .add(egui::DragValue::new(&mut ent.pos[1]).speed(0.05).prefix("Y:"))
                                .changed();
                            let cz = ui
                                .add(egui::DragValue::new(&mut ent.pos[2]).speed(0.05).prefix("Z:"))
                                .changed();
                            if cx || cy || cz {
                                session.dirty = true;
                            }
                        });
                        if ui
                            .add(egui::Slider::new(&mut ent.yaw_deg, 0.0..=360.0).text("Yaw°"))
                            .changed()
                        {
                            session.dirty = true;
                        }
                        if ui
                            .add(egui::Slider::new(&mut ent.scale, 0.2..=4.0).text("Scale"))
                            .changed()
                        {
                            session.dirty = true;
                        }
                        if ui
                            .add(egui::Slider::new(&mut ent.emissive, 0.0..=2.0).text("Emissive"))
                            .changed()
                        {
                            session.dirty = true;
                        }
                        if ui.color_edit_button_rgb(&mut ent.color).changed() {
                            session.dirty = true;
                        }
                        ui.horizontal(|ui| {
                            if ui.checkbox(&mut ent.active, "Active").changed() {
                                session.dirty = true;
                            }
                            if ui.checkbox(&mut ent.solid, "Solid").changed() {
                                session.dirty = true;
                            }
                        });
                        if let Some(ref vox_path) = ent.vox_asset {
                            ui.label(format!("VOX: {vox_path}"));
                        }
                    }
                } else if let Some(lid) = session.world.selected_light {
                    if let Some(light) = session.world.lights.iter_mut().find(|l| l.id == lid) {
                        ui.label(format!("PointLight #{lid}"));
                        if ui.text_edit_singleline(&mut light.name).changed() {
                            session.dirty = true;
                        }
                        ui.horizontal(|ui| {
                            let cx = ui
                                .add(egui::DragValue::new(&mut light.pos[0]).speed(0.05).prefix("X:"))
                                .changed();
                            let cy = ui
                                .add(egui::DragValue::new(&mut light.pos[1]).speed(0.05).prefix("Y:"))
                                .changed();
                            let cz = ui
                                .add(egui::DragValue::new(&mut light.pos[2]).speed(0.05).prefix("Z:"))
                                .changed();
                            if cx || cy || cz {
                                session.dirty = true;
                            }
                        });
                        if ui
                            .add(egui::Slider::new(&mut light.radius, 0.5..=20.0).text("Radius"))
                            .changed()
                        {
                            session.dirty = true;
                        }
                        if ui
                            .add(egui::Slider::new(&mut light.intensity, 0.0..=5.0).text("Intensity"))
                            .changed()
                        {
                            session.dirty = true;
                        }
                        if ui.color_edit_button_rgb(&mut light.color).changed() {
                            session.dirty = true;
                        }
                    }
                } else {
                    ui.label("Select an entity or light in Scene Hierarchy or Viewport.");
                }

                ui.separator();
                egui::CollapsingHeader::new("Style DNA Live Tuning")
                    .default_open(true)
                    .show(ui, |ui| {
                        if ui
                            .add(
                                egui::Slider::new(
                                    &mut session.world.style.scale.vox_per_meter,
                                    4.0..=64.0,
                                )
                                .text("Vox/m"),
                            )
                            .changed()
                        {
                            session.dirty = true;
                        }
                        if ui
                            .add(
                                egui::Slider::new(
                                    &mut session.world.style.voxel_gi.gi_intensity,
                                    0.0..=2.0,
                                )
                                .text("GI Intensity"),
                            )
                            .changed()
                        {
                            session.dirty = true;
                        }
                        if ui
                            .add(
                                egui::Slider::new(
                                    &mut session.world.style.voxel_gi.emissive_boost,
                                    0.0..=4.0,
                                )
                                .text("GI Emissive"),
                            )
                            .changed()
                        {
                            session.dirty = true;
                        }
                        if ui
                            .add(
                                egui::Slider::new(
                                    &mut session.world.style.pixel_compression.dither_strength,
                                    0.0..=1.0,
                                )
                                .text("Dither"),
                            )
                            .changed()
                        {
                            session.dirty = true;
                        }
                        if ui
                            .add(
                                egui::Slider::new(
                                    &mut session.world.style.pixel_compression.silhouette_outline_px,
                                    0..=2,
                                )
                                .text("Outline px"),
                            )
                            .changed()
                        {
                            session.dirty = true;
                        }
                        if ui
                            .add(
                                egui::Slider::new(
                                    &mut session.world.settings.sun_azimuth_deg,
                                    0.0..=360.0,
                                )
                                .text("Sun Azim°"),
                            )
                            .changed()
                        {
                            session.dirty = true;
                        }
                        if ui
                            .add(
                                egui::Slider::new(
                                    &mut session.world.settings.sun_elevation_deg,
                                    10.0..=88.0,
                                )
                                .text("Sun Elev°"),
                            )
                            .changed()
                        {
                            session.dirty = true;
                        }
                    });

                if !session.reload_log.is_empty() {
                    ui.separator();
                    egui::CollapsingHeader::new(format!(
                        "Hot Reload Log ({})",
                        session.reload_log.len()
                    ))
                    .default_open(false)
                    .show(ui, |ui| {
                        for rec in session.reload_log.iter().rev().take(8) {
                            let color = if rec.ok {
                                Color32::LIGHT_GREEN
                            } else {
                                Color32::LIGHT_RED
                            };
                            ui.colored_label(
                                color,
                                format!("[{:.1}ms] {} {}", rec.elapsed_ms, rec.rel_path, rec.message),
                            );
                        }
                    });
                }
            });
        });

    // 5. Central 3D Viewport + Interactive 3D Transform Gizmo
    egui::CentralPanel::default().show(ctx, |ui| {
        let avail = ui.available_size();
        let target_w = (avail.x.max(160.0) * ctx.pixels_per_point()).round() as u32;
        let target_h = (avail.y.max(120.0) * ctx.pixels_per_point()).round() as u32;
        *desired_vp_size = [target_w.clamp(160, 2048), target_h.clamp(120, 1440)];

        let (rect, response) = ui.allocate_exact_size(avail, Sense::click_and_drag());
        ui.painter().image(
            vp_tex_id,
            rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );

        // Camera orbit (right-drag), pan (middle-drag), and zoom (scroll)
        if response.hovered() {
            let scroll_y = ctx.input(|i| i.raw_scroll_delta.y);
            if scroll_y.abs() > 0.1 {
                session.world.camera.zoom =
                    (session.world.camera.zoom * (1.0 + scroll_y * 0.0015)).clamp(0.35, 3.5);
            }
        }
        if response.dragged_by(egui::PointerButton::Secondary) {
            let d = response.drag_delta();
            session.world.camera.yaw_deg =
                (session.world.camera.yaw_deg - d.x * 0.45).rem_euclid(360.0);
            session.world.camera.elevation_deg =
                (session.world.camera.elevation_deg + d.y * 0.35).clamp(12.0, 86.0);
        }
        if response.dragged_by(egui::PointerButton::Middle) {
            let d = response.drag_delta();
            let yaw = session.world.camera.yaw_deg.to_radians();
            let pan_speed = 0.015 / session.world.camera.zoom.max(0.35);
            let right = [yaw.cos(), -yaw.sin()];
            let fwd = [-yaw.sin(), -yaw.cos()];
            session.world.camera.target[0] -= (d.x * right[0] - d.y * fwd[0]) * pan_speed;
            session.world.camera.target[1] -= (d.x * right[1] - d.y * fwd[1]) * pan_speed;
        }

        // Draw & interact with 3D Transform Gizmo over selected entity
        let mut gizmo_consumed_click = false;
        if session.play_state == PlayState::Editing {
            if let Some(eid) = session.world.selected_entity {
                if let Some(ent_pos) = session
                    .world
                    .entities
                    .iter()
                    .find(|e| e.id == eid)
                    .map(|e| [e.pos[0], e.pos[1] + 0.5, e.pos[2]])
                {
                    gizmo_consumed_click = draw_and_handle_gizmo(
                        ui,
                        rect,
                        &response,
                        session,
                        active_gizmo_axis,
                        eid,
                        ent_pos,
                        vp_w,
                        vp_h,
                    );
                }
            }

            // Click-to-pick entity in viewport
            if !gizmo_consumed_click && response.clicked_by(egui::PointerButton::Primary) {
                if let Some(pos) = response.interact_pointer_pos() {
                    let u = (pos.x - rect.left()) / rect.width().max(1.0);
                    let v = (pos.y - rect.top()) / rect.height().max(1.0);
                    session.world.selected_entity = session.pick_entity_at_uv(u, v, vp_w, vp_h);
                    if session.world.selected_entity.is_some() {
                        session.world.selected_light = None;
                    }
                }
            }
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn draw_and_handle_gizmo(
    ui: &egui::Ui,
    rect: Rect,
    response: &egui::Response,
    session: &mut StudioSession,
    active_axis: &mut Option<GizmoAxis>,
    entity_id: u32,
    anchor_world: [f32; 3],
    vp_w: u32,
    vp_h: u32,
) -> bool {
    let to_screen = |wpos: [f32; 3]| -> Option<Pos2> {
        let [u, v] = session.project_world_to_uv(wpos, vp_w, vp_h)?;
        Some(Pos2::new(
            rect.left() + u * rect.width(),
            rect.top() + v * rect.height(),
        ))
    };
    let Some(origin) = to_screen(anchor_world) else {
        return false;
    };
    let painter = ui.painter_at(rect);

    let axis_len = 1.15f32;
    let x_end = to_screen([anchor_world[0] + axis_len, anchor_world[1], anchor_world[2]])
        .unwrap_or(origin + Vec2::new(48.0, 0.0));
    let y_end = to_screen([anchor_world[0], anchor_world[1] + axis_len, anchor_world[2]])
        .unwrap_or(origin + Vec2::new(0.0, -48.0));
    let z_end = to_screen([anchor_world[0], anchor_world[1], anchor_world[2] + axis_len])
        .unwrap_or(origin + Vec2::new(-34.0, 28.0));

    match session.gizmo_tool {
        GizmoTool::Translate => {
            painter.line_segment([origin, x_end], Stroke::new(2.5_f32, Color32::from_rgb(235, 78, 78)));
            painter.circle_filled(x_end, 5.5, Color32::from_rgb(235, 78, 78));
            painter.line_segment([origin, y_end], Stroke::new(2.5_f32, Color32::from_rgb(86, 224, 112)));
            painter.circle_filled(y_end, 5.5, Color32::from_rgb(86, 224, 112));
            painter.line_segment([origin, z_end], Stroke::new(2.5_f32, Color32::from_rgb(86, 156, 248)));
            painter.circle_filled(z_end, 5.5, Color32::from_rgb(86, 156, 248));
            painter.circle_filled(origin, 5.0, Color32::from_rgb(245, 220, 96));
        }
        GizmoTool::RotateY => {
            painter.circle_stroke(origin, 42.0, Stroke::new(2.5_f32, Color32::from_rgb(248, 210, 84)));
            painter.circle_filled(origin, 4.5, Color32::from_rgb(248, 210, 84));
        }
        GizmoTool::Scale => {
            painter.rect_stroke(
                Rect::from_center_size(origin, Vec2::splat(32.0)),
                2.0,
                Stroke::new(2.2_f32, Color32::from_rgb(94, 228, 245)),
                egui::StrokeKind::Middle,
            );
            painter.circle_filled(origin, 5.0, Color32::from_rgb(94, 228, 245));
        }
    }

    if response.drag_started_by(egui::PointerButton::Primary) {
        if let Some(p) = response.interact_pointer_pos() {
            *active_axis = match session.gizmo_tool {
                GizmoTool::Translate => {
                    if p.distance(x_end) < 16.0 {
                        Some(GizmoAxis::X)
                    } else if p.distance(y_end) < 16.0 {
                        Some(GizmoAxis::Y)
                    } else if p.distance(z_end) < 16.0 {
                        Some(GizmoAxis::Z)
                    } else if p.distance(origin) < 16.0 {
                        Some(GizmoAxis::XZ)
                    } else {
                        None
                    }
                }
                GizmoTool::RotateY => (p.distance(origin) < 52.0).then_some(GizmoAxis::Y),
                GizmoTool::Scale => (p.distance(origin) < 32.0).then_some(GizmoAxis::XZ),
            };
        }
    }

    let mut consumed = false;
    if response.dragged_by(egui::PointerButton::Primary) {
        if let Some(axis) = *active_axis {
            consumed = true;
            let d = response.drag_delta();
            let scale_world = 0.014 / session.world.camera.zoom.max(0.35);
            let world_delta = match axis {
                GizmoAxis::X => {
                    let dir = (x_end - origin).normalized();
                    Vec3::new((d.x * dir.x + d.y * dir.y) * scale_world, 0.0, 0.0)
                }
                GizmoAxis::Y => {
                    let dir = (y_end - origin).normalized();
                    Vec3::new(0.0, (d.x * dir.x + d.y * dir.y) * scale_world, 0.0)
                }
                GizmoAxis::Z => {
                    let dir = (z_end - origin).normalized();
                    Vec3::new(0.0, 0.0, (d.x * dir.x + d.y * dir.y) * scale_world)
                }
                GizmoAxis::XZ => {
                    let yaw = session.world.camera.yaw_deg.to_radians();
                    let right = [yaw.cos(), -yaw.sin()];
                    let fwd = [-yaw.sin(), -yaw.cos()];
                    Vec3::new(
                        (d.x * right[0] - d.y * fwd[0]) * scale_world,
                        0.0,
                        (d.x * right[1] - d.y * fwd[1]) * scale_world,
                    )
                }
            };
            session.apply_gizmo_drag(entity_id, axis, world_delta, [d.x, d.y]);
        }
    }
    if response.drag_stopped() {
        *active_axis = None;
    }
    consumed
}

fn keycode_name(code: KeyCode) -> Option<&'static str> {
    match code {
        KeyCode::KeyW => Some("w"),
        KeyCode::KeyA => Some("a"),
        KeyCode::KeyS => Some("s"),
        KeyCode::KeyD => Some("d"),
        KeyCode::KeyE => Some("e"),
        KeyCode::KeyF => Some("f"),
        KeyCode::Space => Some("space"),
        KeyCode::Enter => Some("enter"),
        KeyCode::ArrowUp => Some("up"),
        KeyCode::ArrowDown => Some("down"),
        KeyCode::ArrowLeft => Some("left"),
        KeyCode::ArrowRight => Some("right"),
        _ => None,
    }
}

/// Launches the native `egui` + `wgpu` Director Console window.
pub fn run_studio_window(
    source_path: Option<PathBuf>,
    scene_override: Option<String>,
) -> Result<(), String> {
    let session = match source_path {
        Some(path) => StudioSession::open(&path, scene_override.as_deref())?,
        None => StudioSession::new_template("arpg"),
    };
    let event_loop = EventLoop::new().map_err(|e| format!("Failed to create event loop: {e}"))?;
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = StudioApp::new(session);
    event_loop
        .run_app(&mut app)
        .map_err(|e| format!("Studio event loop failed: {e}"))?;
    if let Some(err) = app.init_error {
        return Err(err);
    }
    Ok(())
}
