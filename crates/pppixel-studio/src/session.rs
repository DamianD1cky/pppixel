use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use glam::Vec2;
use pppixel_cli::bake_cmd::bake_project_sources;
use pppixel_core::{
    pick_entity_at_stage_px, Collider2D, EngineResult, EntityPlacement, OceanSurfaceConfig,
    SceneDocument, SpatialHashGrid2D, TimeOfDay, ViewportTransform, WaterZone25D, WorldPos25D,
};
use pppixel_runtime::{ProjectSource, ProjectStore, RuntimeEngine};

const LOG_RING_CAPACITY: usize = 256;
const UNDO_STACK_LIMIT: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone)]
pub struct StudioLogEntry {
    pub level: LogLevel,
    pub category: String,
    pub message: String,
}

/// Fixed-capacity structured log buffer ensuring baker, script, and hot-reload errors are never swallowed.
#[derive(Debug, Clone)]
pub struct LogRingBuffer {
    entries: VecDeque<StudioLogEntry>,
}

impl Default for LogRingBuffer {
    fn default() -> Self {
        Self {
            entries: VecDeque::with_capacity(LOG_RING_CAPACITY),
        }
    }
}

impl LogRingBuffer {
    pub fn push(&mut self, level: LogLevel, category: impl Into<String>, message: impl Into<String>) {
        if self.entries.len() >= LOG_RING_CAPACITY {
            self.entries.pop_front();
        }
        let cat = category.into();
        let msg = message.into();
        match level {
            LogLevel::Info => tracing::info!(category = %cat, "{msg}"),
            LogLevel::Warn => tracing::warn!(category = %cat, "{msg}"),
            LogLevel::Error => tracing::error!(category = %cat, "{msg}"),
        }
        self.entries.push_back(StudioLogEntry {
            level,
            category: cat,
            message: msg,
        });
    }

    pub fn entries(&self) -> &VecDeque<StudioLogEntry> {
        &self.entries
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

/// Incremental reversible scene edit command replacing legacy full-`World.clone()` Undo snapshots.
#[derive(Debug, Clone, PartialEq)]
pub enum SceneCommand {
    MoveEntity {
        stable_id: u32,
        before: WorldPos25D,
        after: WorldPos25D,
    },
    AddEntity {
        stable_id: u32,
        placement: EntityPlacement,
    },
    RemoveEntity {
        stable_id: u32,
        removed: EntityPlacement,
    },
    SetTimeOfDay {
        before: TimeOfDay,
        after: TimeOfDay,
    },
    RenameEntity {
        stable_id: u32,
        before: String,
        after: String,
    },
    SetCollider {
        stable_id: u32,
        before: Collider2D,
        after: Collider2D,
    },
    AddWaterZone {
        zone_id: u32,
        zone: WaterZone25D,
    },
    RemoveWaterZone {
        zone_id: u32,
        removed: WaterZone25D,
    },
    SetWaterOcean {
        zone_id: u32,
        before: OceanSurfaceConfig,
        after: OceanSurfaceConfig,
    },
}

impl SceneCommand {
    pub fn apply(&self, doc: &mut SceneDocument) -> bool {
        match self {
            Self::MoveEntity {
                stable_id, after, ..
            } => {
                if let Some(p) = doc.placements.get_mut(stable_id) {
                    p.pos = *after;
                    return true;
                }
                false
            }
            Self::AddEntity {
                stable_id,
                placement,
            } => {
                doc.placements.insert(*stable_id, placement.clone());
                true
            }
            Self::RemoveEntity { stable_id, .. } => doc.placements.remove(stable_id).is_some(),
            Self::SetTimeOfDay { after, .. } => {
                doc.style_dna.time_of_day = *after;
                true
            }
            Self::RenameEntity {
                stable_id, after, ..
            } => {
                if let Some(p) = doc.placements.get_mut(stable_id) {
                    p.name = after.clone();
                    return true;
                }
                false
            }
            Self::SetCollider {
                stable_id, after, ..
            } => {
                if let Some(p) = doc.placements.get_mut(stable_id) {
                    p.collider = *after;
                    return true;
                }
                false
            }
            Self::AddWaterZone { zone_id, zone } => {
                doc.water_zones.insert(*zone_id, zone.clone());
                true
            }
            Self::RemoveWaterZone { zone_id, .. } => doc.water_zones.remove(zone_id).is_some(),
            Self::SetWaterOcean { zone_id, after, .. } => {
                if let Some(zone) = doc.water_zones.get_mut(zone_id) {
                    zone.ocean = after.sanitized();
                    return true;
                }
                false
            }
        }
    }

    fn requires_sim_reset(&self) -> bool {
        !matches!(
            self,
            Self::SetTimeOfDay { .. }
                | Self::AddWaterZone { .. }
                | Self::RemoveWaterZone { .. }
                | Self::SetWaterOcean { .. }
        )
    }

    pub fn inverse(&self) -> Self {
        match self {
            Self::MoveEntity {
                stable_id,
                before,
                after,
            } => Self::MoveEntity {
                stable_id: *stable_id,
                before: *after,
                after: *before,
            },
            Self::AddEntity {
                stable_id,
                placement,
            } => Self::RemoveEntity {
                stable_id: *stable_id,
                removed: placement.clone(),
            },
            Self::RemoveEntity { stable_id, removed } => Self::AddEntity {
                stable_id: *stable_id,
                placement: removed.clone(),
            },
            Self::SetTimeOfDay { before, after } => Self::SetTimeOfDay {
                before: *after,
                after: *before,
            },
            Self::RenameEntity {
                stable_id,
                before,
                after,
            } => Self::RenameEntity {
                stable_id: *stable_id,
                before: after.clone(),
                after: before.clone(),
            },
            Self::SetCollider {
                stable_id,
                before,
                after,
            } => Self::SetCollider {
                stable_id: *stable_id,
                before: *after,
                after: *before,
            },
            Self::AddWaterZone { zone_id, zone } => Self::RemoveWaterZone {
                zone_id: *zone_id,
                removed: zone.clone(),
            },
            Self::RemoveWaterZone { zone_id, removed } => Self::AddWaterZone {
                zone_id: *zone_id,
                zone: removed.clone(),
            },
            Self::SetWaterOcean {
                zone_id,
                before,
                after,
            } => Self::SetWaterOcean {
                zone_id: *zone_id,
                before: after.clone(),
                after: before.clone(),
            },
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ReloadSummary {
    pub changed_files: usize,
    pub scripts_reloaded: bool,
    pub scene_reloaded: bool,
    pub assets_reloaded: bool,
    pub gpu_reupload_needed: bool,
}

/// Lightweight 2.5D Studio session owning `ProjectStore`, `RuntimeEngine`, incremental Undo/Redo,
/// and structured `LogRingBuffer`.
pub struct StudioSession {
    pub project_root: PathBuf,
    pub store: ProjectStore,
    pub engine: RuntimeEngine,
    pub selected_entity_id: Option<u32>,
    pub selected_water_zone_id: Option<u32>,
    pub playing: bool,
    pub dirty: bool,
    pub external_conflict: bool,
    pub show_colliders: bool,
    pub drag_origin: Option<(u32, WorldPos25D)>,
    pub collider_drag_origin: Option<(u32, Collider2D)>,
    pub ocean_drag_origin: Option<(u32, OceanSurfaceConfig)>,
    pub rename_buffer: Option<(u32, String)>,
    pub logs: LogRingBuffer,
    undo_stack: Vec<SceneCommand>,
    redo_stack: Vec<SceneCommand>,
    spatial_grid: SpatialHashGrid2D,
}

impl StudioSession {
    pub fn open(project_root: impl AsRef<Path>) -> EngineResult<Self> {
        let root = project_root.as_ref().to_path_buf();
        let mut store = ProjectStore::open(&root)?;
        let _ = store.scan_changes(None)?;
        let engine = RuntimeEngine::load_from_source(&ProjectSource::Directory(root.clone()), 42)?;
        let selected_entity_id = engine.scene.placements.keys().next().copied();
        let selected_water_zone_id = engine.scene.water_zones.keys().next().copied();
        let mut logs = LogRingBuffer::default();
        logs.push(
            LogLevel::Info,
            "studio",
            format!(
                "opened project '{}' (scene '{}', rev {})",
                engine.project.project_name,
                engine.scene.metadata.name,
                engine.scene.metadata.revision
            ),
        );
        Ok(Self {
            project_root: root,
            store,
            engine,
            selected_entity_id,
            selected_water_zone_id,
            playing: false,
            dirty: false,
            external_conflict: false,
            show_colliders: false,
            drag_origin: None,
            collider_drag_origin: None,
            ocean_drag_origin: None,
            rename_buffer: None,
            logs,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            spatial_grid: SpatialHashGrid2D::new(2.0),
        })
    }

    pub fn apply_command(&mut self, cmd: SceneCommand) {
        if cmd.apply(&mut self.engine.scene) {
            if cmd.requires_sim_reset() {
                self.sync_sim_from_scene();
            } else {
                self.engine.sync_scene_caches();
            }
            self.ensure_valid_water_selection();
            if self.undo_stack.len() >= UNDO_STACK_LIMIT {
                self.undo_stack.remove(0);
            }
            self.undo_stack.push(cmd);
            self.redo_stack.clear();
            self.dirty = true;
        }
    }

    pub fn undo(&mut self) -> bool {
        let Some(cmd) = self.undo_stack.pop() else {
            return false;
        };
        let inv = cmd.inverse();
        if inv.apply(&mut self.engine.scene) {
            if inv.requires_sim_reset() {
                self.sync_sim_from_scene();
            } else {
                self.engine.sync_scene_caches();
            }
            self.ensure_valid_water_selection();
            self.redo_stack.push(cmd);
            self.dirty = true;
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        let Some(cmd) = self.redo_stack.pop() else {
            return false;
        };
        if cmd.apply(&mut self.engine.scene) {
            if cmd.requires_sim_reset() {
                self.sync_sim_from_scene();
            } else {
                self.engine.sync_scene_caches();
            }
            self.ensure_valid_water_selection();
            self.undo_stack.push(cmd);
            self.dirty = true;
            true
        } else {
            false
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn next_stable_id(&self) -> u32 {
        self.engine
            .scene
            .placements
            .keys()
            .next_back()
            .copied()
            .unwrap_or(0)
            + 1
    }

    pub fn next_water_zone_id(&self) -> u32 {
        self.engine
            .scene
            .water_zones
            .keys()
            .next_back()
            .copied()
            .unwrap_or(0)
            + 1
    }

    /// Updates a water zone's ocean config in-place for live viewport preview during slider drag
    /// without pushing an undo snapshot or resetting simulation playback time.
    pub fn preview_water_ocean(&mut self, zone_id: u32, ocean: OceanSurfaceConfig) {
        if let Some(zone) = self.engine.scene.water_zones.get_mut(&zone_id) {
            zone.ocean = ocean.sanitized();
            self.engine.sync_scene_caches();
        }
    }

    fn ensure_valid_water_selection(&mut self) {
        if let Some(zid) = self.selected_water_zone_id {
            if !self.engine.scene.water_zones.contains_key(&zid) {
                self.selected_water_zone_id = self.engine.scene.water_zones.keys().next().copied();
            }
        } else {
            self.selected_water_zone_id = self.engine.scene.water_zones.keys().next().copied();
        }
    }

    pub fn save_scene(&mut self) -> EngineResult<u64> {
        let expected = Some(self.engine.scene.metadata.revision);
        let scene_rel = self.engine.scene_rel_path.clone();
        let new_rev = self
            .store
            .save_scene(&scene_rel, &mut self.engine.scene, expected)?;
        self.dirty = false;
        self.external_conflict = false;
        self.logs.push(
            LogLevel::Info,
            "store",
            format!("saved '{scene_rel}' atomically (revision {new_rev})"),
        );
        Ok(new_rev)
    }

    /// Discards local unsaved scene edits and reloads the external on-disk revision cleanly.
    pub fn force_reload_external_scene(&mut self) -> EngineResult<()> {
        let scene_rel = self.engine.scene_rel_path.clone();
        let doc = self.store.load_scene(&scene_rel)?;
        self.engine.scene = doc;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.drag_origin = None;
        self.collider_drag_origin = None;
        self.ocean_drag_origin = None;
        self.rename_buffer = None;
        self.dirty = false;
        self.external_conflict = false;
        self.sync_sim_from_scene();
        self.ensure_valid_water_selection();
        self.logs.push(
            LogLevel::Info,
            "scene",
            format!(
                "reloaded external scene '{scene_rel}' (rev {}), cleared local Undo stack",
                self.engine.scene.metadata.revision
            ),
        );
        Ok(())
    }

    /// Resets simulation world back to the scene baseline and re-invokes `on_init`.
    pub fn reset_simulation(&mut self) {
        self.playing = false;
        self.sync_sim_from_scene();
    }

    /// CPU pixel-accurate entity picking via `pppixel_core::pick_entity_at_stage_px`.
    pub fn pick_at_stage_px(&mut self, stage_px: Vec2, viewport: &ViewportTransform) -> Option<u32> {
        self.spatial_grid.rebuild_from_world(
            &self.engine.sim,
            &self.engine.registry,
            viewport.config.pixels_per_unit,
        );
        let hit = pick_entity_at_stage_px(
            stage_px,
            viewport,
            &self.spatial_grid,
            &self.engine.sim,
            &self.engine.registry,
        )?;
        self.selected_entity_id = Some(hit.stable_id);
        Some(hit.stable_id)
    }

    /// SHA-256 content-diffed Keep-Last-Good hot reload for Luau scripts, scenes, and baked assets.
    pub fn poll_hot_reload(&mut self) -> ReloadSummary {
        let mut summary = ReloadSummary::default();
        let changed = match self.store.scan_changes(None) {
            Ok(list) => list,
            Err(err) => {
                self.logs.push(
                    LogLevel::Error,
                    "hot_reload",
                    format!("failed to scan project changes: {err}"),
                );
                return summary;
            }
        };
        if changed.is_empty() {
            return summary;
        }
        summary.changed_files = changed.len();

        let mut want_scripts = false;
        let mut want_scene = false;
        let mut want_assets = false;
        let mut want_rebake = false;
        for c in &changed {
            if c.rel_path.starts_with("scripts/") {
                want_scripts = true;
            } else if c.rel_path == self.engine.scene_rel_path {
                want_scene = true;
            } else if c.rel_path.starts_with("assets/sources/") {
                want_rebake = true;
            } else if c.rel_path.starts_with("assets/baked/") {
                want_assets = true;
            }
        }

        if want_rebake {
            match bake_project_sources(&self.project_root) {
                Ok(rep) => {
                    want_assets = true;
                    let _ = self.store.scan_changes(None);
                    self.logs.push(
                        LogLevel::Info,
                        "baker",
                        format!(
                            "auto-rebaked {} asset(s) ({} atlas page(s), {} swatches)",
                            rep.baked_assets, rep.atlas_pages, rep.swatch_slots
                        ),
                    );
                }
                Err(err) => {
                    self.logs.push(
                        LogLevel::Error,
                        "baker",
                        format!("source rebake failed (kept last good): {err}"),
                    );
                }
            }
        }

        if want_scripts {
            let rep = self.engine.reload_scripts_from_project(&self.project_root);
            if rep.ok {
                summary.scripts_reloaded = true;
                self.logs.push(
                    LogLevel::Info,
                    "script",
                    format!(
                        "hot-reloaded {} Luau module(s) in {:.2} ms",
                        rep.loaded_modules.len(),
                        rep.reload_ms
                    ),
                );
            } else {
                let msg = rep
                    .error
                    .map(|e| e.message)
                    .unwrap_or_else(|| "unknown Luau reload error".to_string());
                self.logs.push(
                    LogLevel::Error,
                    "script",
                    format!(
                        "Luau reload failed (kept_last_good={}): {msg}",
                        rep.kept_last_good
                    ),
                );
            }
        }

        if want_scene {
            let scene_rel = self.engine.scene_rel_path.clone();
            if self.dirty {
                self.external_conflict = true;
                self.logs.push(
                    LogLevel::Warn,
                    "scene",
                    format!(
                        "external edit detected on '{scene_rel}' while local unsaved edits exist; click 'Reload External' or resolve on Save"
                    ),
                );
            } else {
                match self.store.load_scene(&scene_rel) {
                    Ok(doc) => {
                        self.engine.scene = doc;
                        self.undo_stack.clear();
                        self.redo_stack.clear();
                        self.drag_origin = None;
                        self.collider_drag_origin = None;
                        self.ocean_drag_origin = None;
                        self.rename_buffer = None;
                        self.external_conflict = false;
                        self.sync_sim_from_scene();
                        self.ensure_valid_water_selection();
                        summary.scene_reloaded = true;
                        self.logs.push(
                            LogLevel::Info,
                            "scene",
                            format!(
                                "reloaded external scene change '{scene_rel}' (rev {}), cleared Undo history",
                                self.engine.scene.metadata.revision
                            ),
                        );
                    }
                    Err(err) => {
                        self.logs.push(
                            LogLevel::Error,
                            "scene",
                            format!("rejected external scene '{scene_rel}' (kept last good): {err}"),
                        );
                    }
                }
            }
        }

        if want_assets {
            match self.store.load_baked_bundle() {
                Ok(bundle) => {
                    self.engine.registry = bundle.registry;
                    self.engine.anim_sets = bundle.anim_sets;
                    self.engine.atlas_pages = bundle.pages;
                    self.sync_sim_from_scene();
                    summary.assets_reloaded = true;
                    summary.gpu_reupload_needed = true;
                    self.logs.push(
                        LogLevel::Info,
                        "baker",
                        format!(
                            "reloaded baked bundle ({} assets, {} atlas pages)",
                            self.engine.registry.by_key.len(),
                            self.engine.atlas_pages.len()
                        ),
                    );
                }
                Err(err) => {
                    self.logs.push(
                        LogLevel::Error,
                        "baker",
                        format!("failed to reload baked bundle (kept last good): {err}"),
                    );
                }
            }
        }

        summary
    }

    fn sync_sim_from_scene(&mut self) {
        let mut sim = pppixel_core::SimWorld::from_scene(&self.engine.scene, self.engine.seed);
        for ent in sim.entities.values_mut() {
            if let Ok((id, _)) = self.engine.registry.get_by_key(&ent.asset_key) {
                ent.asset_id = Some(id);
            }
        }
        self.engine.sim = sim;
        self.engine.time_sec = 0.0;
        self.engine.ui_state = Default::default();
        self.engine.sync_scene_caches();
        if let Err(err) = self.engine.call_init() {
            self.logs.push(
                LogLevel::Error,
                "script",
                format!("on_init failed after scene reset: {err}"),
            );
        }
    }
}
