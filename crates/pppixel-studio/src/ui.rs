use pppixel_core::{
    BodyKind, Collider2D, EntityPlacement, Facing8, TimeOfDay, ViewportTransform, WorldPos25D,
};
use pppixel_gfx::DebugViewMode;

use crate::session::{LogLevel, SceneCommand, StudioSession};

#[derive(Debug, Default)]
pub struct UiFrameResult {
    pub viewport_size: Option<[u32; 2]>,
    pub viewport_rect_phys: Option<[f32; 4]>,
    pub picked_viewport_uv: Option<[f32; 2]>,
    pub request_save: bool,
    pub request_export: bool,
}

/// Lightweight 4-view 2.5D Studio UI:
/// 1. Top bar (Play/Pause, Undo/Redo, Save, Export PPPAK v3, DebugView, Telemetry Budget Bar)
/// 2. Left hierarchy panel (Entity list + Add/Delete via `SceneCommand`)
/// 3. Right single-direction inspector (`SceneCommand` emission)
/// 4. Center 2.5D viewport + bottom structured Baker/Script/HotReload log RingBuffer
pub fn draw_studio_ui(
    ctx: &egui::Context,
    session: &mut StudioSession,
    viewport: &ViewportTransform,
    viewport_tex_id: egui::TextureId,
    viewport_tex_size: [u32; 2],
) -> UiFrameResult {
    let mut result = UiFrameResult::default();

    egui::TopBottomPanel::top("studio_topbar").show(ctx, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!("PPPixel 2.5D Studio — {}", session.engine.project.project_name));
            ui.separator();
            if ui
                .button(if session.playing { "Pause" } else { "Play" })
                .clicked()
            {
                session.playing = !session.playing;
            }
            if ui.button("Reset").clicked() {
                session.reset_simulation();
            }
            if ui.add_enabled(session.can_undo(), egui::Button::new("Undo")).clicked() {
                session.undo();
            }
            if ui.add_enabled(session.can_redo(), egui::Button::new("Redo")).clicked() {
                session.redo();
            }
            let save_lbl = if session.dirty { "Save*" } else { "Save" };
            if ui.button(save_lbl).clicked() {
                result.request_save = true;
            }
            if session.external_conflict && ui.button("Reload External").clicked() {
                if let Err(err) = session.force_reload_external_scene() {
                    session.logs.push(
                        LogLevel::Error,
                        "scene",
                        format!("external reload failed: {err}"),
                    );
                }
            }
            if ui.button("Export PPPAK v3").clicked() {
                result.request_export = true;
            }
            ui.separator();
            egui::ComboBox::from_id_salt("debug_view_combo")
                .selected_text(format!("{:?}", session.engine.debug_mode))
                .show_ui(ui, |ui| {
                    for mode in [
                        DebugViewMode::Final,
                        DebugViewMode::Albedo,
                        DebugViewMode::Normal,
                        DebugViewMode::Height,
                        DebugViewMode::Canopy,
                        DebugViewMode::EntityId,
                        DebugViewMode::Lighting,
                    ] {
                        ui.selectable_value(&mut session.engine.debug_mode, mode, format!("{mode:?}"));
                    }
                });
            ui.checkbox(&mut session.show_colliders, "Colliders");

            ui.separator();
            let t = &session.engine.last_telemetry;
            let vram_mb = t.total_vram_bytes() as f32 / (1024.0 * 1024.0);
            ui.monospace(format!(
                "CPU {:.2}ms | DC {} | Inst {}+{} | Pages {} | Swatch {} | VRAM {:.1}MB",
                t.total_cpu_ms,
                t.draw_calls,
                t.relief_instances,
                t.canopy_instances,
                t.atlas_pages,
                t.swatch_slots_used,
                vram_mb
            ));
        });
    });

    egui::SidePanel::left("studio_hierarchy")
        .default_width(210.0)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.strong("Entities");
                if ui.button("+ Add").clicked() {
                    let sid = session.next_stable_id();
                    let asset_key = session
                        .engine
                        .registry
                        .by_key
                        .keys()
                        .next()
                        .cloned()
                        .unwrap_or_else(|| "knight".to_string());
                    let placement = EntityPlacement {
                        name: format!("entity_{sid}"),
                        asset_key,
                        anim_set_key: None,
                        pos: WorldPos25D::new(
                            session.engine.sim.camera_pos.x,
                            session.engine.sim.camera_pos.y,
                            0.0,
                        ),
                        facing: Facing8::South,
                        body_kind: BodyKind::Static,
                        collider: Collider2D::Circle { radius: 0.45 },
                        tags: Vec::new(),
                        is_player: false,
                    };
                    session.apply_command(SceneCommand::AddEntity {
                        stable_id: sid,
                        placement,
                    });
                    session.selected_entity_id = Some(sid);
                }
            });
            ui.separator();
            let items: Vec<(u32, String, String)> = session
                .engine
                .scene
                .placements
                .iter()
                .map(|(&id, p)| (id, p.name.clone(), p.asset_key.clone()))
                .collect();
            egui::ScrollArea::vertical().show(ui, |ui| {
                for (id, name, asset) in items {
                    let selected = session.selected_entity_id == Some(id);
                    if ui
                        .selectable_label(selected, format!("#{id} {name} [{asset}]"))
                        .clicked()
                    {
                        session.selected_entity_id = Some(id);
                    }
                }
            });
        });

    egui::SidePanel::right("studio_inspector")
        .default_width(250.0)
        .show(ctx, |ui| {
            ui.strong("Scene & Entity Inspector");
            ui.separator();
            let cur_tod = session.engine.scene.style_dna.time_of_day;
            let mut next_tod = cur_tod;
            ui.horizontal(|ui| {
                ui.label("Time of Day:");
                for (label, mode) in [
                    ("Day", TimeOfDay::Day),
                    ("Dusk", TimeOfDay::Dusk),
                    ("Night", TimeOfDay::Night),
                ] {
                    if ui.selectable_label(cur_tod == mode, label).clicked() {
                        next_tod = mode;
                    }
                }
            });
            if next_tod != cur_tod {
                session.apply_command(SceneCommand::SetTimeOfDay {
                    before: cur_tod,
                    after: next_tod,
                });
            }
            ui.separator();
            if let Some(sid) = session.selected_entity_id {
                if let Some(p) = session.engine.scene.placements.get(&sid).cloned() {
                    ui.label(format!("Selected #{sid} ({})", p.asset_key));

                    // Entity rename input emitting `SceneCommand::RenameEntity` on commit.
                    let mut name_buf = match &session.rename_buffer {
                        Some((buf_sid, text)) if *buf_sid == sid => text.clone(),
                        _ => p.name.clone(),
                    };
                    let mut commit_rename: Option<String> = None;
                    ui.horizontal(|ui| {
                        ui.label("Name");
                        let name_resp = ui.text_edit_singleline(&mut name_buf);
                        if name_resp.lost_focus()
                            && name_buf != p.name
                            && !name_buf.trim().is_empty()
                        {
                            commit_rename = Some(name_buf.trim().to_string());
                        }
                    });
                    session.rename_buffer = Some((sid, name_buf));
                    if let Some(new_name) = commit_rename {
                        session.apply_command(SceneCommand::RenameEntity {
                            stable_id: sid,
                            before: p.name.clone(),
                            after: new_name,
                        });
                    }

                    // Coalesced position editing: preview live during drag, emit single Undo command on drag stop.
                    let mut pos = p.pos;
                    let mut any_changed = false;
                    let mut any_drag_started = false;
                    let mut any_drag_stopped = false;
                    ui.horizontal(|ui| {
                        ui.label("X");
                        let rx = ui.add(egui::DragValue::new(&mut pos.x).speed(0.05));
                        ui.label("Y");
                        let ry = ui.add(egui::DragValue::new(&mut pos.y).speed(0.05));
                        ui.label("Z");
                        let rz = ui.add(egui::DragValue::new(&mut pos.z).speed(0.05));
                        for r in [&rx, &ry, &rz] {
                            any_changed |= r.changed();
                            any_drag_started |= r.drag_started();
                            any_drag_stopped |= r.drag_stopped() || r.lost_focus();
                        }
                    });
                    if any_drag_started && session.drag_origin.is_none() {
                        session.drag_origin = Some((sid, p.pos));
                    }
                    if any_changed {
                        if session.drag_origin.is_none() {
                            session.drag_origin = Some((sid, p.pos));
                        }
                        if let Some(pl) = session.engine.scene.placements.get_mut(&sid) {
                            pl.pos = pos;
                        }
                        if let Some(&eid) = session.engine.sim.stable_index.get(&sid) {
                            if let Some(ent) = session.engine.sim.entities.get_mut(eid) {
                                ent.pos = pos;
                            }
                        }
                    }
                    if any_drag_stopped {
                        if let Some((orig_sid, start_pos)) = session.drag_origin.take() {
                            if orig_sid == sid && start_pos != pos {
                                session.apply_command(SceneCommand::MoveEntity {
                                    stable_id: sid,
                                    before: start_pos,
                                    after: pos,
                                });
                            }
                        }
                    }

                    // Collider editor emitting `SceneCommand::SetCollider`.
                    ui.separator();
                    ui.label("Collider");
                    let cur_col = p.collider;
                    let mut type_switched_col: Option<Collider2D> = None;
                    ui.horizontal(|ui| {
                        if ui
                            .selectable_label(matches!(cur_col, Collider2D::None), "None")
                            .clicked()
                        {
                            type_switched_col = Some(Collider2D::None);
                        }
                        if ui
                            .selectable_label(matches!(cur_col, Collider2D::Circle { .. }), "Circle")
                            .clicked()
                        {
                            type_switched_col = Some(Collider2D::Circle { radius: 0.45 });
                        }
                        if ui
                            .selectable_label(matches!(cur_col, Collider2D::Aabb { .. }), "AABB")
                            .clicked()
                        {
                            type_switched_col = Some(Collider2D::Aabb {
                                half_extents: [0.6, 0.45],
                            });
                        }
                    });
                    if let Some(new_col) = type_switched_col {
                        session.collider_drag_origin = None;
                        if new_col != cur_col {
                            session.apply_command(SceneCommand::SetCollider {
                                stable_id: sid,
                                before: cur_col,
                                after: new_col,
                            });
                        }
                    }
                    let mut next_col = session
                        .engine
                        .scene
                        .placements
                        .get(&sid)
                        .map(|pl| pl.collider)
                        .unwrap_or(cur_col);
                    let mut col_changed = false;
                    let mut col_drag_started = false;
                    let mut col_drag_stopped = false;
                    match &mut next_col {
                        Collider2D::Circle { radius } => {
                            ui.horizontal(|ui| {
                                ui.label("Radius");
                                let r = ui.add(
                                    egui::DragValue::new(radius)
                                        .speed(0.02)
                                        .range(0.05..=8.0),
                                );
                                col_changed |= r.changed();
                                col_drag_started |= r.drag_started();
                                col_drag_stopped |= r.drag_stopped() || r.lost_focus();
                            });
                        }
                        Collider2D::Aabb { half_extents } => {
                            ui.horizontal(|ui| {
                                ui.label("HalfW");
                                let rw = ui.add(
                                    egui::DragValue::new(&mut half_extents[0])
                                        .speed(0.02)
                                        .range(0.05..=12.0),
                                );
                                ui.label("HalfH");
                                let rh = ui.add(
                                    egui::DragValue::new(&mut half_extents[1])
                                        .speed(0.02)
                                        .range(0.05..=12.0),
                                );
                                for r in [&rw, &rh] {
                                    col_changed |= r.changed();
                                    col_drag_started |= r.drag_started();
                                    col_drag_stopped |= r.drag_stopped() || r.lost_focus();
                                }
                            });
                        }
                        Collider2D::None => {}
                    }
                    if col_drag_started && session.collider_drag_origin.is_none() {
                        session.collider_drag_origin = Some((sid, cur_col));
                    }
                    if col_changed {
                        if session.collider_drag_origin.is_none() {
                            session.collider_drag_origin = Some((sid, cur_col));
                        }
                        if let Some(pl) = session.engine.scene.placements.get_mut(&sid) {
                            pl.collider = next_col;
                        }
                        if let Some(&eid) = session.engine.sim.stable_index.get(&sid) {
                            if let Some(ent) = session.engine.sim.entities.get_mut(eid) {
                                ent.collider = next_col;
                            }
                        }
                    }
                    if col_drag_stopped {
                        if let Some((orig_sid, start_col)) = session.collider_drag_origin.take() {
                            if orig_sid == sid && start_col != next_col {
                                session.apply_command(SceneCommand::SetCollider {
                                    stable_id: sid,
                                    before: start_col,
                                    after: next_col,
                                });
                            }
                        }
                    }
                    if ui.button("Delete Entity").clicked() {
                        session.apply_command(SceneCommand::RemoveEntity {
                            stable_id: sid,
                            removed: p,
                        });
                        session.selected_entity_id = None;
                    }
                }
            } else {
                ui.label("Click an entity in the 2.5D viewport or hierarchy.");
            }
        });

    egui::TopBottomPanel::bottom("studio_logs")
        .resizable(true)
        .default_height(130.0)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.strong("Baker / Hot-Reload / Script Log");
                if ui.button("Clear").clicked() {
                    session.logs.clear();
                }
            });
            ui.separator();
            egui::ScrollArea::vertical().stick_to_bottom(true).show(ui, |ui| {
                for entry in session.logs.entries() {
                    let color = match entry.level {
                        LogLevel::Info => egui::Color32::from_rgb(190, 214, 232),
                        LogLevel::Warn => egui::Color32::from_rgb(245, 206, 112),
                        LogLevel::Error => egui::Color32::from_rgb(244, 116, 116),
                    };
                    ui.colored_label(color, format!("[{}] {}", entry.category, entry.message));
                }
            });
        });

    egui::CentralPanel::default().show(ctx, |ui| {
        let avail = ui.available_size();
        let desired_w = (avail.x.max(160.0) * ctx.pixels_per_point()) as u32;
        let desired_h = (avail.y.max(120.0) * ctx.pixels_per_point()) as u32;
        result.viewport_size = Some([desired_w, desired_h]);

        let img = egui::Image::new(egui::load::SizedTexture::new(
            viewport_tex_id,
            egui::vec2(
                (viewport_tex_size[0] as f32 / ctx.pixels_per_point()).min(avail.x),
                (viewport_tex_size[1] as f32 / ctx.pixels_per_point()).min(avail.y),
            ),
        ))
        .sense(egui::Sense::click());
        let resp = ui.add(img);
        let ppp = ctx.pixels_per_point().max(1.0);
        result.viewport_rect_phys = Some([
            resp.rect.left() * ppp,
            resp.rect.top() * ppp,
            (resp.rect.width() * ppp).max(1.0),
            (resp.rect.height() * ppp).max(1.0),
        ]);
        if session.show_colliders {
            let painter = ui.painter_at(resp.rect);
            let scale_x = resp.rect.width() / (viewport_tex_size[0].max(1) as f32 / ppp);
            let scale_y = resp.rect.height() / (viewport_tex_size[1].max(1) as f32 / ppp);
            let to_screen = |world_pos: WorldPos25D| -> egui::Pos2 {
                let phys = viewport.world_to_phys_ui(world_pos);
                egui::pos2(
                    resp.rect.left() + (phys.x / ppp) * scale_x,
                    resp.rect.top() + (phys.y / ppp) * scale_y,
                )
            };
            for (&sid, &eid) in &session.engine.sim.stable_index {
                let Some(ent) = session.engine.sim.entities.get(eid) else {
                    continue;
                };
                if !ent.active {
                    continue;
                }
                let center = to_screen(ent.pos);
                let selected = session.selected_entity_id == Some(sid);
                let stroke_col = if selected {
                    egui::Color32::from_rgb(255, 224, 96)
                } else {
                    egui::Color32::from_rgb(96, 232, 164)
                };
                let stroke = egui::Stroke::new(if selected { 2.0_f32 } else { 1.2_f32 }, stroke_col);
                // Anchor pivot crosshair
                painter.circle_filled(center, 3.0, stroke_col);
                match ent.collider {
                    Collider2D::Circle { radius } => {
                        let edge = to_screen(WorldPos25D::new(
                            ent.pos.x + radius,
                            ent.pos.y,
                            ent.pos.z,
                        ));
                        let r_px = (edge.x - center.x).abs().max(4.0);
                        painter.circle_stroke(center, r_px, stroke);
                    }
                    Collider2D::Aabb { half_extents } => {
                        let p0 = to_screen(WorldPos25D::new(
                            ent.pos.x - half_extents[0],
                            ent.pos.y - half_extents[1],
                            ent.pos.z,
                        ));
                        let p1 = to_screen(WorldPos25D::new(
                            ent.pos.x + half_extents[0],
                            ent.pos.y + half_extents[1],
                            ent.pos.z,
                        ));
                        painter.rect_stroke(
                            egui::Rect::from_two_pos(p0, p1),
                            0.0,
                            stroke,
                            egui::StrokeKind::Middle,
                        );
                    }
                    Collider2D::None => {}
                }
            }
        }
        if resp.clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                let rect = resp.rect;
                let u = ((pos.x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0);
                let v = ((pos.y - rect.top()) / rect.height().max(1.0)).clamp(0.0, 1.0);
                result.picked_viewport_uv = Some([u, v]);
            }
        }
    });

    result
}
