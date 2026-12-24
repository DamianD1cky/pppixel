use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use pppixel_core::World;
use serde::{Deserialize, Serialize};

use crate::session::{GizmoAxis, PlayState, StudioSession};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeftTab {
    Hierarchy,
    Assets,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HierarchyFilter {
    All,
    Vox,
    Prefab,
    Lights,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BottomDockTab {
    Assets,
    ReloadLog,
    Script,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenameTarget {
    Entity(u32),
    Light(u32),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StudioLayoutPrefs {
    pub left_panel_open: bool,
    pub right_panel_open: bool,
    pub left_panel_width: f32,
    pub right_panel_width: f32,
    pub bottom_dock_height: f32,
    pub bottom_dock_tab: Option<BottomDockTab>,
}

impl Default for StudioLayoutPrefs {
    fn default() -> Self {
        Self {
            left_panel_open: true,
            right_panel_open: true,
            left_panel_width: 244.0,
            right_panel_width: 300.0,
            bottom_dock_height: 196.0,
            bottom_dock_tab: None,
        }
    }
}

impl StudioLayoutPrefs {
    fn prefs_path() -> Option<PathBuf> {
        #[cfg(target_os = "macos")]
        {
            let home = std::env::var_os("HOME")?;
            Some(
                PathBuf::from(home)
                    .join("Library")
                    .join("Application Support")
                    .join("pppixel")
                    .join("studio_layout.json"),
            )
        }
        #[cfg(target_os = "windows")]
        {
            let base = std::env::var_os("APPDATA").or_else(|| std::env::var_os("USERPROFILE"))?;
            Some(PathBuf::from(base).join("pppixel").join("studio_layout.json"))
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            let base = std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
            Some(base.join("pppixel").join("studio_layout.json"))
        }
    }

    pub fn load_or_default() -> Self {
        let Some(path) = Self::prefs_path() else {
            return Self::default();
        };
        fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str::<Self>(&s).ok())
            .map(|mut p| {
                p.left_panel_width = p.left_panel_width.clamp(190.0, 380.0);
                p.right_panel_width = p.right_panel_width.clamp(256.0, 440.0);
                p.bottom_dock_height = p.bottom_dock_height.clamp(120.0, 380.0);
                p
            })
            .unwrap_or_default()
    }

    pub fn save_best_effort(&self) {
        let Some(path) = Self::prefs_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(bytes) = serde_json::to_vec_pretty(self) {
            let _ = fs::write(path, bytes);
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    HotReload,
    Warning,
    Error,
}

#[derive(Debug, Clone)]
pub enum ToastAction {
    FocusEntity(u32),
    RevealPath(PathBuf),
}

#[derive(Debug, Clone)]
pub struct ToastItem {
    pub id: u64,
    pub kind: ToastKind,
    pub title: String,
    pub detail: String,
    pub created_at: Instant,
    pub duration_secs: f32,
    pub action_label: Option<String>,
    pub action: Option<ToastAction>,
}

#[derive(Debug, Clone, Copy)]
pub struct CameraAnim {
    pub start_target: [f32; 2],
    pub end_target: [f32; 2],
    pub start_yaw: f32,
    pub end_yaw: f32,
    pub start_elev: f32,
    pub end_elev: f32,
    pub start_zoom: f32,
    pub end_zoom: f32,
    pub elapsed: f32,
    pub duration: f32,
}

#[derive(Debug, Clone)]
pub enum UiAction {
    OpenProjectDialog,
    OpenSceneFileDialog,
    NewProjectDialog {
        name: String,
        template: String,
        style: String,
    },
    SwitchTemplate(String),
    SaveProject,
    ExportPppak {
        choose_path: bool,
    },
    ExportNative {
        choose_path: bool,
    },
    RevealInFileManager(PathBuf),
    FocusSelected,
    FocusEntity(u32),
    FocusLight(u32),
    ResetCamera,
    SetCameraPreset {
        yaw: f32,
        elev: f32,
    },
    Undo,
    Redo,
    DuplicateSelected,
    DeleteSelected,
    TogglePlay,
    StopPlay,
    StepPlayOnce,
    ApplyStylePreset(String),
    CopyToClipboard {
        text: String,
        toast_title: String,
    },
    StartWindowDrag,
}

pub struct UiState {
    pub left_panel_open: bool,
    pub right_panel_open: bool,
    pub left_panel_width: f32,
    pub right_panel_width: f32,
    pub bottom_dock_tab: Option<BottomDockTab>,
    pub bottom_dock_height: f32,
    pub bottom_asset_query: String,
    pub zen_mode_saved: Option<(bool, bool, Option<BottomDockTab>)>,
    pub left_tab: LeftTab,
    pub search_query: String,
    pub hierarchy_filter: HierarchyFilter,
    pub collapsed_entities: HashSet<u32>,
    pub dragging_entity_id: Option<u32>,
    pub rename_target: Option<RenameTarget>,
    pub rename_buffer: String,
    pub rename_focus_requested: bool,
    pub visible_entity_order: Vec<u32>,
    pub inspector_filter: String,
    pub show_welcome: bool,
    pub show_new_project_modal: bool,
    pub new_project_name: String,
    pub new_project_template: String,
    pub new_project_style: String,
    pub show_agent_modal: bool,
    pub show_export_modal: bool,
    pub show_cmd_palette: bool,
    pub cmd_query: String,
    pub cmd_selected_idx: usize,
    pub cmd_focus_input: bool,
    pub hovered_gizmo_axis: Option<GizmoAxis>,
    pub active_gizmo_axis: Option<GizmoAxis>,
    pub gizmo_drag_snapshot: Option<World>,
    pub gizmo_drag_start_pos: [f32; 3],
    pub gizmo_drag_start_yaw: f32,
    pub gizmo_drag_start_scale: f32,
    pub gizmo_drag_last_hit: Option<glam::Vec3>,
    pub gizmo_drag_accum_world: glam::Vec3,
    pub gizmo_drag_accum_px: [f32; 2],
    pub gizmo_drag_canceled: bool,
    pub last_pick_screen_pos: Option<egui::Pos2>,
    pub inspector_edit_snapshot: Option<(String, World)>,
    pub camera_anim: Option<CameraAnim>,
    pub toasts: Vec<ToastItem>,
    next_toast_id: u64,
    pub last_export_path: Option<PathBuf>,
    pub last_export_summary: Option<String>,
    pub pending_actions: Vec<UiAction>,
}

impl UiState {
    pub fn new(show_welcome: bool) -> Self {
        let prefs = StudioLayoutPrefs::load_or_default();
        Self {
            left_panel_open: prefs.left_panel_open,
            right_panel_open: prefs.right_panel_open,
            left_panel_width: prefs.left_panel_width,
            right_panel_width: prefs.right_panel_width,
            bottom_dock_tab: prefs.bottom_dock_tab,
            bottom_dock_height: prefs.bottom_dock_height,
            bottom_asset_query: String::new(),
            zen_mode_saved: None,
            left_tab: LeftTab::Hierarchy,
            search_query: String::new(),
            hierarchy_filter: HierarchyFilter::All,
            collapsed_entities: HashSet::new(),
            dragging_entity_id: None,
            rename_target: None,
            rename_buffer: String::new(),
            rename_focus_requested: false,
            visible_entity_order: Vec::new(),
            inspector_filter: String::new(),
            show_welcome,
            show_new_project_modal: false,
            new_project_name: "my_voxel_game".to_string(),
            new_project_template: "arpg".to_string(),
            new_project_style: "cozy-pastel".to_string(),
            show_agent_modal: false,
            show_export_modal: false,
            show_cmd_palette: false,
            cmd_query: String::new(),
            cmd_selected_idx: 0,
            cmd_focus_input: false,
            hovered_gizmo_axis: None,
            active_gizmo_axis: None,
            gizmo_drag_snapshot: None,
            gizmo_drag_start_pos: [0.0; 3],
            gizmo_drag_start_yaw: 0.0,
            gizmo_drag_start_scale: 1.0,
            gizmo_drag_last_hit: None,
            gizmo_drag_accum_world: glam::Vec3::ZERO,
            gizmo_drag_accum_px: [0.0; 2],
            gizmo_drag_canceled: false,
            last_pick_screen_pos: None,
            inspector_edit_snapshot: None,
            camera_anim: None,
            toasts: Vec::new(),
            next_toast_id: 1,
            last_export_path: None,
            last_export_summary: None,
            pending_actions: Vec::new(),
        }
    }

    pub fn is_zen_mode(&self) -> bool {
        !self.left_panel_open && !self.right_panel_open && self.bottom_dock_tab.is_none()
    }

    pub fn toggle_zen_mode(&mut self) {
        if self.is_zen_mode() {
            if let Some((l, r, b)) = self.zen_mode_saved.take() {
                self.left_panel_open = l;
                self.right_panel_open = r;
                self.bottom_dock_tab = b;
            } else {
                self.left_panel_open = true;
                self.right_panel_open = true;
            }
        } else {
            self.zen_mode_saved = Some((
                self.left_panel_open,
                self.right_panel_open,
                self.bottom_dock_tab,
            ));
            self.left_panel_open = false;
            self.right_panel_open = false;
            self.bottom_dock_tab = None;
        }
        self.save_layout_prefs();
    }

    pub fn toggle_bottom_dock(&mut self, tab: BottomDockTab) {
        if self.bottom_dock_tab == Some(tab) {
            self.bottom_dock_tab = None;
        } else {
            self.bottom_dock_tab = Some(tab);
        }
        self.save_layout_prefs();
    }

    pub fn begin_rename(&mut self, target: RenameTarget, current_name: &str) {
        self.rename_target = Some(target);
        self.rename_buffer = current_name.to_string();
        self.rename_focus_requested = true;
    }

    pub fn save_layout_prefs(&self) {
        let prefs = StudioLayoutPrefs {
            left_panel_open: self.left_panel_open,
            right_panel_open: self.right_panel_open,
            left_panel_width: self.left_panel_width,
            right_panel_width: self.right_panel_width,
            bottom_dock_height: self.bottom_dock_height,
            bottom_dock_tab: self.bottom_dock_tab,
        };
        prefs.save_best_effort();
    }

    pub fn queue(&mut self, action: UiAction) {
        self.pending_actions.push(action);
    }

    pub fn push_toast(
        &mut self,
        kind: ToastKind,
        title: impl Into<String>,
        detail: impl Into<String>,
        action: Option<(String, ToastAction)>,
    ) {
        let id = self.next_toast_id;
        self.next_toast_id += 1;
        let (action_label, action) = match action {
            Some((label, act)) => (Some(label), Some(act)),
            None => (None, None),
        };
        let duration_secs = match kind {
            ToastKind::Error => 6.0,
            ToastKind::HotReload | ToastKind::Success => 4.2,
            _ => 3.2,
        };
        self.toasts.push(ToastItem {
            id,
            kind,
            title: title.into(),
            detail: detail.into(),
            created_at: Instant::now(),
            duration_secs,
            action_label,
            action,
        });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    pub fn prune_toasts(&mut self) {
        let now = Instant::now();
        self.toasts
            .retain(|t| now.duration_since(t.created_at).as_secs_f32() < t.duration_secs);
    }

    pub fn animate_camera_to(
        &mut self,
        world: &World,
        target: [f32; 2],
        yaw: f32,
        elev: f32,
        zoom: f32,
    ) {
        self.camera_anim = Some(CameraAnim {
            start_target: world.camera.target,
            end_target: target,
            start_yaw: world.camera.yaw_deg,
            end_yaw: yaw,
            start_elev: world.camera.elevation_deg,
            end_elev: elev.clamp(12.0, 86.0),
            start_zoom: world.camera.zoom,
            end_zoom: zoom.clamp(0.35, 3.5),
            elapsed: 0.0,
            duration: 0.28,
        });
    }

    pub fn step_camera_anim(&mut self, world: &mut World, dt: f32) -> bool {
        let Some(anim) = self.camera_anim.as_mut() else {
            return false;
        };
        anim.elapsed += dt;
        let raw_t = (anim.elapsed / anim.duration).clamp(0.0, 1.0);
        let ease = 1.0 - (1.0 - raw_t).powi(3);

        world.camera.target[0] =
            anim.start_target[0] + (anim.end_target[0] - anim.start_target[0]) * ease;
        world.camera.target[1] =
            anim.start_target[1] + (anim.end_target[1] - anim.start_target[1]) * ease;

        let mut dyaw = (anim.end_yaw - anim.start_yaw).rem_euclid(360.0);
        if dyaw > 180.0 {
            dyaw -= 360.0;
        }
        world.camera.yaw_deg = (anim.start_yaw + dyaw * ease).rem_euclid(360.0);
        world.camera.elevation_deg =
            anim.start_elev + (anim.end_elev - anim.start_elev) * ease;
        world.camera.zoom = anim.start_zoom + (anim.end_zoom - anim.start_zoom) * ease;

        if raw_t >= 1.0 {
            self.camera_anim = None;
        }
        true
    }

    pub fn needs_continuous_redraw(&self, session: &StudioSession) -> bool {
        if session.play_state == PlayState::Playing {
            return true;
        }
        if self.camera_anim.is_some() || !self.toasts.is_empty() {
            return true;
        }
        if !session.highlighted_entities.is_empty() {
            return true;
        }
        if let Some(ts) = session.last_reload_at {
            if ts.elapsed().as_secs_f32() < 3.0 {
                return true;
            }
        }
        false
    }
}
