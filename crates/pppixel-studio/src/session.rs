
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use glam::{Quat, Vec3, Vec4};
use pppixel_core::{
    PointLight, ProjectManifest, ProjectSceneEntry, StyleDna, VoxelModel, VoxelPrefab, World,
    FIXED_PHYSICS_DT,
};
use pppixel_gfx::{compute_integer_present_fit, HotReloadShaderKind, PixelRenderer};
use pppixel_player::load_world_from_source;
use pppixel_script::{
    step_world_fixed, LuauRuntime, ScriptConfig, ScriptInput, DEFAULT_PLAYABLE_SCRIPT,
};

use crate::hot_reload::{DiskHotReloader, HotReloadEvent, HotReloadKind};

static ATOMIC_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayState {
    Editing,
    Playing,
    Paused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GizmoTool {
    Translate,
    RotateY,
    Scale,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GizmoAxis {
    X,
    Y,
    Z,
    XY,
    XZ,
    YZ,
}

/// Unified world-space 3D picking/manipulation ray generated from a viewport UV coordinate.
#[derive(Debug, Clone, Copy)]
pub struct ViewportRay {
    pub origin: Vec3,
    pub dir: Vec3,
}

/// Intersects a 3D ray with a plane defined by `(plane_origin, plane_normal)`.
/// Returns `None` when the ray is nearly parallel to the plane to prevent grazing blow-ups.
pub fn ray_intersect_plane(ray: ViewportRay, plane_origin: Vec3, plane_normal: Vec3) -> Option<Vec3> {
    let denom = ray.dir.dot(plane_normal);
    if denom.abs() < 1e-4 {
        return None;
    }
    let t = (plane_origin - ray.origin).dot(plane_normal) / denom;
    Some(ray.origin + ray.dir * t)
}

/// Computes the closest parameter `s` along the 3D axis line `axis_origin + s * axis_dir`
/// to `ray`. Returns `None` when the ray is nearly parallel to the axis.
pub fn ray_closest_param_on_axis(
    ray: ViewportRay,
    axis_origin: Vec3,
    axis_dir: Vec3,
) -> Option<f32> {
    let u = axis_dir.normalize_or_zero();
    let v = ray.dir.normalize_or_zero();
    let w0 = axis_origin - ray.origin;
    let b = u.dot(v);
    let denom = 1.0 - b * b;
    if denom < 1e-4 {
        return None;
    }
    let d = u.dot(w0);
    let e = v.dot(w0);
    Some((b * e - d) / denom)
}

/// Slab-method ray vs. axis-aligned bounding box intersection.
/// Returns the entry distance `t` along `ray` if hit.
pub fn ray_intersect_aabb(ray: ViewportRay, min: Vec3, max: Vec3) -> Option<f32> {
    let mut tmin = f32::NEG_INFINITY;
    let mut tmax = f32::INFINITY;
    for i in 0..3 {
        let o = ray.origin[i];
        let d = ray.dir[i];
        if d.abs() < 1e-7 {
            if o < min[i] || o > max[i] {
                return None;
            }
        } else {
            let inv = 1.0 / d;
            let mut t1 = (min[i] - o) * inv;
            let mut t2 = (max[i] - o) * inv;
            if t1 > t2 {
                std::mem::swap(&mut t1, &mut t2);
            }
            tmin = tmin.max(t1);
            tmax = tmax.min(t2);
            if tmin > tmax {
                return None;
            }
        }
    }
    if tmax < 0.0 {
        return None;
    }
    Some(tmin.max(0.0))
}

#[derive(Debug, Clone)]
pub struct ReloadRecord {
    pub kind: HotReloadKind,
    pub rel_path: String,
    pub elapsed_ms: f64,
    pub ok: bool,
    pub message: String,
}

pub struct StudioSession {
    pub project_root: PathBuf,
    pub manifest: Option<ProjectManifest>,
    pub title: String,
    pub scene_name: String,
    pub scene_path: PathBuf,
    pub style_path: Option<PathBuf>,
    pub script_path: Option<PathBuf>,
    pub script_source: String,
    pub world: World,
    pub dirty: bool,
    pub play_state: PlayState,
    pub play_snapshot: Option<World>,
    pub script_runtime: Option<LuauRuntime>,
    pub sim_accumulator: f32,
    pub gizmo_tool: GizmoTool,
    pub gizmo_snap: bool,
    pub gizmo_local_space: bool,
    pub available_vox_assets: Vec<String>,
    pub reloader: Option<DiskHotReloader>,
    pub pending_wgsl_reloads: Vec<(PathBuf, Instant)>,
    pub reload_log: Vec<ReloadRecord>,
    pub last_status: String,
    pub startup_ms: f64,
    pub is_template_session: bool,
    pub last_reload_at: Option<Instant>,
    pub highlighted_entities: Vec<(u32, Instant)>,
    undo_stack: Vec<(String, World)>,
    redo_stack: Vec<(String, World)>,
    self_write_suppress_until: Option<Instant>,
}

pub fn classify_wgsl_shader_kind(path: &Path) -> HotReloadShaderKind {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if name.contains("voxel_gi") {
        HotReloadShaderKind::VoxelGi
    } else if name.contains("particles_sim") {
        HotReloadShaderKind::ParticlesSim
    } else if name.contains("particles_render") {
        HotReloadShaderKind::ParticlesRender
    } else if name.contains("pixel_resolve") || name.contains("resolve") {
        HotReloadShaderKind::PixelResolve
    } else if name.contains("pixel_ui") || name.contains("ui") {
        HotReloadShaderKind::PixelUi
    } else {
        HotReloadShaderKind::SceneAndPresent
    }
}

fn atomic_write_bytes(target: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = target
        .parent()
        .ok_or_else(|| format!("Target '{}' has no parent directory", target.display()))?;
    fs::create_dir_all(parent)
        .map_err(|e| format!("Failed to create '{}': {e}", parent.display()))?;
    let seq = ATOMIC_SEQ.fetch_add(1, Ordering::Relaxed);
    let fname = target
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let tmp = parent.join(format!(".{fname}.pppixel.tmp.{}.{seq}", std::process::id()));
    {
        let mut f = File::create(&tmp)
            .map_err(|e| format!("Failed to create temp '{}': {e}", tmp.display()))?;
        f.write_all(bytes)
            .map_err(|e| format!("Failed to write temp '{}': {e}", tmp.display()))?;
        f.sync_all()
            .map_err(|e| format!("Failed to fsync temp '{}': {e}", tmp.display()))?;
    }
    fs::rename(&tmp, target).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!(
            "Atomic rename '{}' -> '{}' failed: {e}",
            tmp.display(),
            target.display()
        )
    })
}

fn scan_vox_assets(project_root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
                if !name.starts_with('.') && name != "target" && name != "dist" {
                    walk(root, &p, out);
                }
            } else if p
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("vox"))
            {
                if let Ok(rel) = p.strip_prefix(root) {
                    out.push(rel.to_string_lossy().replace('\\', "/"));
                }
            }
        }
    }
    walk(project_root, project_root, &mut out);
    out.sort();
    out
}

impl StudioSession {
    /// Opens a PPPixel project directory, `.scene.json`, or `.pppak` into the Director Console.
    pub fn open(source_path: &Path, scene_override: Option<&str>) -> Result<Self, String> {
        let t0 = Instant::now();
        let (project_root, manifest, scene_path, style_path, script_path) = if source_path.is_dir()
        {
            let manifest_path = source_path.join("project.pppixel.json");
            let raw = fs::read_to_string(&manifest_path)
                .map_err(|e| format!("Failed to read '{}': {e}", manifest_path.display()))?;
            let manifest: ProjectManifest = serde_json::from_str(&raw)
                .map_err(|e| format!("Invalid project.pppixel.json: {e}"))?;
            let scene_entry = if let Some(name) = scene_override {
                manifest
                    .scenes
                    .iter()
                    .find(|s| s.name == name)
                    .ok_or_else(|| format!("Scene '{name}' not found in manifest"))?
            } else {
                manifest
                    .scenes
                    .iter()
                    .find(|s| s.name == manifest.active_scene_name)
                    .or_else(|| manifest.scenes.first())
                    .ok_or_else(|| "Manifest contains no scenes".to_string())?
            };
            let scene_p = source_path.join(&scene_entry.scene_file);
            let style_p = source_path.join(&manifest.style_dna);
            let script_p = if !scene_entry.script_file.trim().is_empty() {
                Some(source_path.join(&scene_entry.script_file))
            } else {
                let candidate = source_path.join("scripts/main.luau");
                candidate.exists().then_some(candidate)
            };
            (
                source_path.to_path_buf(),
                Some(manifest),
                scene_p,
                Some(style_p),
                script_p,
            )
        } else {
            let parent = source_path
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .to_path_buf();
            let proj_root = if parent.join("project.pppixel.json").exists() {
                parent.clone()
            } else if parent
                .parent()
                .is_some_and(|p| p.join("project.pppixel.json").exists())
            {
                parent.parent().unwrap().to_path_buf()
            } else {
                parent
            };
            let manifest = fs::read_to_string(proj_root.join("project.pppixel.json"))
                .ok()
                .and_then(|s| serde_json::from_str::<ProjectManifest>(&s).ok());
            let style_p = manifest
                .as_ref()
                .map(|m| proj_root.join(&m.style_dna))
                .filter(|p| p.exists());
            let script_p = {
                let c = proj_root.join("scripts/main.luau");
                c.exists().then_some(c)
            };
            (
                proj_root,
                manifest,
                source_path.to_path_buf(),
                style_p,
                script_p,
            )
        };

        let loaded = load_world_from_source(&scene_path, scene_override)?;
        let script_source = loaded
            .script_source
            .clone()
            .unwrap_or_else(|| DEFAULT_PLAYABLE_SCRIPT.to_string());
        let script_runtime = LuauRuntime::from_source(&script_source, ScriptConfig::default()).ok();
        let available_vox_assets = scan_vox_assets(&project_root);
        let reloader = DiskHotReloader::watch_dir(&project_root).ok();
        let startup_ms = t0.elapsed().as_secs_f64() * 1000.0;

        Ok(Self {
            project_root,
            manifest,
            title: loaded.title,
            scene_name: loaded.scene_name,
            scene_path,
            style_path,
            script_path,
            script_source,
            world: loaded.world,
            dirty: false,
            play_state: PlayState::Editing,
            play_snapshot: None,
            script_runtime,
            sim_accumulator: 0.0,
            gizmo_tool: GizmoTool::Translate,
            gizmo_snap: false,
            gizmo_local_space: false,
            available_vox_assets,
            reloader,
            pending_wgsl_reloads: Vec::new(),
            reload_log: Vec::new(),
            last_status: format!("Loaded in {startup_ms:.1} ms"),
            startup_ms,
            is_template_session: false,
            last_reload_at: None,
            highlighted_entities: Vec::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            self_write_suppress_until: None,
        })
    }

    /// Creates a standalone in-memory Studio session (when launched without a project path).
    pub fn new_template(template: &str) -> Self {
        let t0 = Instant::now();
        let world = World::from_template(template);
        let script_source = DEFAULT_PLAYABLE_SCRIPT.to_string();
        let script_runtime = LuauRuntime::from_source(&script_source, ScriptConfig::default()).ok();
        let startup_ms = t0.elapsed().as_secs_f64() * 1000.0;
        Self {
            project_root: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            manifest: None,
            title: format!("PPPixel Studio ({template})"),
            scene_name: template.to_string(),
            scene_path: PathBuf::from(format!("{template}.scene.json")),
            style_path: None,
            script_path: None,
            script_source,
            world,
            dirty: false,
            play_state: PlayState::Editing,
            play_snapshot: None,
            script_runtime,
            sim_accumulator: 0.0,
            gizmo_tool: GizmoTool::Translate,
            gizmo_snap: false,
            gizmo_local_space: false,
            available_vox_assets: Vec::new(),
            reloader: None,
            pending_wgsl_reloads: Vec::new(),
            reload_log: Vec::new(),
            last_status: format!("Template '{template}' ready in {startup_ms:.1} ms"),
            startup_ms,
            is_template_session: true,
            last_reload_at: None,
            highlighted_entities: Vec::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            self_write_suppress_until: None,
        }
    }

    /// Creates a complete PPPixel v3 project directory on disk and opens it immediately.
    pub fn create_project_on_disk(
        dir: &Path,
        name: &str,
        template: &str,
        style_preset: &str,
    ) -> Result<Self, String> {
        let clean_name = if name.trim().is_empty() {
            "my_pppixel_game"
        } else {
            name.trim()
        };
        fs::create_dir_all(dir.join("scenes"))
            .map_err(|e| format!("Failed to create scenes dir: {e}"))?;
        fs::create_dir_all(dir.join("assets/vox"))
            .map_err(|e| format!("Failed to create assets/vox dir: {e}"))?;
        fs::create_dir_all(dir.join("scripts"))
            .map_err(|e| format!("Failed to create scripts dir: {e}"))?;
        fs::create_dir_all(dir.join("shaders"))
            .map_err(|e| format!("Failed to create shaders dir: {e}"))?;

        let style = match style_preset {
            "neon-noir" => StyleDna::preset_neon_noir(),
            "dungeon-ember" => StyleDna::preset_dungeon_ember(),
            "coastal-clockwork" => StyleDna::preset_coastal_clockwork(),
            _ => StyleDna::default(),
        };
        let style_bytes = serde_json::to_vec_pretty(&style)
            .map_err(|e| format!("Failed to serialize style.dna.json: {e}"))?;
        atomic_write_bytes(&dir.join("style.dna.json"), &style_bytes)?;

        let mut world = World::from_template(template);
        world.style = style;
        let scene_json = world
            .to_persistent_json()
            .map_err(|e| format!("Failed to serialize initial scene: {e}"))?;
        atomic_write_bytes(&dir.join("scenes/main.scene.json"), scene_json.as_bytes())?;

        atomic_write_bytes(
            &dir.join("scripts/main.luau"),
            DEFAULT_PLAYABLE_SCRIPT.as_bytes(),
        )?;

        let mut manifest = ProjectManifest::new(clean_name, "main");
        manifest.scenes = vec![ProjectSceneEntry {
            name: "main".to_string(),
            scene_file: "scenes/main.scene.json".to_string(),
            script_file: "scripts/main.luau".to_string(),
        }];
        let manifest_bytes = serde_json::to_vec_pretty(&manifest)
            .map_err(|e| format!("Failed to serialize project.pppixel.json: {e}"))?;
        atomic_write_bytes(&dir.join("project.pppixel.json"), &manifest_bytes)?;

        Self::open(dir, None)
    }

    pub fn push_undo(&mut self, label: impl Into<String>) {
        if self.play_state != PlayState::Editing {
            return;
        }
        self.push_undo_world(label, self.world.clone());
    }

    pub fn push_undo_world(&mut self, label: impl Into<String>, snapshot: World) {
        self.undo_stack.push((label.into(), snapshot));
        if self.undo_stack.len() > 50 {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    pub fn can_undo(&self) -> bool {
        self.play_state == PlayState::Editing && !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        self.play_state == PlayState::Editing && !self.redo_stack.is_empty()
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.undo_stack.last().map(|(label, _)| label.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo_stack.last().map(|(label, _)| label.as_str())
    }

    pub fn undo(&mut self) -> Option<String> {
        if self.play_state != PlayState::Editing {
            return None;
        }
        let (label, prev) = self.undo_stack.pop()?;
        let current = std::mem::replace(&mut self.world, prev);
        self.redo_stack.push((label.clone(), current));
        self.dirty = true;
        self.last_status = format!("Undid: {label}");
        Some(label)
    }

    pub fn redo(&mut self) -> Option<String> {
        if self.play_state != PlayState::Editing {
            return None;
        }
        let (label, next) = self.redo_stack.pop()?;
        let current = std::mem::replace(&mut self.world, next);
        self.undo_stack.push((label.clone(), current));
        self.dirty = true;
        self.last_status = format!("Redid: {label}");
        Some(label)
    }

    pub fn selected_world_pos(&self) -> Option<[f32; 3]> {
        if let Some(eid) = self.world.selected_entity {
            return self
                .world
                .entities
                .iter()
                .find(|e| e.id == eid)
                .map(|e| e.pos);
        }
        if let Some(lid) = self.world.selected_light {
            return self
                .world
                .lights
                .iter()
                .find(|l| l.id == lid)
                .map(|l| l.pos);
        }
        None
    }

    pub fn highlight_entity(&mut self, entity_id: u32) {
        let now = Instant::now();
        self.highlighted_entities.retain(|(id, _)| *id != entity_id);
        self.highlighted_entities.push((entity_id, now));
    }

    pub fn prune_expired_highlights(&mut self) {
        let now = Instant::now();
        self.highlighted_entities
            .retain(|(_, ts)| now.duration_since(*ts).as_secs_f32() < 2.4);
    }

    pub fn duplicate_selected(&mut self) -> Option<u32> {
        if let Some(eid) = self.world.selected_entity {
            let src = self.world.entities.iter().find(|e| e.id == eid)?.clone();
            self.push_undo(format!("Duplicate {}", src.name));
            let new_id = self
                .world
                .entities
                .iter()
                .map(|e| e.id)
                .max()
                .unwrap_or(0)
                .saturating_add(1);
            let mut dup = src;
            dup.id = new_id;
            dup.name = format!("{} Copy", dup.name);
            dup.pos[0] += 1.0;
            dup.pos[2] += 1.0;
            self.world.entities.push(dup);
            self.world.selected_entity = Some(new_id);
            self.world.selected_light = None;
            self.highlight_entity(new_id);
            self.dirty = true;
            self.last_status = format!("Duplicated entity -> #{new_id}");
            return Some(new_id);
        }
        if let Some(lid) = self.world.selected_light {
            let src = self.world.lights.iter().find(|l| l.id == lid)?.clone();
            self.push_undo(format!("Duplicate {}", src.name));
            let new_id = self
                .world
                .lights
                .iter()
                .map(|l| l.id)
                .max()
                .unwrap_or(0)
                .saturating_add(1);
            let mut dup = src;
            dup.id = new_id;
            dup.name = format!("{} Copy", dup.name);
            dup.pos[0] += 1.0;
            dup.pos[2] += 1.0;
            self.world.lights.push(dup);
            self.world.selected_light = Some(new_id);
            self.world.selected_entity = None;
            self.dirty = true;
            self.last_status = format!("Duplicated light -> L#{new_id}");
            return Some(new_id);
        }
        None
    }

    pub fn enter_play_mode(&mut self) -> Result<(), String> {
        if self.play_state != PlayState::Editing {
            return Ok(());
        }
        self.play_snapshot = Some(self.world.clone());
        self.world.sim_epoch = self.world.sim_epoch.wrapping_add(1);
        self.sim_accumulator = 0.0;
        let rt = LuauRuntime::from_source(&self.script_source, ScriptConfig::default())
            .map_err(|e| format!("Luau play init error: {e}"))?;
        self.script_runtime = Some(rt);
        self.play_state = PlayState::Playing;
        self.last_status = "Play mode started (snapshot captured)".to_string();
        Ok(())
    }

    pub fn toggle_pause(&mut self) {
        self.play_state = match self.play_state {
            PlayState::Playing => {
                self.last_status = "Play mode paused".to_string();
                PlayState::Paused
            }
            PlayState::Paused => {
                self.last_status = "Play mode resumed".to_string();
                PlayState::Playing
            }
            PlayState::Editing => PlayState::Editing,
        };
    }

    pub fn stop_play_mode(&mut self) {
        let next_epoch = self.world.sim_epoch.wrapping_add(1);
        if let Some(snapshot) = self.play_snapshot.take() {
            self.world = snapshot;
        }
        self.world.sim_epoch = next_epoch;
        self.sim_accumulator = 0.0;
        self.play_state = PlayState::Editing;
        self.last_status = "Stopped play mode — world restored from snapshot".to_string();
    }

    /// Executes one deterministic fixed step (`FIXED_PHYSICS_DT = 1/60s`) identical to `pppixel-player`.
    pub fn step_play_fixed(&mut self, input: &ScriptInput) -> Result<(), String> {
        if let Some(rt) = self.script_runtime.as_mut() {
            step_world_fixed(&mut self.world, rt, input)
                .map_err(|e| format!("Luau tick error: {e}"))?;
        } else {
            self.world.step_fixed(FIXED_PHYSICS_DT);
        }
        Ok(())
    }

    pub fn tick_play(&mut self, frame_dt: f32, input: &ScriptInput) {
        if self.play_state != PlayState::Playing {
            return;
        }
        self.sim_accumulator = (self.sim_accumulator + frame_dt.clamp(0.0, 0.1)).min(0.2);
        let mut first_step = true;
        while self.sim_accumulator >= FIXED_PHYSICS_DT {
            let step_input = if first_step {
                first_step = false;
                input.clone()
            } else {
                ScriptInput {
                    keys_just_pressed: Default::default(),
                    ..input.clone()
                }
            };
            if let Err(err) = self.step_play_fixed(&step_input) {
                self.last_status = err;
                self.play_state = PlayState::Paused;
                break;
            }
            self.sim_accumulator -= FIXED_PHYSICS_DT;
        }
    }

    /// Atomically persists modified `style.dna.json`, active `.scene.json`, and bumps `project.pppixel.json` revision.
    pub fn save_project(&mut self) -> Result<u64, String> {
        if self.play_state != PlayState::Editing {
            return Err("Stop Play mode before saving so runtime edits are not baked into disk.".to_string());
        }
        self.self_write_suppress_until = Some(Instant::now() + Duration::from_millis(180));

        if let Some(style_path) = &self.style_path {
            self.world
                .style
                .validate()
                .map_err(|errs| format!("Style DNA invalid: {}", errs.join("; ")))?;
            let bytes = serde_json::to_vec_pretty(&self.world.style)
                .map_err(|e| format!("Failed to serialize style.dna.json: {e}"))?;
            atomic_write_bytes(style_path, &bytes)?;
        }

        let scene_json = self
            .world
            .to_persistent_json()
            .map_err(|e| format!("Failed to serialize scene: {e}"))?;
        atomic_write_bytes(&self.scene_path, scene_json.as_bytes())?;

        let mut rev = 0u64;
        if let Some(manifest) = self.manifest.as_mut() {
            manifest.revision = manifest.revision.saturating_add(1);
            rev = manifest.revision;
            let manifest_path = self.project_root.join("project.pppixel.json");
            let bytes = serde_json::to_vec_pretty(manifest)
                .map_err(|e| format!("Failed to serialize manifest: {e}"))?;
            atomic_write_bytes(&manifest_path, &bytes)?;
        }

        self.dirty = false;
        self.last_status = format!("Saved scene & style atomically (rev {rev})");
        Ok(rev)
    }

    /// Polls `DiskHotReloader` and applies all pending disk changes, returning newly recorded reload entries.
    pub fn poll_hot_reload(&mut self) -> Vec<ReloadRecord> {
        let events = match &self.reloader {
            Some(r) => r.drain_events(),
            None => return Vec::new(),
        };
        if events.is_empty() {
            return Vec::new();
        }
        if let Some(until) = self.self_write_suppress_until {
            if Instant::now() < until {
                return Vec::new();
            }
            self.self_write_suppress_until = None;
        }
        let mut applied = Vec::with_capacity(events.len());
        for ev in events {
            let rec = self.apply_hot_reload_event(ev);
            applied.push(rec);
        }
        applied
    }

    /// Applies a single `HotReloadEvent` immediately (also callable directly by tests).
    pub fn apply_hot_reload_event(&mut self, ev: HotReloadEvent) -> ReloadRecord {
        let rel_path = ev
            .path
            .strip_prefix(&self.project_root)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| ev.path.display().to_string());

        let res: Result<String, String> = match ev.kind {
            HotReloadKind::StyleDna => fs::read_to_string(&ev.path)
                .map_err(|e| format!("Read failed: {e}"))
                .and_then(|raw| {
                    let style: StyleDna =
                        serde_json::from_str(&raw).map_err(|e| format!("JSON error: {e}"))?;
                    style.validate().map_err(|errs| errs.join("; "))?;
                    self.world.style = style;
                    self.world.asset_revision = self.world.asset_revision.saturating_add(1);
                    Ok("Style DNA reloaded".to_string())
                }),
            HotReloadKind::Vox => fs::read(&ev.path)
                .map_err(|e| format!("Read failed: {e}"))
                .and_then(|bytes| {
                    let stem = ev
                        .path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("vox");
                    let model = VoxelModel::from_vox_bytes(1, stem, &bytes)?;
                    let hash = self.world.vox_registry.register_model(rel_path.clone(), model);
                    self.world.asset_revision = self.world.asset_revision.saturating_add(1);
                    self.available_vox_assets = scan_vox_assets(&self.project_root);
                    Ok(format!("VOX reloaded ({})", &hash[..hash.len().min(16)]))
                }),
            HotReloadKind::Scene => {
                if self.play_state != PlayState::Editing {
                    Ok("Deferred scene reload while in Play mode".to_string())
                } else {
                    load_world_from_source(&ev.path, Some(&self.scene_name)).map(|loaded| {
                        let prev_cam = self.world.camera.clone();
                        let prev_sel = self.world.selected_entity;
                        self.world = loaded.world;
                        self.world.camera = prev_cam;
                        self.world.selected_entity = prev_sel;
                        self.dirty = false;
                        "Scene reloaded from disk".to_string()
                    })
                }
            }
            HotReloadKind::Luau => fs::read_to_string(&ev.path)
                .map_err(|e| format!("Read failed: {e}"))
                .and_then(|src| {
                    let rt = LuauRuntime::from_source(&src, ScriptConfig::default())
                        .map_err(|e| format!("Luau compile error: {e}"))?;
                    self.script_source = src;
                    self.script_runtime = Some(rt);
                    Ok("Luau script hot-reloaded".to_string())
                }),
            HotReloadKind::Wgsl => {
                self.pending_wgsl_reloads.push((ev.path.clone(), ev.detected_at));
                Ok("WGSL shader queued for GPU reload".to_string())
            }
        };

        let elapsed_ms = ev.detected_at.elapsed().as_secs_f64() * 1000.0;
        let (ok, message) = match res {
            Ok(msg) => (true, msg),
            Err(err) => (false, err),
        };
        let rec = ReloadRecord {
            kind: ev.kind,
            rel_path: rel_path.clone(),
            elapsed_ms,
            ok,
            message: message.clone(),
        };
        self.last_status = format!("[{:.1}ms] {} — {}", elapsed_ms, rel_path, message);
        if ok {
            self.last_reload_at = Some(Instant::now());
            if ev.kind == HotReloadKind::Vox {
                let matched_ids: Vec<u32> = self
                    .world
                    .entities
                    .iter()
                    .filter(|e| e.vox_asset.as_deref() == Some(rel_path.as_str()))
                    .map(|e| e.id)
                    .collect();
                for id in matched_ids {
                    self.highlight_entity(id);
                }
            }
        }
        self.reload_log.push(rec.clone());
        if self.reload_log.len() > 64 {
            self.reload_log.remove(0);
        }
        rec
    }

    /// Flushes queued `.wgsl` disk modifications directly into `PixelRenderer` with `naga` validation.
    pub fn flush_wgsl_reloads(
        &mut self,
        renderer: &mut PixelRenderer,
        device: &wgpu::Device,
    ) -> Vec<ReloadRecord> {
        let queued = std::mem::take(&mut self.pending_wgsl_reloads);
        let mut results = Vec::with_capacity(queued.len());
        for (path, detected_at) in queued {
            let rel_path = path
                .strip_prefix(&self.project_root)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|_| path.display().to_string());
            let kind = classify_wgsl_shader_kind(&path);
            let (ok, message) = match renderer.reload_wgsl_from_path(device, kind, &path) {
                Ok(()) => (true, "WGSL pipeline hot-reloaded".to_string()),
                Err(err) => (false, format!("WGSL reload rejected: {err}")),
            };
            let elapsed_ms = detected_at.elapsed().as_secs_f64() * 1000.0;
            let rec = ReloadRecord {
                kind: HotReloadKind::Wgsl,
                rel_path: rel_path.clone(),
                elapsed_ms,
                ok,
                message: message.clone(),
            };
            self.last_status = format!("[{:.1}ms] {} — {}", elapsed_ms, rel_path, message);
            self.reload_log.push(rec.clone());
            if self.reload_log.len() > 64 {
                self.reload_log.remove(0);
            }
            results.push(rec);
        }
        results
    }

    pub fn apply_style_preset(&mut self, preset: &str) {
        self.push_undo(format!("Style '{preset}'"));
        let style = match preset {
            "neon-noir" => StyleDna::preset_neon_noir(),
            "dungeon-ember" => StyleDna::preset_dungeon_ember(),
            "coastal-clockwork" => StyleDna::preset_coastal_clockwork(),
            _ => StyleDna::default(),
        };
        self.world.style = style;
        self.world.asset_revision = self.world.asset_revision.saturating_add(1);
        self.dirty = true;
        self.last_status = format!("Applied Style DNA preset '{preset}'");
    }

    pub fn spawn_vox_entity(&mut self, rel_vox: &str) -> Result<u32, String> {
        if !self.world.vox_registry.contains(rel_vox) {
            let full = self.project_root.join(rel_vox);
            let bytes = fs::read(&full)
                .map_err(|e| format!("Failed to read '{}': {e}", full.display()))?;
            let stem = full
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("vox_prop");
            let model = VoxelModel::from_vox_bytes(1, stem, &bytes)?;
            self.world.vox_registry.register_model(rel_vox.to_string(), model);
        }
        self.push_undo(format!("Spawn {rel_vox}"));
        let [tx, tz] = self.world.camera.target;
        let id = self.world.add_vox_asset_entity(rel_vox, tx, tz, 0.0, 1.0);
        self.world.selected_entity = Some(id);
        self.world.selected_light = None;
        self.highlight_entity(id);
        self.dirty = true;
        self.last_status = format!("Spawned VOX entity #{id} ({rel_vox})");
        Ok(id)
    }

    pub fn spawn_prefab_entity(&mut self, prefab: VoxelPrefab) -> u32 {
        self.push_undo(format!("Spawn {prefab:?}"));
        let [tx, tz] = self.world.camera.target;
        let label = format!("{prefab:?}");
        let id = self
            .world
            .add_entity(label, prefab, tx, tz, 0.0, 1.0, "prop");
        self.world.selected_entity = Some(id);
        self.world.selected_light = None;
        self.highlight_entity(id);
        self.dirty = true;
        self.last_status = format!("Spawned {:?} entity #{id}", prefab);
        id
    }

    pub fn spawn_point_light(&mut self) -> u32 {
        self.push_undo("Add PointLight");
        let [tx, tz] = self.world.camera.target;
        let y = self.world.tilemap.get_height_world(tx, tz) + 1.4;
        let id = self
            .world
            .lights
            .iter()
            .map(|l| l.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        self.world.lights.push(PointLight::new_omni(
            id,
            format!("Light #{id}"),
            [tx, y, tz],
            [1.0, 0.85, 0.55],
            5.5,
            1.5,
            0.05,
        ));
        self.world.selected_light = Some(id);
        self.world.selected_entity = None;
        self.dirty = true;
        self.last_status = format!("Added PointLight #{id}");
        id
    }

    pub fn delete_selected(&mut self) {
        if let Some(eid) = self.world.selected_entity {
            self.delete_entity_by_id(eid);
        } else if let Some(lid) = self.world.selected_light {
            self.delete_light_by_id(lid);
        }
    }

    /// Returns the exact virtual pixel resolution `(W, H)` used by `PixelRenderer`.
    pub fn active_virtual_resolution(&self) -> (u32, u32) {
        let target_w = if self.world.style.camera.virtual_resolution[0] >= 160 {
            self.world.style.camera.virtual_resolution[0]
        } else {
            self.world.settings.virtual_width
        };
        let target_h = if self.world.style.camera.virtual_resolution[1] >= 90 {
            self.world.style.camera.virtual_resolution[1]
        } else {
            self.world.settings.virtual_height
        };
        (target_w.clamp(160, 1920), target_h.clamp(90, 1080))
    }

    /// Resolves an entity's world-space position (accounting for parent hierarchy).
    pub fn entity_world_pos(&self, entity_id: u32) -> Option<[f32; 3]> {
        let xforms = self.world.resolve_all_world_transforms();
        if let Some(wt) = xforms.get(&entity_id) {
            return Some(wt.pos);
        }
        self.world
            .entities
            .iter()
            .find(|e| e.id == entity_id)
            .map(|e| e.pos)
    }

    /// Sets an entity's position from a desired world-space position, converting to parent-local
    /// coordinates automatically when the entity has a `parent_id`.
    pub fn set_entity_world_pos(&mut self, entity_id: u32, world_pos: [f32; 3]) -> bool {
        let parent_id = self
            .world
            .entities
            .iter()
            .find(|e| e.id == entity_id)
            .and_then(|e| e.parent_id);

        let local_pos = if let Some(pid) = parent_id {
            let xforms = self.world.resolve_all_world_transforms();
            if let Some(pwt) = xforms.get(&pid) {
                let parent_pos = Vec3::from_array(pwt.pos);
                let parent_q: Quat = pwt.quat();
                let parent_scale = pwt.scale.max(1e-4);
                let rel = (Vec3::from_array(world_pos) - parent_pos) / parent_scale;
                (parent_q.inverse() * rel).to_array()
            } else {
                world_pos
            }
        } else {
            world_pos
        };

        let Some(ent) = self.world.entities.iter_mut().find(|e| e.id == entity_id) else {
            return false;
        };
        ent.pos = local_pos;
        self.dirty = true;
        true
    }

    /// Returns true if setting `new_parent_id` as the parent of `child_id` would create a cycle.
    pub fn would_create_cycle(&self, child_id: u32, new_parent_id: u32) -> bool {
        if child_id == new_parent_id {
            return true;
        }
        let mut cursor = Some(new_parent_id);
        let mut steps = 0usize;
        while let Some(pid) = cursor {
            if pid == child_id {
                return true;
            }
            steps += 1;
            if steps > self.world.entities.len() + 1 {
                return true;
            }
            cursor = self
                .world
                .entities
                .iter()
                .find(|e| e.id == pid)
                .and_then(|e| e.parent_id);
        }
        false
    }

    /// Reparents `child_id` under `new_parent_id` (or detaches to root when `None`) while
    /// preserving the entity's current world-space position (Godot `keep_global_transform`).
    pub fn reparent_entity(
        &mut self,
        child_id: u32,
        new_parent_id: Option<u32>,
    ) -> Result<(), String> {
        let Some(cur_ent) = self.world.entities.iter().find(|e| e.id == child_id) else {
            return Err(format!("Entity #{child_id} not found"));
        };
        if cur_ent.parent_id == new_parent_id {
            return Ok(());
        }
        let child_name = cur_ent.name.clone();
        if let Some(pid) = new_parent_id {
            if !self.world.entities.iter().any(|e| e.id == pid) {
                return Err(format!("Parent entity #{pid} not found"));
            }
            if self.would_create_cycle(child_id, pid) {
                return Err("不能将父物体拖入自己的子层级（会产生循环引用）".to_string());
            }
        }
        let old_world_pos = self.entity_world_pos(child_id).unwrap_or(cur_ent.pos);
        self.push_undo(format!("Reparent {child_name}"));
        if let Some(ent) = self.world.entities.iter_mut().find(|e| e.id == child_id) {
            ent.parent_id = new_parent_id;
        }
        self.set_entity_world_pos(child_id, old_world_pos);
        self.dirty = true;
        self.last_status = match new_parent_id {
            Some(pid) => format!("Reparented #{child_id} under #{pid}"),
            None => format!("Moved #{child_id} to scene root"),
        };
        Ok(())
    }

    /// Spawns a built-in prefab directly as a child of `parent_id`.
    pub fn spawn_child_prefab(&mut self, parent_id: u32, prefab: VoxelPrefab) -> Option<u32> {
        let parent_world = self.entity_world_pos(parent_id)?;
        self.push_undo(format!("Add child {prefab:?}"));
        let label = format!("{prefab:?}");
        let id = self.world.add_entity(
            label,
            prefab,
            parent_world[0],
            parent_world[2],
            0.0,
            0.85,
            "prop",
        );
        if let Some(ent) = self.world.entities.iter_mut().find(|e| e.id == id) {
            ent.parent_id = Some(parent_id);
            ent.pos = [0.0, 1.0, 0.0];
        }
        self.world.selected_entity = Some(id);
        self.world.selected_light = None;
        self.highlight_entity(id);
        self.dirty = true;
        self.last_status = format!("Spawned child {prefab:?} #{id} under #{parent_id}");
        Some(id)
    }

    /// Renames an entity with Undo support.
    pub fn rename_entity(&mut self, entity_id: u32, new_name: String) -> bool {
        let trimmed = new_name.trim().to_string();
        if trimmed.is_empty() {
            return false;
        }
        let Some(cur) = self
            .world
            .entities
            .iter()
            .find(|e| e.id == entity_id)
            .map(|e| e.name.clone())
        else {
            return false;
        };
        if cur == trimmed {
            return false;
        }
        self.push_undo(format!("Rename {cur}"));
        if let Some(ent) = self.world.entities.iter_mut().find(|e| e.id == entity_id) {
            ent.name = trimmed;
        }
        self.dirty = true;
        true
    }

    /// Renames a point light with Undo support.
    pub fn rename_light(&mut self, light_id: u32, new_name: String) -> bool {
        let trimmed = new_name.trim().to_string();
        if trimmed.is_empty() {
            return false;
        }
        let Some(cur) = self
            .world
            .lights
            .iter()
            .find(|l| l.id == light_id)
            .map(|l| l.name.clone())
        else {
            return false;
        };
        if cur == trimmed {
            return false;
        }
        self.push_undo(format!("Rename {cur}"));
        if let Some(light) = self.world.lights.iter_mut().find(|l| l.id == light_id) {
            light.name = trimmed;
        }
        self.dirty = true;
        true
    }

    /// Deletes an entity by id and detaches any children cleanly to root (preserving world pos).
    pub fn delete_entity_by_id(&mut self, eid: u32) {
        if !self.world.entities.iter().any(|e| e.id == eid) {
            return;
        }
        let child_ids: Vec<(u32, [f32; 3])> = self
            .world
            .entities
            .iter()
            .filter(|e| e.parent_id == Some(eid))
            .map(|e| (e.id, self.entity_world_pos(e.id).unwrap_or(e.pos)))
            .collect();
        self.push_undo(format!("Delete entity #{eid}"));
        for (cid, wpos) in child_ids {
            if let Some(child) = self.world.entities.iter_mut().find(|e| e.id == cid) {
                child.parent_id = None;
                child.pos = wpos;
            }
        }
        if self.world.selected_entity == Some(eid) {
            self.world.selected_entity = None;
        }
        self.world.entities.retain(|e| e.id != eid);
        self.dirty = true;
        self.last_status = format!("Deleted entity #{eid}");
    }

    pub fn delete_light_by_id(&mut self, lid: u32) {
        if !self.world.lights.iter().any(|l| l.id == lid) {
            return;
        }
        self.push_undo(format!("Delete light #{lid}"));
        if self.world.selected_light == Some(lid) {
            self.world.selected_light = None;
        }
        self.world.lights.retain(|l| l.id != lid);
        self.dirty = true;
        self.last_status = format!("Deleted light #{lid}");
    }
    /// Projects a world-space point into normalized `[0..1, 0..1]` viewport UV coordinates.
    /// Matches `PixelRenderer` Pass 0..5 exactly (virtual resolution projection + integer present fit).
    pub fn project_world_to_uv(&self, pos: [f32; 3], vp_w: u32, vp_h: u32) -> Option<[f32; 2]> {
        let (virtual_w, virtual_h) = self.active_virtual_resolution();
        let (vp, _) = self.world.camera.view_proj_offset(
            virtual_w,
            virtual_h,
            self.world.camera_look_offset,
        );
        let clip = vp * Vec4::new(pos[0], pos[1], pos[2], 1.0);
        if clip.w.abs() < 1e-5 {
            return None;
        }
        let ndc = clip.truncate() / clip.w;
        let uv_virt_x = (ndc.x + 1.0) * 0.5;
        let uv_virt_y = (1.0 - ndc.y) * 0.5;
        let fit = compute_integer_present_fit(
            vp_w.max(1),
            vp_h.max(1),
            virtual_w,
            virtual_h,
            self.world.style.camera.present_scale_mode,
        );
        let u = (uv_virt_x - 0.5) / fit[0].max(1e-5) + 0.5;
        let v = (uv_virt_y - 0.5) / fit[1].max(1e-5) + 0.5;
        Some([u, v])
    }

    /// Unprojects a normalized `[0..1, 0..1]` viewport UV into a world-space 3D ray.
    /// Exact inverse of `project_world_to_uv` (including virtual resolution & integer present fit).
    pub fn screen_uv_to_ray(&self, u: f32, v: f32, vp_w: u32, vp_h: u32) -> Option<ViewportRay> {
        let (virtual_w, virtual_h) = self.active_virtual_resolution();
        let fit = compute_integer_present_fit(
            vp_w.max(1),
            vp_h.max(1),
            virtual_w,
            virtual_h,
            self.world.style.camera.present_scale_mode,
        );
        let uv_virt_x = (u - 0.5) * fit[0] + 0.5;
        let uv_virt_y = (v - 0.5) * fit[1] + 0.5;
        let ndc_x = uv_virt_x * 2.0 - 1.0;
        let ndc_y = 1.0 - uv_virt_y * 2.0;
        let (vp, _) = self.world.camera.view_proj_offset(
            virtual_w,
            virtual_h,
            self.world.camera_look_offset,
        );
        let inv = vp.inverse();
        let near = inv * Vec4::new(ndc_x, ndc_y, 0.0, 1.0);
        let far = inv * Vec4::new(ndc_x, ndc_y, 1.0, 1.0);
        if near.w.abs() < 1e-6 || far.w.abs() < 1e-6 {
            return None;
        }
        let p0 = near.truncate() / near.w;
        let p1 = far.truncate() / far.w;
        let dir = (p1 - p0).normalize_or_zero();
        if dir.length_squared() < 1e-6 {
            return None;
        }
        Some(ViewportRay { origin: p0, dir })
    }

    /// Returns the active Gizmo orthonormal basis `[X, Y, Z]` for `entity_id`
    /// (local rotated axes when `gizmo_local_space` is true, otherwise world axes).
    pub fn entity_gizmo_basis(&self, entity_id: u32) -> [Vec3; 3] {
        if !self.gizmo_local_space {
            return [Vec3::X, Vec3::Y, Vec3::Z];
        }
        let xforms = self.world.resolve_all_world_transforms();
        if let Some(wt) = xforms.get(&entity_id) {
            let q = wt.quat();
            return [
                (q * Vec3::X).normalize_or_zero(),
                (q * Vec3::Y).normalize_or_zero(),
                (q * Vec3::Z).normalize_or_zero(),
            ];
        }
        [Vec3::X, Vec3::Y, Vec3::Z]
    }

    /// Computes a tight world-space AABB `(min, max)` for an entity based on its `.vox`
    /// dimensions or built-in `VoxelPrefab` geometry, rotated and scaled by its `WorldTransform`.
    pub fn entity_world_aabb(&self, entity_id: u32) -> Option<(Vec3, Vec3)> {
        let ent = self.world.entities.iter().find(|e| e.id == entity_id)?;
        let xforms = self.world.resolve_all_world_transforms();
        let wt = xforms
            .get(&entity_id)
            .copied()
            .unwrap_or_else(|| pppixel_core::WorldTransform::from_entity(ent));
        let scale = wt.scale.clamp(0.2, 4.0);

        let (local_min, local_max) = if let Some(model) = self.world.resolve_entity_vox(ent) {
            let vox_m = self.world.style.scale.voxel_world_size();
            let min_x = -model.pivot[0] * vox_m;
            let min_y = -model.pivot[1] * vox_m;
            let min_z = -model.pivot[2] * vox_m;
            let max_x = (model.size[0].max(1) as f32 - model.pivot[0]) * vox_m;
            let max_y = (model.size[1].max(1) as f32 - model.pivot[1]) * vox_m;
            let max_z = (model.size[2].max(1) as f32 - model.pivot[2]) * vox_m;
            (Vec3::new(min_x, min_y, min_z), Vec3::new(max_x, max_y, max_z))
        } else {
            let (hx, h, hz) = match ent.prefab {
                VoxelPrefab::House => (1.15, 2.25, 1.15),
                VoxelPrefab::Tower => (0.85, 3.10, 0.85),
                VoxelPrefab::Tree => (0.85, 2.35, 0.85),
                VoxelPrefab::Mech => (0.85, 2.15, 0.85),
                VoxelPrefab::Pillar => (0.55, 2.10, 0.55),
                VoxelPrefab::Hero => (0.48, 1.45, 0.48),
                VoxelPrefab::Crystal => (0.52, 1.35, 0.52),
                VoxelPrefab::Crate => (0.55, 1.05, 0.55),
            };
            (Vec3::new(-hx, 0.0, -hz), Vec3::new(hx, h, hz))
        };

        let pos = Vec3::from_array(wt.pos);
        let rot = wt.quat();
        let mut wmin = Vec3::splat(f32::INFINITY);
        let mut wmax = Vec3::splat(f32::NEG_INFINITY);
        for ix in 0..2 {
            for iy in 0..2 {
                for iz in 0..2 {
                    let corner = Vec3::new(
                        if ix == 0 { local_min.x } else { local_max.x },
                        if iy == 0 { local_min.y } else { local_max.y },
                        if iz == 0 { local_min.z } else { local_max.z },
                    ) * scale;
                    let wp = pos + rot * corner;
                    wmin = wmin.min(wp);
                    wmax = wmax.max(wp);
                }
            }
        }
        Some((wmin, wmax))
    }

    /// Returns all active entities hit by the viewport ray at `(u, v)`, sorted front-to-back by depth.
    /// Mirrors Godot's `_find_items_at_pos` for accurate AABB picking & click-through cycling.
    pub fn pick_entities_along_ray(&self, u: f32, v: f32, vp_w: u32, vp_h: u32) -> Vec<u32> {
        let Some(ray) = self.screen_uv_to_ray(u, v, vp_w, vp_h) else {
            return Vec::new();
        };
        let mut hits: Vec<(u32, f32)> = Vec::new();
        for ent in &self.world.entities {
            if !ent.active {
                continue;
            }
            if let Some((min, max)) = self.entity_world_aabb(ent.id) {
                if let Some(t) = ray_intersect_aabb(ray, min, max) {
                    hits.push((ent.id, t));
                }
            }
        }
        hits.sort_by(|a, b| a.1.total_cmp(&b.1));
        hits.into_iter().map(|(id, _)| id).collect()
    }

    /// Picks the nearest active entity at normalized viewport UV `(u, v)` using 3D AABB raycasting,
    /// falling back to a tight projected-center radius for tiny/degenerate entities.
    pub fn pick_entity_at_uv(&self, u: f32, v: f32, vp_w: u32, vp_h: u32) -> Option<u32> {
        if let Some(first) = self.pick_entities_along_ray(u, v, vp_w, vp_h).into_iter().next() {
            return Some(first);
        }
        let xforms = self.world.resolve_all_world_transforms();
        let mut best: Option<(u32, f32)> = None;
        for ent in &self.world.entities {
            if !ent.active {
                continue;
            }
            let wpos = xforms.get(&ent.id).map(|wt| wt.pos).unwrap_or(ent.pos);
            let center = [wpos[0], wpos[1] + 0.45, wpos[2]];
            if let Some([eu, ev]) = self.project_world_to_uv(center, vp_w, vp_h) {
                let d = ((eu - u).powi(2) + (ev - v).powi(2)).sqrt();
                if d < 0.045 && best.is_none_or(|(_, bd)| d < bd) {
                    best = Some((ent.id, d));
                }
            }
        }
        best.map(|(id, _)| id)
    }

    /// Applies cumulative gizmo manipulation from drag start values so grid/angle snapping
    /// never stalls on small per-frame mouse deltas and works identically for child entities.
    pub fn apply_gizmo_drag_from_start(
        &mut self,
        entity_id: u32,
        axis: GizmoAxis,
        start_world_pos: [f32; 3],
        start_yaw: f32,
        start_scale: f32,
        accum_world_delta: Vec3,
        accum_px: [f32; 2],
    ) -> bool {
        match self.gizmo_tool {
            GizmoTool::Translate => {
                let mut delta = accum_world_delta;
                if self.gizmo_snap {
                    let step = 0.25f32;
                    if self.gizmo_local_space {
                        let basis = self.entity_gizmo_basis(entity_id);
                        let sx = (delta.dot(basis[0]) / step).round() * step;
                        let sy = (delta.dot(basis[1]) / step).round() * step;
                        let sz = (delta.dot(basis[2]) / step).round() * step;
                        delta = basis[0] * sx + basis[1] * sy + basis[2] * sz;
                    } else {
                        let mut snapped = [
                            start_world_pos[0] + delta.x,
                            (start_world_pos[1] + delta.y).max(0.0),
                            start_world_pos[2] + delta.z,
                        ];
                        match axis {
                            GizmoAxis::X => snapped[0] = (snapped[0] / step).round() * step,
                            GizmoAxis::Y => snapped[1] = ((snapped[1] / step).round() * step).max(0.0),
                            GizmoAxis::Z => snapped[2] = (snapped[2] / step).round() * step,
                            GizmoAxis::XY => {
                                snapped[0] = (snapped[0] / step).round() * step;
                                snapped[1] = ((snapped[1] / step).round() * step).max(0.0);
                            }
                            GizmoAxis::XZ => {
                                snapped[0] = (snapped[0] / step).round() * step;
                                snapped[2] = (snapped[2] / step).round() * step;
                            }
                            GizmoAxis::YZ => {
                                snapped[1] = ((snapped[1] / step).round() * step).max(0.0);
                                snapped[2] = (snapped[2] / step).round() * step;
                            }
                        }
                        return self.set_entity_world_pos(entity_id, snapped);
                    }
                }
                let target = [
                    start_world_pos[0] + delta.x,
                    (start_world_pos[1] + delta.y).max(0.0),
                    start_world_pos[2] + delta.z,
                ];
                self.set_entity_world_pos(entity_id, target)
            }
            GizmoTool::RotateY => {
                let Some(ent) = self.world.entities.iter_mut().find(|e| e.id == entity_id) else {
                    return false;
                };
                let mut yaw = (start_yaw + accum_px[0] * 0.75).rem_euclid(360.0);
                if self.gizmo_snap {
                    yaw = ((yaw / 15.0).round() * 15.0).rem_euclid(360.0);
                }
                ent.yaw_deg = yaw;
                self.dirty = true;
                true
            }
            GizmoTool::Scale => {
                let Some(ent) = self.world.entities.iter_mut().find(|e| e.id == entity_id) else {
                    return false;
                };
                let factor = (1.0 + (accum_px[0] - accum_px[1]) * 0.004).max(0.05);
                let mut scale = (start_scale * factor).clamp(0.2, 4.0);
                if self.gizmo_snap {
                    scale = ((scale * 4.0).round() / 4.0).clamp(0.25, 4.0);
                }
                ent.scale = scale;
                self.dirty = true;
                true
            }
        }
    }

    /// Applies cumulative 3D translation Gizmo manipulation to a selected PointLight.
    pub fn apply_light_gizmo_drag_from_start(
        &mut self,
        light_id: u32,
        axis: GizmoAxis,
        start_pos: [f32; 3],
        accum_world_delta: Vec3,
    ) -> bool {
        let Some(light) = self.world.lights.iter_mut().find(|l| l.id == light_id) else {
            return false;
        };
        let mut target = [
            start_pos[0] + accum_world_delta.x,
            (start_pos[1] + accum_world_delta.y).max(0.1),
            start_pos[2] + accum_world_delta.z,
        ];
        if self.gizmo_snap {
            let step = 0.25f32;
            match axis {
                GizmoAxis::X => target[0] = (target[0] / step).round() * step,
                GizmoAxis::Y => target[1] = ((target[1] / step).round() * step).max(0.1),
                GizmoAxis::Z => target[2] = (target[2] / step).round() * step,
                GizmoAxis::XY => {
                    target[0] = (target[0] / step).round() * step;
                    target[1] = ((target[1] / step).round() * step).max(0.1);
                }
                GizmoAxis::XZ => {
                    target[0] = (target[0] / step).round() * step;
                    target[2] = (target[2] / step).round() * step;
                }
                GizmoAxis::YZ => {
                    target[1] = ((target[1] / step).round() * step).max(0.1);
                    target[2] = (target[2] / step).round() * step;
                }
            }
        }
        light.pos = target;
        self.dirty = true;
        true
    }

    /// Applies an interactive 3D Transform Gizmo drag to the selected entity.
    pub fn apply_gizmo_drag(
        &mut self,
        entity_id: u32,
        axis: GizmoAxis,
        world_delta: Vec3,
        drag_px: [f32; 2],
    ) -> bool {
        let snap_step = if self.gizmo_snap {
            Some(0.25f32)
        } else {
            None
        };
        let Some(ent) = self.world.entities.iter_mut().find(|e| e.id == entity_id) else {
            return false;
        };
        match self.gizmo_tool {
            GizmoTool::Translate => {
                match axis {
                    GizmoAxis::X => ent.pos[0] += world_delta.x,
                    GizmoAxis::Y => ent.pos[1] = (ent.pos[1] + world_delta.y).max(0.0),
                    GizmoAxis::Z => ent.pos[2] += world_delta.z,
                    GizmoAxis::XY => {
                        ent.pos[0] += world_delta.x;
                        ent.pos[1] = (ent.pos[1] + world_delta.y).max(0.0);
                    }
                    GizmoAxis::XZ => {
                        ent.pos[0] += world_delta.x;
                        ent.pos[2] += world_delta.z;
                    }
                    GizmoAxis::YZ => {
                        ent.pos[1] = (ent.pos[1] + world_delta.y).max(0.0);
                        ent.pos[2] += world_delta.z;
                    }
                }
                if let Some(step) = snap_step {
                    ent.pos[0] = (ent.pos[0] / step).round() * step;
                    ent.pos[1] = (ent.pos[1] / step).round() * step;
                    ent.pos[2] = (ent.pos[2] / step).round() * step;
                }
            }
            GizmoTool::RotateY => {
                ent.yaw_deg = (ent.yaw_deg + drag_px[0] * 0.75).rem_euclid(360.0);
                if self.gizmo_snap {
                    ent.yaw_deg = (ent.yaw_deg / 15.0).round() * 15.0;
                }
            }
            GizmoTool::Scale => {
                let factor = 1.0 + (drag_px[0] - drag_px[1]) * 0.004;
                ent.scale = (ent.scale * factor).clamp(0.2, 4.0);
                if self.gizmo_snap {
                    ent.scale = (ent.scale * 4.0).round() / 4.0;
                }
            }
        }
        self.dirty = true;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_wgsl_shader_kind_routes_v4_particle_shaders() {
        assert_eq!(
            classify_wgsl_shader_kind(Path::new("crates/pppixel-gfx/src/particles_sim.wgsl")),
            HotReloadShaderKind::ParticlesSim
        );
        assert_eq!(
            classify_wgsl_shader_kind(Path::new("crates/pppixel-gfx/src/particles_render.wgsl")),
            HotReloadShaderKind::ParticlesRender
        );
        assert_eq!(
            classify_wgsl_shader_kind(Path::new("crates/pppixel-gfx/src/voxel_gi.wgsl")),
            HotReloadShaderKind::VoxelGi
        );
        assert_eq!(
            classify_wgsl_shader_kind(Path::new("crates/pppixel-gfx/src/pixel_resolve.wgsl")),
            HotReloadShaderKind::PixelResolve
        );
        assert_eq!(
            classify_wgsl_shader_kind(Path::new("crates/pppixel-gfx/src/pixel_ui.wgsl")),
            HotReloadShaderKind::PixelUi
        );
        assert_eq!(
            classify_wgsl_shader_kind(Path::new("crates/pppixel-gfx/src/shaders.wgsl")),
            HotReloadShaderKind::SceneAndPresent
        );
    }

    #[test]
    fn project_world_to_uv_matches_integer_present_fit_and_gizmo_drag_is_1_to_1() {
        let mut session = StudioSession::new_template("arpg");
        session.world.camera.yaw_deg = 37.0;
        session.world.camera.elevation_deg = 41.0;
        session.world.camera.zoom = 1.35;
        session.world.camera.target = [12.0, 14.0];

        let vp_w = 1800u32;
        let vp_h = 1500u32;
        let (virtual_w, virtual_h) = session.active_virtual_resolution();
        let fit = compute_integer_present_fit(
            vp_w,
            vp_h,
            virtual_w,
            virtual_h,
            session.world.style.camera.present_scale_mode,
        );
        assert!(fit[0] > 1.1 && fit[1] > 1.5);

        let test_world = [14.5, 1.2, 11.3];
        let [u, v] = session
            .project_world_to_uv(test_world, vp_w, vp_h)
            .expect("projected uv");
        let sampled_virt_u = (u - 0.5) * fit[0] + 0.5;
        let sampled_virt_v = (v - 0.5) * fit[1] + 0.5;

        let (vp, _) = session.world.camera.view_proj_offset(
            virtual_w,
            virtual_h,
            session.world.camera_look_offset,
        );
        let clip = vp * Vec4::new(test_world[0], test_world[1], test_world[2], 1.0);
        let ndc = clip.truncate() / clip.w;
        let expected_virt_u = (ndc.x + 1.0) * 0.5;
        let expected_virt_v = (1.0 - ndc.y) * 0.5;
        assert!((sampled_virt_u - expected_virt_u).abs() < 1e-5);
        assert!((sampled_virt_v - expected_virt_v).abs() < 1e-5);

        let rect = egui::Rect::from_min_size(egui::Pos2::new(240.0, 44.0), egui::vec2(900.0, 750.0));
        let eid = session.world.entities[0].id;
        let start_pos = session.entity_world_pos(eid).unwrap();
        let anchor = [start_pos[0], start_pos[1] + 0.5, start_pos[2]];
        let [u0, v0] = session.project_world_to_uv(anchor, vp_w, vp_h).unwrap();
        let start_px = egui::Pos2::new(rect.left() + u0 * rect.width(), rect.top() + v0 * rect.height());

        let drag_px = egui::vec2(83.0, -47.0);
        let delta_xz = crate::ui::viewport::solve_screen_delta_on_xz(
            &session,
            rect,
            vp_w,
            vp_h,
            anchor,
            drag_px,
        )
        .expect("xz inversion");
        session.gizmo_snap = false;
        assert!(session.apply_gizmo_drag_from_start(
            eid,
            GizmoAxis::XZ,
            start_pos,
            0.0,
            1.0,
            Vec3::new(delta_xz[0], 0.0, delta_xz[1]),
            [drag_px.x, drag_px.y],
        ));
        let new_pos = session.entity_world_pos(eid).unwrap();
        let [u1, v1] = session
            .project_world_to_uv([new_pos[0], new_pos[1] + 0.5, new_pos[2]], vp_w, vp_h)
            .unwrap();
        let end_px = egui::Pos2::new(rect.left() + u1 * rect.width(), rect.top() + v1 * rect.height());
        let err = (end_px - (start_px + drag_px)).length();
        assert!(err < 1e-2, "expected 1:1 gizmo/entity pixel match, got err={err}");

        session.gizmo_snap = true;
        let snap_start = [10.0, 0.0, 10.0];
        let mut accum = Vec3::ZERO;
        for _ in 0..10 {
            accum.x += 0.04;
            session.apply_gizmo_drag_from_start(
                eid,
                GizmoAxis::X,
                snap_start,
                0.0,
                1.0,
                accum,
                [0.0, 0.0],
            );
        }
        let snapped_pos = session.entity_world_pos(eid).unwrap();
        assert!(
            (snapped_pos[0] - 10.5).abs() < 1e-4,
            "expected snapped X=10.5, got {}",
            snapped_pos[0]
        );
    }

    #[test]
    fn godot_viewport_ray_constant_gizmo_size_local_axes_and_aabb_depth_picking() {
        let mut session = StudioSession::new_template("arpg");
        session.world.camera.yaw_deg = 45.0;
        session.world.camera.elevation_deg = 40.0;
        session.world.camera.target = [10.0, 10.0];
        let vp_w = 1600u32;
        let vp_h = 1100u32;
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 550.0));

        // 1. project_world_to_uv <-> screen_uv_to_ray exact roundtrip
        let p = Vec3::new(11.7, 1.35, 9.2);
        let [u, v] = session
            .project_world_to_uv(p.to_array(), vp_w, vp_h)
            .unwrap();
        let ray = session.screen_uv_to_ray(u, v, vp_w, vp_h).unwrap();
        let closest_t = (p - ray.origin).dot(ray.dir);
        let closest_pt = ray.origin + ray.dir * closest_t;
        assert!(
            (closest_pt - p).length() < 1e-3,
            "ray must pass through projected world point"
        );

        // 2. Constant screen-space Gizmo axis length across zoom levels (0.5x vs 2.4x)
        let anchor = [10.0, 1.0, 10.0];
        let measure_px = |sess: &StudioSession| {
            let len = crate::ui::viewport::compute_constant_screen_axis_len(
                sess, rect, vp_w, vp_h, anchor,
            );
            let yaw = sess.world.camera.yaw_deg.to_radians();
            let cam_right = Vec3::new(yaw.cos(), 0.0, -yaw.sin());
            let [u0, v0] = sess.project_world_to_uv(anchor, vp_w, vp_h).unwrap();
            let [u1, v1] = sess
                .project_world_to_uv(
                    (Vec3::from_array(anchor) + cam_right * len).to_array(),
                    vp_w,
                    vp_h,
                )
                .unwrap();
            egui::vec2((u1 - u0) * rect.width(), (v1 - v0) * rect.height()).length()
        };
        session.world.camera.zoom = 0.55;
        let px_far = measure_px(&session);
        session.world.camera.zoom = 2.4;
        let px_near = measure_px(&session);
        assert!((px_far - 70.0).abs() < 1.0, "px_far={px_far}");
        assert!((px_near - 70.0).abs() < 1.0, "px_near={px_near}");

        // 3. Local-space basis rotates with entity yaw + XY/YZ/XZ plane ray hits
        let eid = session.world.entities[0].id;
        session.world.entities[0].yaw_deg = 90.0;
        session.gizmo_local_space = true;
        let local_basis = session.entity_gizmo_basis(eid);
        assert!(local_basis[0].dot(Vec3::X).abs() < 1e-3);
        assert!(local_basis[0].z.abs() > 0.99);
        let hit_xy = ray_intersect_plane(ray, p, local_basis[2]).unwrap();
        assert!((hit_xy - p).length() < 1e-3);
        let param_x = ray_closest_param_on_axis(ray, p, local_basis[0]).unwrap();
        assert!(param_x.abs() < 1e-3);

        // 4. 3D AABB ray picking orders front entity before occluded back entity
        session.world.entities.clear();
        let cam_dir = ray.dir;
        let back_pos = Vec3::new(10.0, 0.0, 10.0);
        let front_pos = back_pos - cam_dir * 2.0;
        let front_id = session.world.add_entity(
            "FrontBox",
            VoxelPrefab::Crate,
            front_pos.x,
            front_pos.z,
            0.0,
            1.0,
            "prop",
        );
        if let Some(ent) = session.world.entities.iter_mut().find(|e| e.id == front_id) {
            ent.pos[1] = front_pos.y;
        }
        let back_id = session.world.add_entity(
            "BackTower",
            VoxelPrefab::Tower,
            back_pos.x,
            back_pos.z,
            0.0,
            1.5,
            "prop",
        );
        let [pu, pv] = session
            .project_world_to_uv([back_pos.x, 0.5, back_pos.z], vp_w, vp_h)
            .unwrap();
        let hits = session.pick_entities_along_ray(pu, pv, vp_w, vp_h);
        assert_eq!(hits.first().copied(), Some(front_id));
        assert!(hits.contains(&back_id));

        // 5. PointLight 3D Gizmo translation + snap
        let lid = session.spawn_point_light();
        let start_lpos = session
            .world
            .lights
            .iter()
            .find(|l| l.id == lid)
            .unwrap()
            .pos;
        session.gizmo_snap = true;
        assert!(session.apply_light_gizmo_drag_from_start(
            lid,
            GizmoAxis::XY,
            start_lpos,
            Vec3::new(0.62, 0.88, 0.0),
        ));
        let moved_lpos = session
            .world
            .lights
            .iter()
            .find(|l| l.id == lid)
            .unwrap()
            .pos;
        assert!(((moved_lpos[0] * 4.0).fract()).abs() < 1e-4);
        assert!(((moved_lpos[1] * 4.0).fract()).abs() < 1e-4);
    }

    #[test]
    fn godot_hierarchy_reparent_cycle_guard_rename_and_safe_delete() {
        let mut session = StudioSession::new_template("arpg");
        session.world.entities.clear();

        let parent_id = session.world.add_entity(
            "RootHouse",
            VoxelPrefab::House,
            4.0,
            6.0,
            0.0,
            1.0,
            "building",
        );
        let child_id = session.world.add_entity(
            "SideCrate",
            VoxelPrefab::Crate,
            7.0,
            8.0,
            0.0,
            1.0,
            "prop",
        );

        // 1. Reparent preserves world-space position (keep_global_transform)
        let world_before = session.entity_world_pos(child_id).unwrap();
        session
            .reparent_entity(child_id, Some(parent_id))
            .expect("reparent child under parent");
        let world_after = session.entity_world_pos(child_id).unwrap();
        for i in 0..3 {
            assert!((world_after[i] - world_before[i]).abs() < 1e-4);
        }
        let local_after = session
            .world
            .entities
            .iter()
            .find(|e| e.id == child_id)
            .unwrap()
            .pos;
        assert!((local_after[0] - 3.0).abs() < 1e-4);
        assert!((local_after[2] - 2.0).abs() < 1e-4);

        // 2. Cycle guard blocks self-parenting and ancestor->descendant cycles
        assert!(session.would_create_cycle(parent_id, parent_id));
        assert!(session.would_create_cycle(parent_id, child_id));
        assert!(session.reparent_entity(parent_id, Some(child_id)).is_err());

        // 3. Spawn child prefab directly under child_id (3-level tree)
        let grand_id = session
            .spawn_child_prefab(child_id, VoxelPrefab::Crystal)
            .expect("spawn grandchild");
        assert!(session.would_create_cycle(parent_id, grand_id));
        assert_eq!(session.world.selected_entity, Some(grand_id));

        // 4. Rename entity & light with Undo
        assert!(session.rename_entity(grand_id, "MagicCrystal".to_string()));
        assert!(!session.rename_entity(grand_id, "   ".to_string()));
        assert_eq!(
            session
                .world
                .entities
                .iter()
                .find(|e| e.id == grand_id)
                .unwrap()
                .name,
            "MagicCrystal"
        );
        session.undo();
        assert_ne!(
            session
                .world
                .entities
                .iter()
                .find(|e| e.id == grand_id)
                .unwrap()
                .name,
            "MagicCrystal"
        );

        // 5. Deleting a parent safely detaches its children to root preserving world position
        let child_world_before_del = session.entity_world_pos(child_id).unwrap();
        session.delete_entity_by_id(parent_id);
        let child_ent = session
            .world
            .entities
            .iter()
            .find(|e| e.id == child_id)
            .expect("child must survive parent deletion");
        assert_eq!(child_ent.parent_id, None);
        for i in 0..3 {
            assert!((child_ent.pos[i] - child_world_before_del[i]).abs() < 1e-4);
        }
    }
}
