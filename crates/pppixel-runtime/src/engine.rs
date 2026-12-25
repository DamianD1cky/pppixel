use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use glam::Vec2;
use pppixel_core::{
    colliders_overlap, resolve_circle_against_tilemap, ActiveHitbox, AnimAssetSet, AnimFrameEvent,
    AssetRegistry, BodyKind, Collider2D, EngineError, EngineResult, ErrorStage, Facing8,
    InputAction, InputFrame, ParticleBurst25D, PointLight25D, ProjectManifestV5, SceneDocument,
    SimSaveSnapshot, SimWorld, UiIntent, ViewportTransform, WaterZone25D,
};
use pppixel_gfx::{
    DebugViewMode, FrameTelemetry, NineSliceStyle, RenderFrameInput, Renderer25D, UiNode,
};
use pppixel_script::{
    AppliedSideEffects, CommandBuffer, LuauScriptHost, SaveCmd, ScriptHost, ScriptReloadReport,
    UiCmd, DEFAULT_WATCHDOG_LIMIT_MS,
};
use serde::{Deserialize, Serialize};

use crate::store::{LoadedAtlasPage, LoadedBakedBundle, ProjectSource};

pub const FIXED_DT_SEC: f32 = 1.0 / 60.0;
pub const FIXED_DT_MS: u32 = 16;
static SAVE_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Default)]
pub struct ActiveDialogue {
    pub speaker: String,
    pub body: String,
}

#[derive(Debug, Clone)]
pub struct ActiveToast {
    pub text: String,
    pub remaining_sec: f32,
}

/// Deterministic HUD / dialogue / toast state populated by `UiCmd` commands and rendered at native
/// physical window resolution by `NativeUiPass`.
#[derive(Debug, Clone, Default)]
pub struct RuntimeUiState {
    pub hud_slots: BTreeMap<String, String>,
    pub dialogue: Option<ActiveDialogue>,
    pub toast: Option<ActiveToast>,
    pub menu_open: bool,
}

impl RuntimeUiState {
    pub fn apply_ui_cmds(&mut self, cmds: &[UiCmd]) {
        for cmd in cmds {
            match cmd {
                UiCmd::SetHudSlot { key, value } => {
                    self.hud_slots.insert(key.clone(), value.clone());
                }
                UiCmd::ShowToast { text, duration_sec } => {
                    self.toast = Some(ActiveToast {
                        text: text.clone(),
                        remaining_sec: duration_sec.max(0.25),
                    });
                }
                UiCmd::ShowDialogue { speaker, body } => {
                    self.dialogue = Some(ActiveDialogue {
                        speaker: speaker.clone(),
                        body: body.clone(),
                    });
                }
                UiCmd::ClearDialogue => {
                    self.dialogue = None;
                }
            }
        }
    }

    pub fn tick(&mut self, dt_sec: f32) {
        if let Some(toast) = &mut self.toast {
            toast.remaining_sec -= dt_sec;
            if toast.remaining_sec <= 0.0 {
                self.toast = None;
            }
        }
    }

    /// Builds declarative `UiNode` roots (top-left ARPG status bar, dialogue box, toast banner).
    pub fn build_ui_nodes(&self, sim: &SimWorld, window_size: [u32; 2]) -> Vec<UiNode> {
        let mut roots = Vec::new();
        let win_w = window_size[0] as i32;
        let win_h = window_size[1] as i32;

        let player_hp = sim
            .stable_index
            .values()
            .find_map(|&eid| {
                let ent = sim.entities.get(eid)?;
                if ent.is_player {
                    sim.combat_states.get(eid).map(|c| (c.hp, c.max_hp))
                } else {
                    None
                }
            })
            .unwrap_or((100, 100));

        let hp_frac = if player_hp.1 > 0 {
            (player_hp.0.max(0) as f32 / player_hp.1 as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };

        let mut hud_panel = UiNode::panel("arpg_hud", NineSliceStyle::default());
        hud_panel.width_px = Some(300.0);
        hud_panel.screen_offset = Some([18, 16]);
        hud_panel.padding_px = 10.0;
        hud_panel.gap_px = 6.0;

        let title = self
            .hud_slots
            .get("title")
            .cloned()
            .unwrap_or_else(|| "海港巡逻 · ARPG".to_string());
        hud_panel.children.push(UiNode::label(
            "hud_title",
            title,
            18,
            [246, 232, 198, 255],
        ));
        hud_panel.children.push(UiNode::label(
            "hud_hp_text",
            format!("生命 HP {}/{}", player_hp.0.max(0), player_hp.1.max(1)),
            14,
            [236, 212, 196, 255],
        ));
        hud_panel.children.push(UiNode::progress_bar(
            "hud_hp_bar",
            260.0,
            14.0,
            hp_frac,
            [208, 56, 56, 255],
        ));
        for (k, v) in &self.hud_slots {
            if k == "title" || k.starts_with("equip_") {
                continue;
            }
            hud_panel.children.push(UiNode::label(
                format!("hud_slot_{k}"),
                format!("{k}: {v}"),
                14,
                [214, 224, 236, 255],
            ));
        }
        roots.push(hud_panel);

        let show_equip = match self.hud_slots.get("equip_panel").map(String::as_str) {
            Some("open") => true,
            Some("closed") => false,
            _ => self.menu_open,
        };
        if show_equip {
            let eq_w = 276;
            let mut eq_panel = UiNode::panel("equipment_panel", NineSliceStyle::default());
            eq_panel.width_px = Some(eq_w as f32);
            eq_panel.screen_offset = Some([(win_w - eq_w - 18).max(16), 16]);
            eq_panel.padding_px = 10.0;
            eq_panel.gap_px = 5.0;
            eq_panel.children.push(UiNode::label(
                "equip_title",
                "装备栏 · 海港守备",
                16,
                [246, 220, 148, 255],
            ));
            let weapon = self
                .hud_slots
                .get("equip_weapon")
                .cloned()
                .unwrap_or_else(|| "主手: 港卫精钢剑 (+18 攻)".to_string());
            let armor = self
                .hud_slots
                .get("equip_armor")
                .cloned()
                .unwrap_or_else(|| "护甲: 潮汐锁子甲 (+12 防)".to_string());
            let charm = self
                .hud_slots
                .get("equip_charm")
                .cloned()
                .unwrap_or_else(|| "饰品: 灯塔琥珀徽章".to_string());
            eq_panel.children.push(UiNode::label(
                "equip_weapon",
                weapon,
                13,
                [230, 236, 244, 255],
            ));
            eq_panel.children.push(UiNode::label(
                "equip_armor",
                armor,
                13,
                [214, 226, 238, 255],
            ));
            eq_panel.children.push(UiNode::label(
                "equip_charm",
                charm,
                13,
                [238, 218, 178, 255],
            ));
            eq_panel.children.push(UiNode::button(
                "equip_toggle_btn",
                "收起装备 [I]",
                13,
                UiIntent {
                    kind: "toggle_equipment".to_string(),
                    payload: "toggle".to_string(),
                },
            ));
            roots.push(eq_panel);
        }

        if let Some(toast) = &self.toast {
            let toast_w = 360;
            let mut panel = UiNode::panel("toast_panel", NineSliceStyle::default());
            panel.width_px = Some(toast_w as f32);
            panel.screen_offset = Some([((win_w - toast_w) / 2).max(16), 18]);
            panel.children.push(UiNode::label(
                "toast_text",
                toast.text.clone(),
                16,
                [255, 236, 174, 255],
            ));
            roots.push(panel);
        }

        if let Some(dlg) = &self.dialogue {
            let dlg_w = (win_w - 80).clamp(320, 760);
            let dlg_h = 136;
            let mut panel = UiNode::panel("dialogue_panel", NineSliceStyle::default());
            panel.width_px = Some(dlg_w as f32);
            panel.height_px = Some(dlg_h as f32);
            panel.screen_offset = Some([((win_w - dlg_w) / 2).max(16), (win_h - dlg_h - 20).max(16)]);
            panel.padding_px = 14.0;
            panel.gap_px = 8.0;
            panel.children.push(UiNode::label(
                "dialogue_speaker",
                dlg.speaker.clone(),
                18,
                [244, 206, 126, 255],
            ));
            panel.children.push(UiNode::label(
                "dialogue_body",
                dlg.body.clone(),
                16,
                [238, 240, 245, 255],
            ));
            panel.children.push(UiNode::button(
                "dialogue_continue",
                "继续 [Enter]",
                14,
                UiIntent {
                    kind: "dialogue_advance".to_string(),
                    payload: "next".to_string(),
                },
            ));
            roots.push(panel);
        }

        roots
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepReport {
    pub sim_frame: u64,
    pub script_elapsed_us: u64,
    pub hit_events: u32,
    pub anim_events: u32,
    pub hitstop_active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimVerifyReport {
    pub frames: u32,
    pub strict_stateless: bool,
    pub seed: u64,
    pub final_state_hash: String,
    pub stateless_reset_hash: Option<String>,
    pub stateless_parity_ok: bool,
    pub total_script_us: u64,
    pub max_frame_script_us: u64,
    pub entity_count: usize,
}

/// Core headless 2.5D ARPG simulation & orchestration engine shared by `pppixel-player`,
/// `pppixel-cli`/`pppixeld`, and `pppixel-studio`.
pub struct RuntimeEngine {
    pub project: ProjectManifestV5,
    pub scene_rel_path: String,
    pub scene: SceneDocument,
    pub registry: AssetRegistry,
    pub anim_sets: BTreeMap<String, AnimAssetSet>,
    pub atlas_pages: Vec<LoadedAtlasPage>,
    pub sim: SimWorld,
    pub script_host: Box<dyn ScriptHost>,
    pub ui_state: RuntimeUiState,
    pub ui_roots: Vec<UiNode>,
    pub debug_mode: DebugViewMode,
    pub last_telemetry: FrameTelemetry,
    pub time_sec: f32,
    pub seed: u64,
    pub save_dir: Option<PathBuf>,
    lights_cache: Vec<PointLight25D>,
    water_cache: Vec<WaterZone25D>,
    emitters_cache: Vec<pppixel_core::ParticleEmitter25D>,
    pending_bursts: Vec<ParticleBurst25D>,
    camera_target: Option<[f32; 2]>,
    camera_shake_amp: f32,
    camera_shake_rem: f32,
    script_sources: BTreeMap<String, String>,
    script_entry: String,
}

impl RuntimeEngine {
    pub fn load_from_source(source: &ProjectSource, seed: u64) -> EngineResult<Self> {
        let project = source.load_project()?;
        let scene_entry = project
            .scenes
            .iter()
            .find(|s| s.name == project.active_scene_name)
            .or_else(|| project.scenes.first())
            .ok_or_else(|| EngineError::Validation {
                stage: ErrorStage::Schema,
                message: "project.json declares no scenes".to_string(),
            })?;
        let scene_rel_path = scene_entry.scene_file.clone();
        let script_entry = if scene_entry.script_file.is_empty() {
            "main".to_string()
        } else {
            scene_entry
                .script_file
                .strip_prefix("scripts/")
                .unwrap_or(&scene_entry.script_file)
                .trim_end_matches(".luau")
                .trim_end_matches(".lua")
                .to_string()
        };
        let scene = source.load_scene(&scene_rel_path)?;
        let bundle = source.load_baked_bundle()?;
        let scripts = source.load_scripts_map()?;

        let save_dir = match source {
            ProjectSource::Directory(root) => Some(root.join(".pppixel_saves")),
            ProjectSource::Pak(vfs) => Some(resolve_pak_save_dir(
                vfs.source_path(),
                &project.project_name,
            )),
        };

        Self::from_parts(
            project,
            scene_rel_path,
            scene,
            bundle,
            scripts,
            script_entry,
            seed,
            save_dir,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn from_parts(
        project: ProjectManifestV5,
        scene_rel_path: String,
        scene: SceneDocument,
        bundle: LoadedBakedBundle,
        script_sources: BTreeMap<String, String>,
        script_entry: String,
        seed: u64,
        save_dir: Option<PathBuf>,
    ) -> EngineResult<Self> {
        let mut sim = SimWorld::from_scene(&scene, seed);
        bind_entity_assets(&mut sim, &bundle.registry);

        let mut script_host: Box<dyn ScriptHost> =
            Box::new(LuauScriptHost::new(DEFAULT_WATCHDOG_LIMIT_MS));
        if !script_sources.is_empty() {
            let report = script_host.reload_from_sources(&script_entry, &script_sources);
            if !report.ok {
                if let Some(err) = report.error {
                    return Err(EngineError::Validation {
                        stage: ErrorStage::Script,
                        message: format!("failed to load entry script '{script_entry}': {}", err.message),
                    });
                }
            }
        }

        let lights_cache = scene.lights.values().cloned().collect();
        let water_cache = scene.water_zones.values().cloned().collect();
        let emitters_cache = scene.emitters.values().cloned().collect();

        let mut engine = Self {
            project,
            scene_rel_path,
            scene,
            registry: bundle.registry,
            anim_sets: bundle.anim_sets,
            atlas_pages: bundle.pages,
            sim,
            script_host,
            ui_state: RuntimeUiState::default(),
            ui_roots: Vec::new(),
            debug_mode: DebugViewMode::Final,
            last_telemetry: FrameTelemetry::default(),
            time_sec: 0.0,
            seed,
            save_dir,
            lights_cache,
            water_cache,
            emitters_cache,
            pending_bursts: Vec::new(),
            camera_target: None,
            camera_shake_amp: 0.0,
            camera_shake_rem: 0.0,
            script_sources,
            script_entry,
        };
        engine.call_init()?;
        Ok(engine)
    }

    pub fn call_init(&mut self) -> EngineResult<()> {
        let mut cmds = CommandBuffer::default();
        self.script_host
            .call_on_init(&self.sim, &self.scene.tilemap, &mut cmds)?;
        let fx = cmds.apply_to_sim(&mut self.sim);
        self.apply_side_effects(fx);
        bind_entity_assets(&mut self.sim, &self.registry);
        Ok(())
    }

    pub fn sync_scene_caches(&mut self) {
        self.lights_cache = self.scene.lights.values().cloned().collect();
        self.water_cache = self.scene.water_zones.values().cloned().collect();
        self.emitters_cache = self.scene.emitters.values().cloned().collect();
    }

    pub fn upload_assets_to_renderer(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &mut Renderer25D,
    ) -> EngineResult<()> {
        let mut bundle = LoadedBakedBundle {
            registry: std::mem::take(&mut self.registry),
            anim_sets: std::mem::take(&mut self.anim_sets),
            pages: std::mem::take(&mut self.atlas_pages),
        };
        let res = bundle.upload_to_gpu(device, queue, &mut renderer.atlas);
        self.registry = bundle.registry;
        self.anim_sets = bundle.anim_sets;
        self.atlas_pages = bundle.pages;
        res
    }

    /// Keep-Last-Good hot reload of Luau scripts from a project directory.
    pub fn reload_scripts_from_project(&mut self, project_root: &Path) -> ScriptReloadReport {
        let rel = if self.script_entry.starts_with("scripts/") {
            self.script_entry.clone()
        } else if self.script_entry.ends_with(".luau") || self.script_entry.ends_with(".lua") {
            format!("scripts/{}", self.script_entry)
        } else {
            format!("scripts/{}.luau", self.script_entry)
        };
        self.script_host.reload_from_project(project_root, &rel)
    }

    pub fn reload_scripts_from_sources(
        &mut self,
        sources: &BTreeMap<String, String>,
    ) -> ScriptReloadReport {
        let entry = self.script_entry.clone();
        let report = self.script_host.reload_from_sources(&entry, sources);
        if report.ok {
            self.script_sources = sources.clone();
        }
        report
    }

    /// Deterministic 60Hz fixed-step simulation tick.
    pub fn step_fixed(&mut self, input: &InputFrame) -> EngineResult<StepReport> {
        self.sim.sim_frame = self.sim.sim_frame.saturating_add(1);
        self.time_sec += FIXED_DT_SEC;
        self.pending_bursts.clear();
        self.ui_state.tick(FIXED_DT_SEC);

        let mut total_script_us = 0u64;
        let mut hit_events = 0u32;
        let mut anim_events = 0u32;

        // 1. UI intents from native high-res UI or keyboard confirm.
        let mut intents = input.ui_intents.clone();
        let script_manages_equip = self.ui_state.hud_slots.contains_key("equip_panel");
        if input.pressed.contains(&InputAction::OpenMenu) {
            if script_manages_equip {
                if !intents.iter().any(|i| i.kind == "toggle_equipment") {
                    intents.push(UiIntent {
                        kind: "toggle_equipment".to_string(),
                        payload: "hotkey".to_string(),
                    });
                }
            } else {
                self.ui_state.menu_open = !self.ui_state.menu_open;
            }
        }
        if input.pressed.contains(&InputAction::UiConfirm)
            && self.ui_state.dialogue.is_some()
            && !intents.iter().any(|i| i.kind == "dialogue_advance")
        {
            intents.push(UiIntent {
                kind: "dialogue_advance".to_string(),
                payload: "confirm".to_string(),
            });
        }
        let mut facing_overrides = BTreeSet::new();
        for intent in &intents {
            if intent.kind == "toggle_equipment" && !script_manages_equip {
                self.ui_state.menu_open = !self.ui_state.menu_open;
            }
            let mut cmds = CommandBuffer::default();
            let m = self.script_host.call_on_ui_intent(
                &self.sim,
                &self.scene.tilemap,
                intent,
                &mut cmds,
            )?;
            total_script_us = total_script_us.saturating_add(m.step_us);
            let fx = cmds.apply_to_sim(&mut self.sim);
            facing_overrides.extend(fx.facing_overrides.iter().copied());
            self.apply_side_effects(fx);
            bind_entity_assets(&mut self.sim, &self.registry);
            if let Some(slot_val) = self.ui_state.hud_slots.get("equip_panel") {
                self.ui_state.menu_open = slot_val == "open";
            }
        }

        // 2. Hitstop freeze frames pause movement/animation while still decaying shake/ripples.
        if self.sim.hitstop_frames > 0 {
            self.sim.hitstop_frames -= 1;
            self.step_camera_and_environment(FIXED_DT_SEC);
            return Ok(StepReport {
                sim_frame: self.sim.sim_frame,
                script_elapsed_us: total_script_us,
                hit_events: 0,
                anim_events: 0,
                hitstop_active: true,
            });
        }

        // 3. Stateless Luau `on_fixed_step`.
        {
            let mut cmds = CommandBuffer::default();
            let m = self.script_host.call_on_fixed_step(
                &self.sim,
                &self.scene.tilemap,
                input,
                FIXED_DT_SEC,
                &mut cmds,
            )?;
            total_script_us = total_script_us.saturating_add(m.step_us);
            let fx = cmds.apply_to_sim(&mut self.sim);
            facing_overrides.extend(fx.facing_overrides.iter().copied());
            self.apply_side_effects(fx);
        }
        bind_entity_assets(&mut self.sim, &self.registry);

        // Right-stick dual-stick aiming sets player facing explicitly without being clobbered by move velocity.
        if let Some([dx, dy]) = input.aim_dir {
            let aim_v = Vec2::new(dx, dy);
            if aim_v.length_squared() > 1e-4 {
                let player_ids: Vec<(u32, pppixel_core::EntityId)> = self
                    .sim
                    .stable_index
                    .iter()
                    .filter_map(|(&sid, &eid)| {
                        self.sim
                            .entities
                            .get(eid)
                            .filter(|e| e.active && e.is_player)
                            .map(|_| (sid, eid))
                    })
                    .collect();
                for (sid, eid) in player_ids {
                    let f = Facing8::from_vec2(aim_v, true);
                    if let Some(ent) = self.sim.entities.get_mut(eid) {
                        ent.facing = f;
                    }
                    if let Some(anim) = self.sim.anim_states.get_mut(eid) {
                        anim.facing = f;
                    }
                    facing_overrides.insert(sid);
                }
            }
        }

        // 4. Interaction trigger when Interact action pressed near nearest non-player interactable.
        if input.pressed.contains(&InputAction::Interact) {
            if let Some((player_sid, target_sid)) = self.find_nearest_interactable(2.0) {
                let mut cmds = CommandBuffer::default();
                let m = self.script_host.call_on_interact(
                    &self.sim,
                    &self.scene.tilemap,
                    player_sid,
                    target_sid,
                    &mut cmds,
                )?;
                total_script_us = total_script_us.saturating_add(m.step_us);
                let fx = cmds.apply_to_sim(&mut self.sim);
                facing_overrides.extend(fx.facing_overrides.iter().copied());
                self.apply_side_effects(fx);
                bind_entity_assets(&mut self.sim, &self.registry);
            }
        }

        // 5. Deterministic physics integration & tilemap collision resolution.
        let stable_pairs: Vec<(u32, pppixel_core::EntityId)> =
            self.sim.stable_index.iter().map(|(&s, &id)| (s, id)).collect();
        for &(sid, eid) in &stable_pairs {
            let Some(ent) = self.sim.entities.get_mut(eid) else {
                continue;
            };
            if !ent.active || ent.body_kind == BodyKind::Static {
                continue;
            }
            let vel = Vec2::new(ent.vel[0], ent.vel[1]);
            if vel.length_squared() > 1e-6 {
                let target = ent.pos.xy() + vel * FIXED_DT_SEC;
                let radius = match ent.collider {
                    Collider2D::Circle { radius } => radius,
                    Collider2D::Aabb { half_extents } => half_extents[0].max(half_extents[1]),
                    Collider2D::None => 0.0,
                };
                let resolved = if radius > 0.0 && ent.body_kind != BodyKind::Trigger {
                    resolve_circle_against_tilemap(
                        target,
                        radius,
                        &self.scene.tilemap,
                        Some(&self.sim.tile_runtime),
                        None,
                    )
                } else {
                    target
                };
                ent.pos.x = resolved.x;
                ent.pos.y = resolved.y;
                if !facing_overrides.contains(&sid) {
                    ent.facing = Facing8::from_vec2(vel, false);
                }
            }
        }

        // 6. Animation FSM step + event dispatch.
        let mut pending_anim_events: Vec<(u32, AnimFrameEvent)> = Vec::new();
        for &(sid, eid) in &stable_pairs {
            let Some(ent) = self.sim.entities.get(eid) else {
                continue;
            };
            if !ent.active {
                continue;
            }
            if let Some(fsm) = self.sim.anim_states.get_mut(eid) {
                let anim_key = fsm
                    .anim_set_key
                    .as_deref()
                    .or_else(|| {
                        self.scene
                            .placements
                            .get(&sid)
                            .and_then(|p| p.anim_set_key.as_deref())
                    })
                    .unwrap_or(&ent.asset_key);
                fsm.facing = ent.facing;
                if let Some(anim_set) = self.anim_sets.get(anim_key) {
                    let evs = fsm.step(FIXED_DT_MS, anim_set);
                    for ev in evs {
                        pending_anim_events.push((sid, ev));
                    }
                } else if fsm.hit_flash_frames > 0 {
                    fsm.hit_flash_frames -= 1;
                }
            }
        }
        for (sid, ev) in pending_anim_events {
            anim_events += 1;
            if let Some(&eid) = self.sim.stable_index.get(&sid) {
                if let Some(combat) = self.sim.combat_states.get_mut(eid) {
                    match &ev {
                        AnimFrameEvent::EnableHitbox {
                            shape,
                            offset,
                            damage_tag,
                        } => {
                            combat.active_hitbox = Some(ActiveHitbox {
                                shape: *shape,
                                offset: *offset,
                                damage_tag: damage_tag.clone(),
                            });
                        }
                        AnimFrameEvent::DisableHitbox => {
                            combat.active_hitbox = None;
                        }
                        AnimFrameEvent::SetInvuln { active } => {
                            combat.invuln = *active;
                        }
                        _ => {}
                    }
                }
            }
            let mut cmds = CommandBuffer::default();
            let m = self.script_host.call_on_anim_event(
                &self.sim,
                &self.scene.tilemap,
                sid,
                &ev,
                &mut cmds,
            )?;
            total_script_us = total_script_us.saturating_add(m.step_us);
            let fx = cmds.apply_to_sim(&mut self.sim);
            self.apply_side_effects(fx);
            bind_entity_assets(&mut self.sim, &self.registry);
        }

        // 7. Combat hitbox overlap detection -> `on_hit` dispatch.
        let mut pending_hits: Vec<(u32, u32, String)> = Vec::new();
        for &(att_sid, att_eid) in &stable_pairs {
            let Some(att_ent) = self.sim.entities.get(att_eid) else {
                continue;
            };
            if !att_ent.active {
                continue;
            }
            let Some(hb) = self
                .sim
                .combat_states
                .get(att_eid)
                .and_then(|c| c.active_hitbox.as_ref())
            else {
                continue;
            };
            let hb_pos = att_ent.pos.xy() + Vec2::new(hb.offset[0], hb.offset[1]);
            for &(tgt_sid, tgt_eid) in &stable_pairs {
                if tgt_sid == att_sid {
                    continue;
                }
                let Some(tgt_ent) = self.sim.entities.get(tgt_eid) else {
                    continue;
                };
                if !tgt_ent.active {
                    continue;
                }
                if self
                    .sim
                    .combat_states
                    .get(tgt_eid)
                    .map(|c| c.invuln)
                    .unwrap_or(false)
                {
                    continue;
                }
                if colliders_overlap(hb_pos, hb.shape, tgt_ent.pos.xy(), tgt_ent.collider) {
                    pending_hits.push((att_sid, tgt_sid, hb.damage_tag.clone()));
                }
            }
        }
        for (att_sid, tgt_sid, tag) in pending_hits {
            hit_events += 1;
            let mut cmds = CommandBuffer::default();
            let m = self.script_host.call_on_hit(
                &self.sim,
                &self.scene.tilemap,
                att_sid,
                tgt_sid,
                &tag,
                &mut cmds,
            )?;
            total_script_us = total_script_us.saturating_add(m.step_us);
            let fx = cmds.apply_to_sim(&mut self.sim);
            self.apply_side_effects(fx);
            bind_entity_assets(&mut self.sim, &self.registry);
        }

        // Decrement stun counters deterministically.
        for &(_, eid) in &stable_pairs {
            if let Some(c) = self.sim.combat_states.get_mut(eid) {
                if c.stun_frames > 0 {
                    c.stun_frames -= 1;
                }
            }
        }

        // 8. Camera & environment lifetime step.
        self.step_camera_and_environment(FIXED_DT_SEC);

        Ok(StepReport {
            sim_frame: self.sim.sim_frame,
            script_elapsed_us: total_script_us,
            hit_events,
            anim_events,
            hitstop_active: false,
        })
    }

    fn step_camera_and_environment(&mut self, dt_sec: f32) {
        let target = self.camera_target.map(|[x, y]| Vec2::new(x, y)).or_else(|| {
            self.sim.stable_index.values().find_map(|&eid| {
                let e = self.sim.entities.get(eid)?;
                e.is_player.then_some(e.pos.xy())
            })
        });
        if let Some(t) = target {
            let blend = (10.0 * dt_sec).min(1.0);
            self.sim.camera_pos = self.sim.camera_pos.lerp(t, blend);
        }
        if self.camera_shake_rem > 0.0 {
            self.camera_shake_rem = (self.camera_shake_rem - dt_sec).max(0.0);
            let phase = (self.sim.sim_frame as f32) * 1.7;
            let amp = self.camera_shake_amp * (self.camera_shake_rem / 0.25).min(1.0);
            self.sim.camera_pos += Vec2::new(phase.sin() * amp, (phase * 1.3).cos() * amp);
        }
        let now_sec = self.time_sec;
        self.sim
            .active_ripples
            .retain(|r| now_sec - r.birth_time < 4.0);
    }

    fn find_nearest_interactable(&self, max_dist: f32) -> Option<(u32, u32)> {
        let (player_sid, player_pos) = self.sim.stable_index.iter().find_map(|(&sid, &eid)| {
            let e = self.sim.entities.get(eid)?;
            (e.active && e.is_player).then_some((sid, e.pos.xy()))
        })?;
        let mut best: Option<(u32, f32)> = None;
        let max_sq = max_dist * max_dist;
        for (&sid, &eid) in &self.sim.stable_index {
            if sid == player_sid {
                continue;
            }
            let Some(e) = self.sim.entities.get(eid) else {
                continue;
            };
            if !e.active {
                continue;
            }
            let d2 = e.pos.xy().distance_squared(player_pos);
            if d2 <= max_sq && best.map(|(_, bd)| d2 < bd).unwrap_or(true) {
                best = Some((sid, d2));
            }
        }
        best.map(|(target_sid, _)| (player_sid, target_sid))
    }

    fn apply_side_effects(&mut self, fx: AppliedSideEffects) {
        if let Some(tod) = fx.time_of_day {
            self.scene.style_dna.time_of_day = tod;
        }
        if let Some(target) = fx.camera_target {
            self.camera_target = Some(target);
        }
        if let Some((amp, dur)) = fx.camera_shake {
            self.camera_shake_amp = amp.max(0.0);
            self.camera_shake_rem = dur.max(0.0);
        }
        self.pending_bursts.extend(fx.bursts);
        self.ui_state.apply_ui_cmds(&fx.ui_cmds);
        for scmd in fx.save_cmds {
            match scmd {
                SaveCmd::RequestSave { slot } => {
                    if let Err(err) = self.save_slot(&slot) {
                        tracing::warn!(slot = %slot, error = %err, "save_slot failed");
                    }
                }
                SaveCmd::RequestLoad { slot } => {
                    if let Err(err) = self.load_slot(&slot) {
                        tracing::warn!(slot = %slot, error = %err, "load_slot failed");
                    }
                }
            }
        }
    }

    pub fn save_slot(&self, slot: &str) -> EngineResult<PathBuf> {
        let dir = self.save_dir.as_ref().ok_or_else(|| EngineError::Validation {
            stage: ErrorStage::Store,
            message: "no save directory configured for runtime".to_string(),
        })?;
        let safe_slot = sanitize_slot_name(slot)?;
        std::fs::create_dir_all(dir).map_err(|source| EngineError::Io {
            path: dir.clone(),
            source,
        })?;
        let path = dir.join(format!("{safe_slot}.save.json"));
        let json = self.sim.to_save_snapshot().to_json_string()?;
        let seq = SAVE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = dir.join(format!(
            ".{safe_slot}.save_tmp_{}_{}",
            std::process::id(),
            seq
        ));
        let write_res = (|| -> std::io::Result<()> {
            let mut f = std::fs::File::create(&tmp_path)?;
            f.write_all(json.as_bytes())?;
            f.sync_all()?;
            Ok(())
        })();
        if let Err(source) = write_res {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(EngineError::Io {
                path: tmp_path,
                source,
            });
        }
        std::fs::rename(&tmp_path, &path).map_err(|source| {
            let _ = std::fs::remove_file(&tmp_path);
            EngineError::Io {
                path: path.clone(),
                source,
            }
        })?;
        Ok(path)
    }

    pub fn load_slot(&mut self, slot: &str) -> EngineResult<()> {
        let dir = self.save_dir.as_ref().ok_or_else(|| EngineError::Validation {
            stage: ErrorStage::Store,
            message: "no save directory configured for runtime".to_string(),
        })?;
        let safe_slot = sanitize_slot_name(slot)?;
        let path = dir.join(format!("{safe_slot}.save.json"));
        let raw = std::fs::read_to_string(&path).map_err(|source| EngineError::Io { path, source })?;
        let snap = SimSaveSnapshot::from_json_str(&raw)?;
        self.sim = SimWorld::from_save_snapshot(snap);
        bind_entity_assets(&mut self.sim, &self.registry);
        self.time_sec = (self.sim.sim_frame as f32) * FIXED_DT_SEC;
        self.camera_target = None;
        self.camera_shake_amp = 0.0;
        self.camera_shake_rem = 0.0;
        self.sync_scene_caches();
        Ok(())
    }

    /// Refreshes declarative `ui_roots` for the current physical window dimensions.
    pub fn rebuild_ui_nodes(&mut self, window_size: [u32; 2]) {
        self.ui_roots = self.ui_state.build_ui_nodes(&self.sim, window_size);
    }

    pub fn build_viewport(&self, window_width: u32, window_height: u32) -> ViewportTransform {
        ViewportTransform::new(
            self.scene.camera_config.clone(),
            self.sim.camera_pos,
            window_width,
            window_height,
        )
    }

    pub fn build_render_input<'a>(
        &'a self,
        viewport: &'a ViewportTransform,
        dt_sec: f32,
    ) -> RenderFrameInput<'a> {
        let tileset = self
            .registry
            .get_tileset_by_key(&self.scene.tilemap.tileset_key)
            .or_else(|| self.registry.tilesets.values().next());
        RenderFrameInput {
            viewport,
            tilemap: &self.scene.tilemap,
            tileset,
            sim: &self.sim,
            registry: &self.registry,
            style: &self.scene.style_dna,
            lights: &self.lights_cache,
            water_zones: &self.water_cache,
            emitters: &self.emitters_cache,
            bursts: &self.pending_bursts,
            wind: &self.scene.wind_config,
            ui_roots: &self.ui_roots,
            debug_mode: self.debug_mode,
            dt_sec,
            time_sec: self.time_sec,
        }
    }

    /// Deterministically runs `frames` steps and optionally verifies the Stateless Luau contract
    /// (`--strict-stateless`) by executing a parallel run that tears down and reconstructs the
    /// Luau VM mid-run and asserts byte-identical `SimWorld::compute_state_hash()`.
    pub fn verify_simulation(
        source: &ProjectSource,
        frames: u32,
        strict_stateless: bool,
        seed: u64,
    ) -> EngineResult<SimVerifyReport> {
        let mut continuous = Self::load_from_source(source, seed)?;
        let mut total_us = 0u64;
        let mut max_us = 0u64;
        for f in 0..frames {
            let input = scripted_verify_input(f);
            let rep = continuous.step_fixed(&input)?;
            total_us = total_us.saturating_add(rep.script_elapsed_us);
            max_us = max_us.max(rep.script_elapsed_us);
        }
        let final_hash = continuous.sim.compute_state_hash();
        let entity_count = continuous.sim.entities.len();

        if !strict_stateless {
            return Ok(SimVerifyReport {
                frames,
                strict_stateless: false,
                seed,
                final_state_hash: final_hash,
                stateless_reset_hash: None,
                stateless_parity_ok: true,
                total_script_us: total_us,
                max_frame_script_us: max_us,
                entity_count,
            });
        }

        let mut reset_run = Self::load_from_source(source, seed)?;
        let reset_at = (frames / 2).max(1);
        for f in 0..frames {
            if f == reset_at {
                reset_run.script_host.reset_vm()?;
            }
            let input = scripted_verify_input(f);
            reset_run.step_fixed(&input)?;
        }
        let reset_hash = reset_run.sim.compute_state_hash();
        let parity = final_hash == reset_hash;
        if !parity {
            return Err(EngineError::Validation {
                stage: ErrorStage::Script,
                message: format!(
                    "strict-stateless verification failed: continuous hash {final_hash} != mid-run VM reset hash {reset_hash} (script stores forbidden state outside SimWorld)"
                ),
            });
        }

        Ok(SimVerifyReport {
            frames,
            strict_stateless: true,
            seed,
            final_state_hash: final_hash,
            stateless_reset_hash: Some(reset_hash),
            stateless_parity_ok: true,
            total_script_us: total_us,
            max_frame_script_us: max_us,
            entity_count,
        })
    }
}

fn scripted_verify_input(frame: u32) -> InputFrame {
    let mut inp = InputFrame::default();
    if frame < 30 {
        inp.move_vec = [1.0, 0.0];
    } else if frame < 60 {
        inp.move_vec = [0.0, 1.0];
    } else if frame < 90 {
        inp.move_vec = [-1.0, 0.0];
    } else {
        inp.move_vec = [0.0, -0.5];
    }
    if frame == 20 || frame == 75 {
        inp.pressed.push(InputAction::PrimaryAttack);
    }
    if frame == 45 {
        inp.pressed.push(InputAction::Interact);
    }
    inp
}

fn bind_entity_assets(sim: &mut SimWorld, registry: &AssetRegistry) {
    for ent in sim.entities.values_mut() {
        if ent.asset_id.is_none() {
            if let Ok((id, _)) = registry.get_by_key(&ent.asset_key) {
                ent.asset_id = Some(id);
            }
        }
    }
}

fn sanitize_slot_name(slot: &str) -> EngineResult<String> {
    let trimmed = slot.trim();
    if trimmed.is_empty()
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(EngineError::Validation {
            stage: ErrorStage::Store,
            message: format!("invalid save slot name '{slot}'"),
        });
    }
    Ok(trimmed.to_string())
}

fn resolve_pak_save_dir(pak_path: Option<&Path>, project_name: &str) -> PathBuf {
    if let Some(p) = pak_path {
        if let Some(parent) = p.parent() {
            if !parent.as_os_str().is_empty()
                && parent
                    .metadata()
                    .map(|m| !m.permissions().readonly())
                    .unwrap_or(false)
            {
                return parent.join(".pppixel_saves");
            }
        }
    }
    let slug: String = project_name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let slug = if slug.is_empty() {
        "game".to_string()
    } else {
        slug
    };
    if let Some(base) = std::env::var_os("XDG_DATA_HOME")
        .or_else(|| std::env::var_os("LOCALAPPDATA"))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
    {
        return base.join("pppixel").join("saves").join(slug);
    }
    std::env::temp_dir().join("pppixel_saves").join(slug)
}
