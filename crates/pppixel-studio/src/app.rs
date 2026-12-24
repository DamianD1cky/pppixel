use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use pppixel_gfx::PixelRenderer;
use pppixel_script::ScriptInput;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, Modifiers, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
#[cfg(target_os = "macos")]
use winit::platform::macos::WindowAttributesExtMacOS;
use winit::window::{Window, WindowId};

use crate::export::{export_native_game_bundle, export_pppak_v2};
use crate::hot_reload::HotReloadKind;
use crate::session::{GizmoTool, PlayState, ReloadRecord, StudioSession};
use crate::ui::draw_director_ui;
use crate::ui::state::{LeftTab, RenameTarget, ToastAction, ToastKind, UiAction, UiState};
use crate::ui::theme::install_fonts_and_theme;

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
    ui_state: UiState,
    gpu: Option<StudioGpu>,
    keys: HashSet<KeyCode>,
    just_pressed: BTreeSet<String>,
    modifiers: Modifiers,
    desired_vp_size: [u32; 2],
    last_frame: Instant,
    fps_mark: Instant,
    frames: u32,
    fps: f32,
    needs_redraw: bool,
    init_error: Option<String>,
}

impl StudioApp {
    fn new(session: StudioSession, launched_without_path: bool) -> Self {
        let now = Instant::now();
        Self {
            session,
            ui_state: UiState::new(launched_without_path),
            gpu: None,
            keys: HashSet::new(),
            just_pressed: BTreeSet::new(),
            modifiers: Modifiers::default(),
            desired_vp_size: [960, 540],
            last_frame: now,
            fps_mark: now,
            frames: 0,
            fps: 60.0,
            needs_redraw: true,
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
        install_fonts_and_theme(&egui_ctx);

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

    fn update_window_title(&self) {
        if let Some(gpu) = &self.gpu {
            let dirty = if self.session.dirty { " *" } else { "" };
            gpu.window
                .set_title(&format!("PPPixel Studio — {}{dirty}", self.session.title));
        }
    }

    fn notify_reload_records(&mut self, records: Vec<ReloadRecord>) {
        for rec in records {
            if !rec.ok {
                self.ui_state.push_toast(
                    ToastKind::Error,
                    format!("热重载失败: {}", rec.rel_path),
                    rec.message,
                    None,
                );
                continue;
            }
            if rec.kind == HotReloadKind::Wgsl && rec.message.contains("queued") {
                continue;
            }
            let focus_action = if rec.kind == HotReloadKind::Vox {
                self.session
                    .world
                    .entities
                    .iter()
                    .find(|e| e.vox_asset.as_deref() == Some(rec.rel_path.as_str()))
                    .map(|e| ("定位".to_string(), ToastAction::FocusEntity(e.id)))
            } else {
                None
            };
            let kind_label = match rec.kind {
                HotReloadKind::Vox => "VOX 体素热更新",
                HotReloadKind::StyleDna => "Style DNA 热更新",
                HotReloadKind::Scene => "场景热更新",
                HotReloadKind::Luau => "Luau 脚本热更新",
                HotReloadKind::Wgsl => "WGSL 着色器热更新",
            };
            self.ui_state.push_toast(
                ToastKind::HotReload,
                format!("{kind_label} ({:.1}ms)", rec.elapsed_ms),
                rec.rel_path,
                focus_action,
            );
        }
    }

    fn process_pending_actions(&mut self) {
        let actions = std::mem::take(&mut self.ui_state.pending_actions);
        if actions.is_empty() {
            return;
        }
        self.needs_redraw = true;
        for action in actions {
            match action {
                UiAction::OpenProjectDialog => {
                    if let Some(dir) = rfd::FileDialog::new()
                        .set_title("选择 PPPixel 工程目录 (含 project.pppixel.json)")
                        .pick_folder()
                    {
                        match StudioSession::open(&dir, None) {
                            Ok(new_session) => {
                                let title = new_session.title.clone();
                                self.session = new_session;
                                self.ui_state.show_welcome = false;
                                self.ui_state.camera_anim = None;
                                self.update_window_title();
                                self.ui_state.push_toast(
                                    ToastKind::Success,
                                    format!("已打开工程: {title}"),
                                    "Live Sync 磁盘热重载已激活",
                                    None,
                                );
                            }
                            Err(err) => {
                                self.ui_state.push_toast(
                                    ToastKind::Error,
                                    "打开工程失败",
                                    err,
                                    None,
                                );
                            }
                        }
                    }
                }
                UiAction::OpenSceneFileDialog => {
                    if let Some(file) = rfd::FileDialog::new()
                        .set_title("选择场景或归档文件")
                        .add_filter("PPPixel Scene / Bundle", &["json", "pppak"])
                        .pick_file()
                    {
                        match StudioSession::open(&file, None) {
                            Ok(new_session) => {
                                let title = new_session.title.clone();
                                self.session = new_session;
                                self.ui_state.show_welcome = false;
                                self.update_window_title();
                                self.ui_state.push_toast(
                                    ToastKind::Success,
                                    format!("已加载: {title}"),
                                    file.display().to_string(),
                                    None,
                                );
                            }
                            Err(err) => {
                                self.ui_state.push_toast(
                                    ToastKind::Error,
                                    "加载文件失败",
                                    err,
                                    None,
                                );
                            }
                        }
                    }
                }
                UiAction::NewProjectDialog {
                    name,
                    template,
                    style,
                } => {
                    if let Some(parent_dir) = rfd::FileDialog::new()
                        .set_title("选择新工程所在的父目录")
                        .pick_folder()
                    {
                        let folder_name = sanitize_folder_name(&name);
                        let target_dir = parent_dir.join(&folder_name);
                        match StudioSession::create_project_on_disk(
                            &target_dir,
                            &name,
                            &template,
                            &style,
                        ) {
                            Ok(new_session) => {
                                self.session = new_session;
                                self.ui_state.show_welcome = false;
                                self.update_window_title();
                                self.ui_state.push_toast(
                                    ToastKind::Success,
                                    format!("已创建工程: {folder_name}"),
                                    "已开启 Live Sync，现在可以直接连接 AI Agent 协同造物",
                                    Some((
                                        "打开目录".to_string(),
                                        ToastAction::RevealPath(target_dir),
                                    )),
                                );
                            }
                            Err(err) => {
                                self.ui_state.push_toast(
                                    ToastKind::Error,
                                    "创建工程失败",
                                    err,
                                    None,
                                );
                            }
                        }
                    }
                }
                UiAction::SwitchTemplate(tpl) => {
                    self.session = StudioSession::new_template(&tpl);
                    self.ui_state.camera_anim = None;
                    self.update_window_title();
                    self.ui_state.push_toast(
                        ToastKind::Info,
                        format!("已切换示例模板: {tpl}"),
                        "点击顶栏「▶ 试玩」即可实时体验",
                        None,
                    );
                }
                UiAction::SaveProject => {
                    if self.session.is_template_session {
                        self.ui_state.show_new_project_modal = true;
                        self.ui_state.push_toast(
                            ToastKind::Warning,
                            "当前为内置内存模板",
                            "请先新建本地工程目录以便保存与热重载",
                            None,
                        );
                    } else {
                        match self.session.save_project() {
                            Ok(rev) => {
                                self.update_window_title();
                                self.ui_state.push_toast(
                                    ToastKind::Success,
                                    format!("保存成功 (rev {rev})"),
                                    "已原子写入场景与 Style DNA",
                                    None,
                                );
                            }
                            Err(err) => {
                                self.ui_state.push_toast(
                                    ToastKind::Error,
                                    "保存失败",
                                    err,
                                    None,
                                );
                            }
                        }
                    }
                }
                UiAction::ExportPppak { choose_path } => {
                    let out_path = if choose_path {
                        rfd::FileDialog::new()
                            .set_title("导出 PPPAK v2 归档")
                            .set_file_name("game.pppak")
                            .add_filter("PPPixel Bundle", &["pppak"])
                            .save_file()
                    } else {
                        Some(self.session.project_root.join("dist/game.pppak"))
                    };
                    if let Some(out) = out_path {
                        match export_pppak_v2(&self.session.project_root, &out) {
                            Ok(rep) => {
                                let kb = rep.bytes as f64 / 1024.0;
                                let summary = format!(
                                    "已导出 PPPAK v{} ({kb:.1} KB, {} 个条目) -> {}",
                                    rep.version,
                                    rep.entry_count,
                                    rep.out_path.display()
                                );
                                self.session.last_status = summary.clone();
                                self.ui_state.last_export_summary = Some(summary);
                                self.ui_state.last_export_path = Some(rep.out_path.clone());
                                self.ui_state.push_toast(
                                    ToastKind::Success,
                                    "PPPAK v2 导出完成",
                                    format!("{kb:.1} KB · {} 个资源条目", rep.entry_count),
                                    Some((
                                        "在文件夹显示".to_string(),
                                        ToastAction::RevealPath(rep.out_path),
                                    )),
                                );
                            }
                            Err(err) => {
                                self.ui_state.push_toast(
                                    ToastKind::Error,
                                    "PPPAK 导出失败",
                                    err,
                                    None,
                                );
                            }
                        }
                    }
                }
                UiAction::ExportNative { choose_path } => {
                    let out_dir = if choose_path {
                        rfd::FileDialog::new()
                            .set_title("选择独立原生游戏包输出目录")
                            .pick_folder()
                    } else {
                        Some(self.session.project_root.join("dist/native_game"))
                    };
                    if let Some(dir) = out_dir {
                        match export_native_game_bundle(&self.session.project_root, &dir) {
                            Ok(rep) => {
                                let summary = format!(
                                    "独立原生游戏包导出完成 (含播放器: {}) -> {}",
                                    if rep.player_binary_copied {
                                        "是"
                                    } else {
                                        "仅归档"
                                    },
                                    rep.out_dir.display()
                                );
                                self.session.last_status = summary.clone();
                                self.ui_state.last_export_summary = Some(summary);
                                self.ui_state.last_export_path = Some(rep.out_dir.clone());
                                self.ui_state.push_toast(
                                    ToastKind::Success,
                                    "原生桌面游戏包已就绪",
                                    rep.out_dir.display().to_string(),
                                    Some((
                                        "打开目录".to_string(),
                                        ToastAction::RevealPath(rep.out_dir),
                                    )),
                                );
                            }
                            Err(err) => {
                                self.ui_state.push_toast(
                                    ToastKind::Error,
                                    "原生游戏包导出失败",
                                    err,
                                    None,
                                );
                            }
                        }
                    }
                }
                UiAction::RevealInFileManager(path) => {
                    reveal_in_file_manager(&path);
                }
                UiAction::FocusSelected => {
                    if let Some(pos) = self.session.selected_world_pos() {
                        let cam = &self.session.world.camera;
                        self.ui_state.animate_camera_to(
                            &self.session.world,
                            [pos[0], pos[2]],
                            cam.yaw_deg,
                            cam.elevation_deg,
                            cam.zoom.max(1.15),
                        );
                    }
                }
                UiAction::FocusEntity(eid) => {
                    self.session.world.selected_entity = Some(eid);
                    self.session.world.selected_light = None;
                    if let Some(ent) = self.session.world.entities.iter().find(|e| e.id == eid) {
                        let pos = ent.pos;
                        let cam = &self.session.world.camera;
                        self.ui_state.animate_camera_to(
                            &self.session.world,
                            [pos[0], pos[2]],
                            cam.yaw_deg,
                            cam.elevation_deg,
                            cam.zoom.max(1.15),
                        );
                    }
                }
                UiAction::FocusLight(lid) => {
                    self.session.world.selected_light = Some(lid);
                    self.session.world.selected_entity = None;
                    if let Some(light) = self.session.world.lights.iter().find(|l| l.id == lid) {
                        let pos = light.pos;
                        let cam = &self.session.world.camera;
                        self.ui_state.animate_camera_to(
                            &self.session.world,
                            [pos[0], pos[2]],
                            cam.yaw_deg,
                            cam.elevation_deg,
                            cam.zoom.max(1.15),
                        );
                    }
                }
                UiAction::ResetCamera => {
                    let target = self
                        .session
                        .world
                        .entities
                        .first()
                        .map(|e| [e.pos[0], e.pos[2]])
                        .unwrap_or([10.0, 10.0]);
                    self.ui_state
                        .animate_camera_to(&self.session.world, target, 0.0, 46.0, 1.0);
                }
                UiAction::SetCameraPreset { yaw, elev } => {
                    let cam = &self.session.world.camera;
                    self.ui_state.animate_camera_to(
                        &self.session.world,
                        cam.target,
                        yaw,
                        elev,
                        cam.zoom,
                    );
                }
                UiAction::Undo => {
                    if let Some(label) = self.session.undo() {
                        self.ui_state
                            .push_toast(ToastKind::Info, "已撤销", label, None);
                    }
                }
                UiAction::Redo => {
                    if let Some(label) = self.session.redo() {
                        self.ui_state
                            .push_toast(ToastKind::Info, "已重做", label, None);
                    }
                }
                UiAction::DuplicateSelected => {
                    if let Some(new_id) = self.session.duplicate_selected() {
                        self.ui_state.push_toast(
                            ToastKind::Info,
                            "已复制对象",
                            format!("新对象 #{new_id} 已偏移放置并选中"),
                            None,
                        );
                    }
                }
                UiAction::DeleteSelected => {
                    self.session.delete_selected();
                }
                UiAction::TogglePlay => match self.session.play_state {
                    PlayState::Editing => {
                        if let Err(err) = self.session.enter_play_mode() {
                            self.ui_state.push_toast(
                                ToastKind::Error,
                                "启动试玩失败",
                                err,
                                None,
                            );
                        }
                    }
                    PlayState::Playing | PlayState::Paused => {
                        self.session.toggle_pause();
                    }
                },
                UiAction::StopPlay => {
                    self.session.stop_play_mode();
                    self.ui_state.push_toast(
                        ToastKind::Info,
                        "已退出试玩并无损回滚",
                        "场景状态已恢复至试玩前快照",
                        None,
                    );
                }
                UiAction::StepPlayOnce => {
                    if self.session.play_state == PlayState::Paused {
                        let input = self.build_script_input();
                        if let Err(err) = self.session.step_play_fixed(&input) {
                            self.ui_state.push_toast(
                                ToastKind::Error,
                                "单步仿真出错",
                                err,
                                None,
                            );
                        }
                    }
                }
                UiAction::ApplyStylePreset(preset) => {
                    self.session.apply_style_preset(&preset);
                    self.ui_state.push_toast(
                        ToastKind::Success,
                        format!("已切换风格: {preset}"),
                        "OKLab 色板查找表已 1 帧实时重编译",
                        None,
                    );
                }
                UiAction::CopyToClipboard { text, toast_title } => {
                    if let Some(gpu) = &self.gpu {
                        gpu.egui_ctx.copy_text(text);
                    }
                    self.ui_state.push_toast(
                        ToastKind::Success,
                        toast_title,
                        "已写入系统剪贴板，可直接粘贴到 AI Coding Agent",
                        None,
                    );
                }
                UiAction::StartWindowDrag => {
                    if let Some(gpu) = &self.gpu {
                        let _ = gpu.window.drag_window();
                    }
                }
            }
        }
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

        // 1. Poll live filesystem hot reload & show AI Sync Toasts
        let reloaded = self.session.poll_hot_reload();
        if !reloaded.is_empty() {
            self.notify_reload_records(reloaded);
        }
        self.session.prune_expired_highlights();
        self.ui_state.prune_toasts();

        // 2. Smooth camera easing animation (ViewCube / Focus / Reset)
        self.ui_state.step_camera_anim(&mut self.session.world, dt);

        // 3. Step deterministic Luau + Physics in Play mode
        if self.session.play_state == PlayState::Playing {
            let input = self.build_script_input();
            self.session.tick_play(dt, &input);
        } else {
            self.just_pressed.clear();
        }

        let wgsl_records = if let Some(gpu) = self.gpu.as_mut() {
            self.session
                .flush_wgsl_reloads(&mut gpu.pixel_renderer, &gpu.device)
        } else {
            return;
        };
        if !wgsl_records.is_empty() {
            self.notify_reload_records(wgsl_records);
        }

        let Some(gpu) = self.gpu.as_mut() else {
            return;
        };

        let vp_tex_id = gpu.viewport.egui_tex_id;
        let vp_w = gpu.viewport.width;
        let vp_h = gpu.viewport.height;
        let backend_name = gpu.backend_name.clone();
        let fps = self.fps;

        // 4. Build egui Director Console layout & process gizmo/camera/inspector edits first
        let raw_input = gpu.egui_state.take_egui_input(&gpu.window);
        let full_output = gpu.egui_ctx.run(raw_input, |ctx| {
            draw_director_ui(
                ctx,
                &mut self.session,
                &mut self.ui_state,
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

        // 5. Resize offscreen 3D viewport texture to exact same-frame size and render 6-Pass
        // PixelRenderer using the already-updated world so 3D entities and Gizmo have 0-frame lag.
        gpu.ensure_viewport_size(self.desired_vp_size[0], self.desired_vp_size[1]);
        gpu.pixel_renderer.render(
            &gpu.device,
            &gpu.queue,
            &gpu.viewport.view,
            gpu.viewport.width,
            gpu.viewport.height,
            &self.session.world,
        );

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
                            r: 0.04,
                            g: 0.047,
                            b: 0.063,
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

        self.needs_redraw = false;
        // 8. Execute deferred UI actions (file dialogs, exports, camera animations, undo/redo)
        self.process_pending_actions();
    }
}

impl ApplicationHandler for StudioApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }
        #[allow(unused_mut)]
        let mut attrs = Window::default_attributes()
            .with_title(format!("PPPixel Studio — {}", self.session.title))
            .with_inner_size(LogicalSize::new(1500.0, 880.0))
            .with_min_inner_size(LogicalSize::new(960.0, 600.0));

        #[cfg(target_os = "macos")]
        {
            attrs = attrs
                .with_titlebar_transparent(true)
                .with_fullsize_content_view(true)
                .with_title_hidden(true);
        }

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
        let (consumed, wants_keyboard) = if let Some(gpu) = self.gpu.as_mut() {
            let resp = gpu.egui_state.on_window_event(&gpu.window, &event);
            if resp.repaint {
                self.needs_redraw = true;
            }
            (resp.consumed, gpu.egui_ctx.wants_keyboard_input())
        } else {
            (false, false)
        };

        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::ModifiersChanged(mods) => {
                self.modifiers = mods;
            }
            WindowEvent::Resized(new_size) => {
                if let Some(gpu) = self.gpu.as_mut() {
                    if new_size.width > 0 && new_size.height > 0 {
                        gpu.config.width = new_size.width;
                        gpu.config.height = new_size.height;
                        gpu.surface.configure(&gpu.device, &gpu.config);
                        self.needs_redraw = true;
                    }
                }
            }
            WindowEvent::CursorMoved { .. }
            | WindowEvent::MouseInput { .. }
            | WindowEvent::MouseWheel { .. } => {
                self.needs_redraw = true;
            }
            WindowEvent::KeyboardInput {
                event: key_ev, ..
            } => {
                self.needs_redraw = true;
                if let PhysicalKey::Code(code) = key_ev.physical_key {
                    let mod_state = self.modifiers.state();
                    let primary_mod = if cfg!(target_os = "macos") {
                        mod_state.super_key()
                    } else {
                        mod_state.control_key()
                    };
                    match key_ev.state {
                        ElementState::Pressed => {
                            // Global Cmd/Ctrl shortcuts
                            if primary_mod {
                                match code {
                                    KeyCode::KeyK => {
                                        self.ui_state.show_cmd_palette =
                                            !self.ui_state.show_cmd_palette;
                                        if self.ui_state.show_cmd_palette {
                                            self.ui_state.cmd_focus_input = true;
                                            self.ui_state.cmd_query.clear();
                                            self.ui_state.cmd_selected_idx = 0;
                                        }
                                        return;
                                    }
                                    KeyCode::KeyS => {
                                        self.ui_state.queue(UiAction::SaveProject);
                                        return;
                                    }
                                    KeyCode::KeyO => {
                                        self.ui_state.queue(UiAction::OpenProjectDialog);
                                        return;
                                    }
                                    KeyCode::KeyZ => {
                                        if mod_state.shift_key() {
                                            self.ui_state.queue(UiAction::Redo);
                                        } else {
                                            self.ui_state.queue(UiAction::Undo);
                                        }
                                        return;
                                    }
                                    KeyCode::KeyY => {
                                        self.ui_state.queue(UiAction::Redo);
                                        return;
                                    }
                                    KeyCode::KeyD if !wants_keyboard => {
                                        self.ui_state.queue(UiAction::DuplicateSelected);
                                        return;
                                    }
                                    _ => {}
                                }
                            }

                            if code == KeyCode::Escape {
                                if self.ui_state.rename_target.is_some() {
                                    self.ui_state.rename_target = None;
                                } else if self.ui_state.show_cmd_palette {
                                    self.ui_state.show_cmd_palette = false;
                                } else if self.ui_state.show_welcome {
                                    self.ui_state.show_welcome = false;
                                } else if self.ui_state.show_agent_modal {
                                    self.ui_state.show_agent_modal = false;
                                } else if self.ui_state.show_export_modal {
                                    self.ui_state.show_export_modal = false;
                                } else if self.ui_state.show_new_project_modal {
                                    self.ui_state.show_new_project_modal = false;
                                } else if self.session.play_state != PlayState::Editing {
                                    self.ui_state.queue(UiAction::StopPlay);
                                }
                            } else if code == KeyCode::F11 && !wants_keyboard {
                                self.ui_state.toggle_zen_mode();
                                return;
                            } else if !consumed
                                && !wants_keyboard
                                && self.session.play_state == PlayState::Editing
                            {
                                match code {
                                    KeyCode::KeyW => {
                                        self.session.gizmo_tool = GizmoTool::Translate
                                    }
                                    KeyCode::KeyE => self.session.gizmo_tool = GizmoTool::RotateY,
                                    KeyCode::KeyR => self.session.gizmo_tool = GizmoTool::Scale,
                                    KeyCode::KeyT => {
                                        self.session.gizmo_local_space =
                                            !self.session.gizmo_local_space;
                                    }
                                    KeyCode::KeyF => {
                                        self.ui_state.queue(UiAction::FocusSelected);
                                    }
                                    KeyCode::F2 => {
                                        if let Some(eid) = self.session.world.selected_entity {
                                            if let Some(ent) = self
                                                .session
                                                .world
                                                .entities
                                                .iter()
                                                .find(|e| e.id == eid)
                                            {
                                                self.ui_state.left_panel_open = true;
                                                self.ui_state.left_tab = LeftTab::Hierarchy;
                                                self.ui_state.begin_rename(
                                                    RenameTarget::Entity(eid),
                                                    &ent.name.clone(),
                                                );
                                            }
                                        } else if let Some(lid) = self.session.world.selected_light {
                                            if let Some(light) = self
                                                .session
                                                .world
                                                .lights
                                                .iter()
                                                .find(|l| l.id == lid)
                                            {
                                                self.ui_state.left_panel_open = true;
                                                self.ui_state.left_tab = LeftTab::Hierarchy;
                                                self.ui_state.begin_rename(
                                                    RenameTarget::Light(lid),
                                                    &light.name.clone(),
                                                );
                                            }
                                        }
                                    }
                                    KeyCode::ArrowUp | KeyCode::ArrowDown => {
                                        let order = &self.ui_state.visible_entity_order;
                                        if !order.is_empty() {
                                            let next_id = match self.session.world.selected_entity {
                                                Some(cur) => {
                                                    if let Some(pos) =
                                                        order.iter().position(|&id| id == cur)
                                                    {
                                                        if code == KeyCode::ArrowDown {
                                                            order[(pos + 1) % order.len()]
                                                        } else {
                                                            order[(pos + order.len() - 1)
                                                                % order.len()]
                                                        }
                                                    } else {
                                                        order[0]
                                                    }
                                                }
                                                None => order[0],
                                            };
                                            self.session.world.selected_entity = Some(next_id);
                                            self.session.world.selected_light = None;
                                        }
                                    }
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

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let continuous = self.ui_state.needs_continuous_redraw(&self.session)
            || !self.ui_state.pending_actions.is_empty();
        if continuous || self.needs_redraw {
            event_loop.set_control_flow(ControlFlow::Poll);
            if let Some(gpu) = &self.gpu {
                gpu.window.request_redraw();
            }
        } else {
            let next = Instant::now() + Duration::from_millis(90);
            event_loop.set_control_flow(ControlFlow::WaitUntil(next));
            if let Some(gpu) = &self.gpu {
                gpu.window.request_redraw();
            }
        }
    }
}

fn sanitize_folder_name(raw: &str) -> String {
    let clean: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if clean.is_empty() {
        "pppixel_game".to_string()
    } else {
        clean
    }
}

fn reveal_in_file_manager(path: &Path) {
    #[cfg(target_os = "macos")]
    {
        if path.is_dir() {
            let _ = Command::new("open").arg(path).spawn();
        } else {
            let _ = Command::new("open").arg("-R").arg(path).spawn();
        }
    }
    #[cfg(target_os = "windows")]
    {
        if path.is_dir() {
            let _ = Command::new("explorer").arg(path).spawn();
        } else {
            let _ = Command::new("explorer")
                .arg(format!("/select,{}", path.display()))
                .spawn();
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let target = if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or(path)
        };
        let _ = Command::new("xdg-open").arg(target).spawn();
    }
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
    let launched_without_path = source_path.is_none();
    let session = match source_path {
        Some(path) => StudioSession::open(&path, scene_override.as_deref())?,
        None => StudioSession::new_template("arpg"),
    };
    let event_loop = EventLoop::new().map_err(|e| format!("Failed to create event loop: {e}"))?;
    let mut app = StudioApp::new(session, launched_without_path);
    event_loop
        .run_app(&mut app)
        .map_err(|e| format!("Studio event loop failed: {e}"))?;
    if let Some(err) = app.init_error {
        return Err(err);
    }
    Ok(())
}
