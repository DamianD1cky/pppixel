
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use glam::{Vec3, Vec4};
use pppixel_core::{
    PointLight, ProjectManifest, ProjectSceneEntry, StyleDna, VoxelModel, VoxelPrefab, World,
    FIXED_PHYSICS_DT,
};
use pppixel_gfx::{HotReloadShaderKind, PixelRenderer};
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
    XZ,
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
            self.push_undo(format!("Delete entity #{eid}"));
            self.world.selected_entity = None;
            self.world.entities.retain(|e| e.id != eid);
            self.dirty = true;
            self.last_status = format!("Deleted entity #{eid}");
        } else if let Some(lid) = self.world.selected_light {
            self.push_undo(format!("Delete light #{lid}"));
            self.world.selected_light = None;
            self.world.lights.retain(|l| l.id != lid);
            self.dirty = true;
            self.last_status = format!("Deleted light #{lid}");
        }
    }

    /// Projects a world-space point into normalized `[0..1, 0..1]` viewport UV coordinates.
    pub fn project_world_to_uv(&self, pos: [f32; 3], vp_w: u32, vp_h: u32) -> Option<[f32; 2]> {
        let (vp, _) = self.world.camera.view_proj(vp_w.max(1), vp_h.max(1));
        let clip = vp * Vec4::new(pos[0], pos[1], pos[2], 1.0);
        if clip.w.abs() < 1e-5 {
            return None;
        }
        let ndc = clip.truncate() / clip.w;
        Some([(ndc.x + 1.0) * 0.5, (1.0 - ndc.y) * 0.5])
    }

    /// Picks the nearest active entity to normalized viewport UV `(u, v)` within `max_uv_dist`.
    pub fn pick_entity_at_uv(&self, u: f32, v: f32, vp_w: u32, vp_h: u32) -> Option<u32> {
        let mut best: Option<(u32, f32)> = None;
        for ent in &self.world.entities {
            if !ent.active {
                continue;
            }
            let center = [ent.pos[0], ent.pos[1] + 0.45, ent.pos[2]];
            if let Some([eu, ev]) = self.project_world_to_uv(center, vp_w, vp_h) {
                let d = ((eu - u).powi(2) + (ev - v).powi(2)).sqrt();
                if d < 0.06 && best.is_none_or(|(_, bd)| d < bd) {
                    best = Some((ent.id, d));
                }
            }
        }
        best.map(|(id, _)| id)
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
                    GizmoAxis::XZ => {
                        ent.pos[0] += world_delta.x;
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
}
