use egui::{Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use egui_phosphor::regular as icons;
use pppixel_core::{
    field::SpatialFieldConfig,
    water::{BuoyancyBody, ReactiveSurfaceConfig},
    ParticleSimMode, RenderSettings, StyleDna,
};

use crate::session::StudioSession;

use super::state::{ToastKind, UiAction, UiState};
use super::theme::Palette;
use super::widgets::{
    day_night_slider, draw_palette_ramp_matrix, inspector_section, property_row,
    revert_icon_button, section_card, style_preset_card, sun_compass_widget, vec3_drag_row,
};

fn filter_matches(filter: &str, keywords: &[&str]) -> bool {
    if filter.is_empty() {
        return true;
    }
    keywords
        .iter()
        .any(|kw| kw.to_ascii_lowercase().contains(filter))
}

pub fn draw_inspector_panel(
    ctx: &egui::Context,
    session: &mut StudioSession,
    ui_state: &mut UiState,
) {
    if !ui_state.right_panel_open {
        return;
    }

    let panel_frame = Frame::new()
        .fill(Palette::BG_PANEL)
        .stroke(Stroke::new(1.0_f32, Palette::BORDER_SUBTLE))
        .inner_margin(Margin::symmetric(10, 10));

    let resp = egui::SidePanel::right("director_inspector")
        .resizable(true)
        .default_width(ui_state.right_panel_width)
        .width_range(256.0..=440.0)
        .frame(panel_frame)
        .show(ctx, |ui| {
            // Sticky Godot-style top property filter bar
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let has_query = !ui_state.inspector_filter.is_empty();
                let input_w = if has_query {
                    (ui.available_width() - 28.0).max(120.0)
                } else {
                    ui.available_width()
                };
                ui.add_sized(
                    [input_w, 25.0],
                    egui::TextEdit::singleline(&mut ui_state.inspector_filter)
                        .hint_text(format!("{} 过滤属性 (缩放 / GI / 水面 / 雾…)", icons::FUNNEL)),
                );
                if has_query
                    && ui
                        .add_sized(
                            [24.0, 25.0],
                            egui::Button::new(RichText::new(icons::X).size(12.0))
                                .fill(Palette::BG_ELEVATED)
                                .stroke(Stroke::NONE)
                                .corner_radius(CornerRadius::same(6)),
                        )
                        .on_hover_text("清除过滤")
                        .clicked()
                {
                    ui_state.inspector_filter.clear();
                }
            });
            ui.add_space(6.0);

            let filter = ui_state.inspector_filter.trim().to_ascii_lowercase();

            egui::ScrollArea::vertical()
                .id_salt("director_inspector_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    let mut any_shown = false;

                    if let Some(eid) = session.world.selected_entity {
                        any_shown |= draw_entity_inspector(ui, session, ui_state, eid, &filter);
                        ui.add_space(2.0);
                        if filter.is_empty() {
                            egui::CollapsingHeader::new(
                                RichText::new(format!(
                                    "{} 世界观 Style DNA 与光照",
                                    icons::PALETTE
                                ))
                                .color(Palette::TEXT_SECONDARY)
                                .size(12.2),
                            )
                            .default_open(false)
                            .show(ui, |ui| {
                                draw_world_style_sections(ui, session, ui_state, &filter);
                            });
                        } else {
                            any_shown |= draw_world_style_sections(ui, session, ui_state, &filter);
                        }
                    } else if let Some(lid) = session.world.selected_light {
                        any_shown |= draw_light_inspector(ui, session, ui_state, lid, &filter);
                        ui.add_space(2.0);
                        if filter.is_empty() {
                            egui::CollapsingHeader::new(
                                RichText::new(format!(
                                    "{} 世界观 Style DNA 与光照",
                                    icons::PALETTE
                                ))
                                .color(Palette::TEXT_SECONDARY)
                                .size(12.2),
                            )
                            .default_open(false)
                            .show(ui, |ui| {
                                draw_world_style_sections(ui, session, ui_state, &filter);
                            });
                        } else {
                            any_shown |= draw_world_style_sections(ui, session, ui_state, &filter);
                        }
                    } else {
                        // Smart Empty State: Scene Overview + Style DNA Director Controls
                        if filter.is_empty() {
                            draw_scene_overview_header(ui, session);
                            any_shown = true;
                        }
                        any_shown |= draw_world_style_sections(ui, session, ui_state, &filter);
                    }

                    if !filter.is_empty() && !any_shown {
                        Frame::new()
                            .fill(Palette::BG_CARD)
                            .stroke(Stroke::new(1.0_f32, Palette::BORDER_SUBTLE))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::same(14))
                            .show(ui, |ui| {
                                ui.vertical_centered(|ui| {
                                    ui.label(
                                        RichText::new(format!("未找到匹配 \"{filter}\" 的属性"))
                                            .color(Palette::TEXT_MUTED)
                                            .size(12.0),
                                    );
                                    ui.add_space(6.0);
                                    if ui.button("清除过滤").clicked() {
                                        ui_state.inspector_filter.clear();
                                    }
                                });
                            });
                    }
                });
        });

    let cur_width = resp.response.rect.width().clamp(256.0, 440.0);
    if (cur_width - ui_state.right_panel_width).abs() > 1.5 && !ctx.input(|i| i.pointer.any_down()) {
        ui_state.right_panel_width = cur_width;
        ui_state.save_layout_prefs();
    }

    // Commit pending inspector drag snapshot once mouse button releases
    if !ctx.input(|i| i.pointer.any_down()) {
        if let Some((label, snap)) = ui_state.inspector_edit_snapshot.take() {
            session.push_undo_world(label, snap);
        }
    }
}

fn capture_edit_snapshot(session: &StudioSession, ui_state: &mut UiState, label: &str) {
    if ui_state.inspector_edit_snapshot.is_none() {
        ui_state.inspector_edit_snapshot = Some((label.to_string(), session.world.clone()));
    }
}

fn draw_scene_overview_header(ui: &mut egui::Ui, session: &StudioSession) {
    let res = session.world.style.camera.virtual_resolution;
    section_card(
        ui,
        icons::SPARKLE,
        "导演台总览",
        Some(&format!("{}×{}", res[0], res[1])),
        |ui| {
            ui.horizontal(|ui| {
                stat_chip(
                    ui,
                    icons::CUBE,
                    &format!("{} 实体", session.world.entities.len()),
                    Palette::ACCENT,
                );
                stat_chip(
                    ui,
                    icons::LIGHTBULB,
                    &format!("{} 光源", session.world.lights.len()),
                    Palette::ACCENT_AMBER,
                );
                stat_chip(
                    ui,
                    icons::PALETTE,
                    &format!("{} 色带", session.world.style.palette.ramps.len()),
                    Palette::AI_PURPLE,
                );
            });
            ui.add_space(4.0);
            ui.label(
                RichText::new("提示：点击视口中的物体即可查看属性并拖动 3D 轴；未选中对象时在此直调世界观风格与全局光影。")
                    .color(Palette::TEXT_MUTED)
                    .size(11.0),
            );
        },
    );
}

fn stat_chip(ui: &mut egui::Ui, icon: &str, text: &str, color: Color32) {
    Frame::new()
        .fill(Palette::BG_ELEVATED)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(7, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(format!("{icon} {text}")).color(color).size(11.0));
        });
}

fn draw_entity_inspector(
    ui: &mut egui::Ui,
    session: &mut StudioSession,
    ui_state: &mut UiState,
    eid: u32,
    filter: &str,
) -> bool {
    let Some(idx) = session.world.entities.iter().position(|e| e.id == eid) else {
        return false;
    };
    let pre_world = session.world.clone();
    let is_vox = session.world.entities[idx].vox_asset.is_some();
    let parent_info = session.world.entities[idx].parent_id.and_then(|pid| {
        session
            .world
            .entities
            .iter()
            .find(|e| e.id == pid)
            .map(|p| (pid, p.name.clone()))
    });
    let badge = if is_vox {
        format!("VOX #{eid}")
    } else {
        format!("PRE #{eid}")
    };
    let filtering = !filter.is_empty();
    let mut shown = false;
    let mut detach_parent = false;

    if !filtering || filter_matches(filter, &["实体", "名称", "name", "parent", "父节点", "vox"]) {
        shown = true;
        inspector_section(
            ui,
            "insp_entity_identity",
            if is_vox { Palette::AI_PURPLE } else { Palette::ACCENT },
            if is_vox { icons::CUBE_TRANSPARENT } else { icons::CUBE },
            "选中实体",
            Some(&badge),
            true,
            filtering,
            |ui| {
                ui.horizontal(|ui| {
                    let name_w = (ui.available_width() - 92.0).max(110.0);
                    let resp = ui.add_sized(
                        [name_w, 25.0],
                        egui::TextEdit::singleline(&mut session.world.entities[idx].name),
                    );
                    if resp.changed() {
                        session.dirty = true;
                    }
                    if ui
                        .small_button(icons::CROSSHAIR)
                        .on_hover_text("聚焦镜头到此实体 (F)")
                        .clicked()
                    {
                        ui_state.queue(UiAction::FocusEntity(eid));
                    }
                    if ui
                        .small_button(icons::COPY)
                        .on_hover_text("复制实体 (⌘D)")
                        .clicked()
                    {
                        ui_state.queue(UiAction::DuplicateSelected);
                    }
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(icons::TRASH)
                                    .color(Palette::DANGER_RED)
                                    .size(12.5),
                            )
                            .fill(Palette::DANGER_RED_BG)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(5)),
                        )
                        .on_hover_text("删除实体 (Delete)")
                        .clicked()
                    {
                        ui_state.queue(UiAction::DeleteSelected);
                    }
                });

                ui.add_space(5.0);
                // Parent relationship display + detach button
                Frame::new()
                    .fill(Palette::BG_INPUT)
                    .stroke(Stroke::new(1.0_f32, Palette::BORDER_SUBTLE))
                    .corner_radius(CornerRadius::same(5))
                    .inner_margin(Margin::symmetric(7, 4))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            if let Some((pid, ref pname)) = parent_info {
                                ui.label(
                                    RichText::new(format!("{} 父级: {pname} (#{pid})", icons::TREE_STRUCTURE))
                                        .color(Palette::ACCENT)
                                        .size(11.0),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new(format!("{} 脱离", icons::ARROW_LINE_UP))
                                                        .color(Palette::TEXT_PRIMARY)
                                                        .size(10.5),
                                                )
                                                .fill(Palette::BG_ELEVATED)
                                                .stroke(Stroke::NONE)
                                                .corner_radius(CornerRadius::same(4)),
                                            )
                                            .on_hover_text("脱离父级并移回场景根节点（保持世界位置不变）")
                                            .clicked()
                                        {
                                            detach_parent = true;
                                        }
                                    },
                                );
                            } else {
                                ui.label(
                                    RichText::new(format!("{} 场景根节点 (Root)", icons::TREE_STRUCTURE))
                                        .color(Palette::TEXT_MUTED)
                                        .size(10.8),
                                );
                            }
                        });
                    });

                if let Some(ref vox_path) = session.world.entities[idx].vox_asset {
                    ui.add_space(4.0);
                    Frame::new()
                        .fill(Palette::BG_INPUT)
                        .corner_radius(CornerRadius::same(5))
                        .inner_margin(Margin::symmetric(7, 4))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(format!("{} {vox_path}", icons::FILE))
                                    .color(Palette::AI_PURPLE)
                                    .size(11.0)
                                    .monospace(),
                            );
                        });
                }
            },
        );
    }

    if detach_parent {
        if let Err(err) = session.reparent_entity(eid, None) {
            ui_state.push_toast(ToastKind::Warning, "脱离父级失败", err, None);
        } else {
            ui_state.push_toast(
                ToastKind::Info,
                "已脱离父级",
                format!("实体 #{eid} 已移回场景根层级"),
                None,
            );
        }
        return true;
    }

    // Transform section
    let show_pos = filter_matches(filter, &["坐标", "位置", "position", "pos", "transform", "变换"]);
    let show_yaw = filter_matches(filter, &["朝向", "旋转", "yaw", "rotate", "transform"]);
    let show_pitch = filter_matches(filter, &["俯仰", "旋转", "pitch", "rotate", "transform"]);
    let show_roll = filter_matches(filter, &["横滚", "旋转", "roll", "rotate", "transform"]);
    let show_scale = filter_matches(filter, &["缩放", "大小", "scale", "transform"]);
    let show_sway = filter_matches(filter, &["风场", "摇曳", "sway", "wind"]);
    let show_buoyancy = filter_matches(filter, &["水面", "浮力", "buoyancy", "water"]);
    if show_pos || show_yaw || show_pitch || show_roll || show_scale || show_sway || show_buoyancy {
        shown = true;
        let pos_label = if parent_info.is_some() {
            "局部偏移 (Local m)"
        } else {
            "世界坐标 (World m)"
        };
        inspector_section(
            ui,
            "insp_entity_transform",
            Palette::ACCENT,
            icons::ARROWS_OUT_CARDINAL,
            "空间变换 (Transform)",
            None,
            true,
            filtering,
            |ui| {
                ui.spacing_mut().item_spacing.y = 5.0;
                if show_pos {
                    let pos_mod = session.world.entities[idx].pos.iter().any(|v| v.abs() > 1e-3);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(pos_label)
                                .color(if pos_mod { Palette::TEXT_PRIMARY } else { Palette::TEXT_SECONDARY })
                                .size(11.5),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if pos_mod && revert_icon_button(ui, "重置坐标为 (0, 0, 0)") {
                                session.push_undo_world("Reset entity position".to_string(), pre_world.clone());
                                session.world.entities[idx].pos = [0.0, 0.0, 0.0];
                                session.dirty = true;
                            }
                        });
                    });
                    let (pos_changed, pos_started) =
                        vec3_drag_row(ui, &mut session.world.entities[idx].pos, 0.05);
                    if pos_started && ui_state.inspector_edit_snapshot.is_none() {
                        ui_state.inspector_edit_snapshot =
                            Some(("Move entity".to_string(), pre_world.clone()));
                    }
                    if pos_changed {
                        session.dirty = true;
                    }
                }

                if show_yaw {
                    let is_mod = session.world.entities[idx].yaw_deg.abs() > 0.05;
                    if property_row(ui, "朝向 Yaw", None, is_mod, "重置朝向为 0°", |ui| {
                        let r = ui.add(
                            egui::Slider::new(&mut session.world.entities[idx].yaw_deg, 0.0..=360.0)
                                .suffix("°")
                                .fixed_decimals(0),
                        );
                        if r.drag_started() && ui_state.inspector_edit_snapshot.is_none() {
                            ui_state.inspector_edit_snapshot =
                                Some(("Rotate entity".to_string(), pre_world.clone()));
                        }
                        if r.changed() {
                            session.dirty = true;
                        }
                    }) {
                        session.push_undo_world("Reset Yaw".to_string(), pre_world.clone());
                        session.world.entities[idx].yaw_deg = 0.0;
                        session.dirty = true;
                    }
                }

                if show_pitch {
                    let is_mod = session.world.entities[idx].pitch_deg.abs() > 0.05;
                    if property_row(ui, "俯仰 Pitch", None, is_mod, "重置俯仰为 0°", |ui| {
                        let r = ui.add(
                            egui::Slider::new(&mut session.world.entities[idx].pitch_deg, -45.0..=45.0)
                                .suffix("°")
                                .fixed_decimals(1),
                        );
                        if r.drag_started() && ui_state.inspector_edit_snapshot.is_none() {
                            ui_state.inspector_edit_snapshot =
                                Some(("Pitch entity".to_string(), pre_world.clone()));
                        }
                        if r.changed() {
                            session.dirty = true;
                        }
                    }) {
                        session.push_undo_world("Reset Pitch".to_string(), pre_world.clone());
                        session.world.entities[idx].pitch_deg = 0.0;
                        session.dirty = true;
                    }
                }

                if show_roll {
                    let is_mod = session.world.entities[idx].roll_deg.abs() > 0.05;
                    if property_row(ui, "横滚 Roll", None, is_mod, "重置横滚为 0°", |ui| {
                        let r = ui.add(
                            egui::Slider::new(&mut session.world.entities[idx].roll_deg, -45.0..=45.0)
                                .suffix("°")
                                .fixed_decimals(1),
                        );
                        if r.drag_started() && ui_state.inspector_edit_snapshot.is_none() {
                            ui_state.inspector_edit_snapshot =
                                Some(("Roll entity".to_string(), pre_world.clone()));
                        }
                        if r.changed() {
                            session.dirty = true;
                        }
                    }) {
                        session.push_undo_world("Reset Roll".to_string(), pre_world.clone());
                        session.world.entities[idx].roll_deg = 0.0;
                        session.dirty = true;
                    }
                }

                if show_scale {
                    let is_mod = (session.world.entities[idx].scale - 1.0).abs() > 0.01;
                    if property_row(ui, "缩放 Scale", None, is_mod, "重置缩放为 1.00×", |ui| {
                        let r = ui.add(
                            egui::Slider::new(&mut session.world.entities[idx].scale, 0.2..=4.0)
                                .suffix("×")
                                .fixed_decimals(2),
                        );
                        if r.drag_started() && ui_state.inspector_edit_snapshot.is_none() {
                            ui_state.inspector_edit_snapshot =
                                Some(("Scale entity".to_string(), pre_world.clone()));
                        }
                        if r.changed() {
                            session.dirty = true;
                        }
                    }) {
                        session.push_undo_world("Reset Scale".to_string(), pre_world.clone());
                        session.world.entities[idx].scale = 1.0;
                        session.dirty = true;
                    }
                }

                if show_sway {
                    let is_mod = session.world.entities[idx].sway_strength.abs() > 0.01;
                    if property_row(ui, "风场摇曳", None, is_mod, "重置风场摇曳为 0.00", |ui| {
                        let r = ui.add(
                            egui::Slider::new(
                                &mut session.world.entities[idx].sway_strength,
                                0.0..=2.0,
                            )
                            .fixed_decimals(2),
                        );
                        if r.drag_started() && ui_state.inspector_edit_snapshot.is_none() {
                            ui_state.inspector_edit_snapshot =
                                Some(("Entity sway".to_string(), pre_world.clone()));
                        }
                        if r.changed() {
                            session.dirty = true;
                        }
                    }) {
                        session.push_undo_world("Reset Sway".to_string(), pre_world.clone());
                        session.world.entities[idx].sway_strength = 0.0;
                        session.dirty = true;
                    }
                }

                if show_buoyancy {
                    let mut has_buoyancy = session.world.entities[idx].buoyancy.is_some();
                    if property_row(ui, "水面浮力", None, has_buoyancy, "关闭水面浮力", |ui| {
                        if ui.checkbox(&mut has_buoyancy, "启用 4 点浮力").changed() {
                            session.push_undo_world("Toggle buoyancy".to_string(), pre_world.clone());
                            session.world.entities[idx].buoyancy = if has_buoyancy {
                                Some(BuoyancyBody::default())
                            } else {
                                None
                            };
                            session.dirty = true;
                        }
                    }) {
                        session.push_undo_world("Disable buoyancy".to_string(), pre_world.clone());
                        session.world.entities[idx].buoyancy = None;
                        session.dirty = true;
                    }
                }
            },
        );
    }

    // Material & Physics section
    let show_tint = filter_matches(filter, &["染色", "颜色", "tint", "color", "材质", "material"]);
    let show_emissive = filter_matches(filter, &["自发光", "发光", "emissive", "gi", "材质"]);
    let show_flags = filter_matches(filter, &["显示", "active", "碰撞", "solid", "物理"]);
    if show_tint || show_emissive || show_flags {
        shown = true;
        inspector_section(
            ui,
            "insp_entity_material",
            Palette::AI_PURPLE,
            icons::PAINT_BRUSH,
            "材质与物理",
            None,
            true,
            filtering,
            |ui| {
                ui.spacing_mut().item_spacing.y = 5.0;
                if show_tint {
                    let c = session.world.entities[idx].color;
                    let is_mod = (c[0] - 1.0).abs() > 0.01
                        || (c[1] - 1.0).abs() > 0.01
                        || (c[2] - 1.0).abs() > 0.01;
                    if property_row(ui, "染色 Tint", None, is_mod, "重置染色为纯白", |ui| {
                        if ui
                            .color_edit_button_rgb(&mut session.world.entities[idx].color)
                            .changed()
                        {
                            session.dirty = true;
                        }
                    }) {
                        session.push_undo_world("Reset Tint".to_string(), pre_world.clone());
                        session.world.entities[idx].color = [1.0, 1.0, 1.0];
                        session.dirty = true;
                    }
                }

                if show_emissive {
                    let is_mod = session.world.entities[idx].emissive.abs() > 0.01;
                    if property_row(
                        ui,
                        "自发光",
                        Some("在 2× 超采样像素 Resolve 中保留发光峰值，并参与 Compute Voxel GI 漫反射溢色"),
                        is_mod,
                        "重置自发光为 0.00",
                        |ui| {
                            let r = ui.add(
                                egui::Slider::new(
                                    &mut session.world.entities[idx].emissive,
                                    0.0..=2.0,
                                )
                                .fixed_decimals(2),
                            );
                            if r.drag_started() && ui_state.inspector_edit_snapshot.is_none() {
                                ui_state.inspector_edit_snapshot =
                                    Some(("Edit emissive".to_string(), pre_world.clone()));
                            }
                            if r.changed() {
                                session.dirty = true;
                            }
                        },
                    ) {
                        session.push_undo_world("Reset Emissive".to_string(), pre_world.clone());
                        session.world.entities[idx].emissive = 0.0;
                        session.dirty = true;
                    }
                }

                if show_flags {
                    let active_mod = !session.world.entities[idx].active;
                    if property_row(ui, "显示 Active", None, active_mod, "恢复显示", |ui| {
                        if ui
                            .checkbox(&mut session.world.entities[idx].active, "在场景中可见")
                            .changed()
                        {
                            session.dirty = true;
                        }
                    }) {
                        session.push_undo_world("Reset Active".to_string(), pre_world.clone());
                        session.world.entities[idx].active = true;
                        session.dirty = true;
                    }

                    let solid_mod = !session.world.entities[idx].solid;
                    if property_row(ui, "碰撞 Solid", None, solid_mod, "恢复碰撞阻挡", |ui| {
                        if ui
                            .checkbox(&mut session.world.entities[idx].solid, "阻挡角色移动")
                            .changed()
                        {
                            session.dirty = true;
                        }
                    }) {
                        session.push_undo_world("Reset Solid".to_string(), pre_world.clone());
                        session.world.entities[idx].solid = true;
                        session.dirty = true;
                    }
                }
            },
        );
    }
    shown
}

fn draw_light_inspector(
    ui: &mut egui::Ui,
    session: &mut StudioSession,
    ui_state: &mut UiState,
    lid: u32,
    filter: &str,
) -> bool {
    let Some(idx) = session.world.lights.iter().position(|l| l.id == lid) else {
        return false;
    };
    let pre_world = session.world.clone();
    let filtering = !filter.is_empty();

    let show_pos = filter_matches(filter, &["位置", "坐标", "pos", "光源", "light"]);
    let show_color = filter_matches(filter, &["光色", "颜色", "color", "light"]);
    let show_radius = filter_matches(filter, &["半径", "radius", "light"]);
    let show_intensity = filter_matches(filter, &["强度", "intensity", "light"]);
    let show_flicker = filter_matches(filter, &["摇曳", "火光", "flicker", "light"]);
    let show_cone = filter_matches(filter, &["锥角", "聚光", "cone", "spot", "light"]);
    let show_wet = filter_matches(filter, &["湿面", "高光", "wet", "specular", "light"]);

    if !(show_pos || show_color || show_radius || show_intensity || show_flicker || show_cone || show_wet)
    {
        return false;
    }

    inspector_section(
        ui,
        "insp_point_light",
        Palette::ACCENT_AMBER,
        icons::LIGHTBULB,
        "动态点光源",
        Some(&format!("L#{lid}")),
        true,
        filtering,
        |ui| {
            ui.spacing_mut().item_spacing.y = 5.0;
            ui.horizontal(|ui| {
                let name_w = (ui.available_width() - 92.0).max(110.0);
                if ui
                    .add_sized(
                        [name_w, 25.0],
                        egui::TextEdit::singleline(&mut session.world.lights[idx].name),
                    )
                    .changed()
                {
                    session.dirty = true;
                }
                if ui
                    .small_button(icons::CROSSHAIR)
                    .on_hover_text("聚焦到此光源 (F)")
                    .clicked()
                {
                    ui_state.queue(UiAction::FocusLight(lid));
                }
                if ui
                    .small_button(icons::COPY)
                    .on_hover_text("复制光源 (⌘D)")
                    .clicked()
                {
                    ui_state.queue(UiAction::DuplicateSelected);
                }
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(icons::TRASH)
                                .color(Palette::DANGER_RED)
                                .size(12.5),
                        )
                        .fill(Palette::DANGER_RED_BG)
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(5)),
                    )
                    .on_hover_text("删除光源")
                    .clicked()
                {
                    ui_state.queue(UiAction::DeleteSelected);
                }
            });

            if show_pos {
                ui.add_space(3.0);
                ui.label(RichText::new("光源位置 (m)").color(Palette::TEXT_SECONDARY).size(11.5));
                let (pos_changed, pos_started) =
                    vec3_drag_row(ui, &mut session.world.lights[idx].pos, 0.05);
                if pos_started && ui_state.inspector_edit_snapshot.is_none() {
                    ui_state.inspector_edit_snapshot =
                        Some(("Move light".to_string(), pre_world.clone()));
                }
                if pos_changed {
                    session.dirty = true;
                }
            }

            if show_color {
                let def_col = [1.0_f32, 0.85, 0.55];
                let c = session.world.lights[idx].color;
                let is_mod = (c[0] - def_col[0]).abs() > 0.02
                    || (c[1] - def_col[1]).abs() > 0.02
                    || (c[2] - def_col[2]).abs() > 0.02;
                if property_row(ui, "光色", None, is_mod, "重置为暖光默认色", |ui| {
                    if ui
                        .color_edit_button_rgb(&mut session.world.lights[idx].color)
                        .changed()
                    {
                        session.dirty = true;
                    }
                }) {
                    session.push_undo_world("Reset light color".to_string(), pre_world.clone());
                    session.world.lights[idx].color = def_col;
                    session.dirty = true;
                }
            }

            if show_radius {
                let is_mod = (session.world.lights[idx].radius - 6.0).abs() > 0.05;
                if property_row(ui, "影响半径", None, is_mod, "重置半径为 6.0m", |ui| {
                    let r = ui.add(
                        egui::Slider::new(&mut session.world.lights[idx].radius, 0.5..=20.0)
                            .suffix("m")
                            .fixed_decimals(1),
                    );
                    if r.drag_started() && ui_state.inspector_edit_snapshot.is_none() {
                        ui_state.inspector_edit_snapshot =
                            Some(("Light radius".to_string(), pre_world.clone()));
                    }
                    if r.changed() {
                        session.dirty = true;
                    }
                }) {
                    session.push_undo_world("Reset light radius".to_string(), pre_world.clone());
                    session.world.lights[idx].radius = 6.0;
                    session.dirty = true;
                }
            }

            if show_intensity {
                let is_mod = (session.world.lights[idx].intensity - 1.5).abs() > 0.02;
                if property_row(ui, "光照强度", None, is_mod, "重置强度为 1.50", |ui| {
                    let r = ui.add(
                        egui::Slider::new(&mut session.world.lights[idx].intensity, 0.0..=5.0)
                            .fixed_decimals(2),
                    );
                    if r.drag_started() && ui_state.inspector_edit_snapshot.is_none() {
                        ui_state.inspector_edit_snapshot =
                            Some(("Light intensity".to_string(), pre_world.clone()));
                    }
                    if r.changed() {
                        session.dirty = true;
                    }
                }) {
                    session.push_undo_world("Reset light intensity".to_string(), pre_world.clone());
                    session.world.lights[idx].intensity = 1.5;
                    session.dirty = true;
                }
            }

            if show_flicker {
                let is_mod = session.world.lights[idx].flicker.abs() > 0.01;
                if property_row(ui, "火光摇曳", None, is_mod, "重置摇曳为 0.00", |ui| {
                    if ui
                        .add(
                            egui::Slider::new(&mut session.world.lights[idx].flicker, 0.0..=0.5)
                                .fixed_decimals(2),
                        )
                        .changed()
                    {
                        session.dirty = true;
                    }
                }) {
                    session.push_undo_world("Reset light flicker".to_string(), pre_world.clone());
                    session.world.lights[idx].flicker = 0.0;
                    session.dirty = true;
                }
            }

            if show_cone {
                let in_mod = (session.world.lights[idx].inner_cone_deg - 180.0).abs() > 0.5;
                if property_row(ui, "内锥角", None, in_mod, "重置内锥角为 180°", |ui| {
                    if ui
                        .add(
                            egui::Slider::new(
                                &mut session.world.lights[idx].inner_cone_deg,
                                5.0..=180.0,
                            )
                            .suffix("°")
                            .fixed_decimals(0),
                        )
                        .changed()
                    {
                        session.dirty = true;
                    }
                }) {
                    session.push_undo_world("Reset inner cone".to_string(), pre_world.clone());
                    session.world.lights[idx].inner_cone_deg = 180.0;
                    session.dirty = true;
                }

                let out_mod = (session.world.lights[idx].outer_cone_deg - 180.0).abs() > 0.5;
                if property_row(ui, "外锥角", None, out_mod, "重置外锥角为 180°", |ui| {
                    if ui
                        .add(
                            egui::Slider::new(
                                &mut session.world.lights[idx].outer_cone_deg,
                                5.0..=180.0,
                            )
                            .suffix("°")
                            .fixed_decimals(0),
                        )
                        .changed()
                    {
                        session.dirty = true;
                    }
                }) {
                    session.push_undo_world("Reset outer cone".to_string(), pre_world.clone());
                    session.world.lights[idx].outer_cone_deg = 180.0;
                    session.dirty = true;
                }
            }

            if show_wet {
                let is_mod = (session.world.lights[idx].wet_specular_boost - 1.0).abs() > 0.02;
                if property_row(ui, "湿面高光", None, is_mod, "重置湿面高光为 1.00", |ui| {
                    if ui
                        .add(
                            egui::Slider::new(
                                &mut session.world.lights[idx].wet_specular_boost,
                                0.0..=4.0,
                            )
                            .fixed_decimals(2),
                        )
                        .changed()
                    {
                        session.dirty = true;
                    }
                }) {
                    session.push_undo_world("Reset wet specular".to_string(), pre_world.clone());
                    session.world.lights[idx].wet_specular_boost = 1.0;
                    session.dirty = true;
                }
            }
        },
    );
    true
}

fn draw_world_style_sections(
    ui: &mut egui::Ui,
    session: &mut StudioSession,
    ui_state: &mut UiState,
    filter: &str,
) -> bool {
    let filtering = !filter.is_empty();
    let mut shown = false;
    let def_settings = RenderSettings::default();
    let def_style = StyleDna::default();
    let def_field = SpatialFieldConfig::default();
    let def_water = ReactiveSurfaceConfig::default();
    let pre_world = session.world.clone();

    // 1. Style DNA Preset Cards + Live OKLab Ramp Matrix
    if filter_matches(filter, &["style", "dna", "风格", "世界观", "色板", "palette", "oklab"]) {
        shown = true;
        let current_name = session.world.style.name.clone();
        inspector_section(
            ui,
            "insp_world_style_dna",
            Palette::AI_PURPLE,
            icons::PALETTE,
            "世界观 Style DNA",
            Some(&current_name),
            true,
            filtering,
            |ui| {
                let presets = [
                    (
                        "cozy-pastel",
                        "柔和手绘",
                        "Cozy Pastel · 暖阳像素",
                        StyleDna::default(),
                    ),
                    (
                        "coastal-clockwork",
                        "海岸发条",
                        "Coastal Clockwork · 明朗海风",
                        StyleDna::preset_coastal_clockwork(),
                    ),
                    (
                        "neon-noir",
                        "赛博霓虹",
                        "Neon Noir · 霓虹夜雨",
                        StyleDna::preset_neon_noir(),
                    ),
                    (
                        "dungeon-ember",
                        "地牢余烬",
                        "Dungeon Ember · 暖火古堡",
                        StyleDna::preset_dungeon_ember(),
                    ),
                ];
                for (id, zh_name, sub, dna) in &presets {
                    let active = current_name.eq_ignore_ascii_case(id)
                        || (*id == "cozy-pastel" && current_name == "cozy-pastel");
                    if style_preset_card(ui, id, zh_name, sub, dna, active).clicked() {
                        ui_state.queue(UiAction::ApplyStylePreset((*id).to_string()));
                    }
                }

                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("实时 OKLab 色阶展开表")
                            .color(Palette::TEXT_MUTED)
                            .size(10.5),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("{} 阶", session.world.style.palette.ramp_steps))
                                .color(Palette::TEXT_MUTED)
                                .size(10.0)
                                .monospace(),
                        );
                    });
                });
                draw_palette_ramp_matrix(ui, &session.world.style);
            },
        );
    }

    // 2. Atmosphere, Day/Night & Compute Voxel GI
    let show_night = filter_matches(filter, &["昼夜", "夜晚", "night", "大气", "光照"]);
    let show_sun = filter_matches(filter, &["太阳", "方位", "仰角", "sun", "compass", "光照"]);
    let show_tod = filter_matches(filter, &["昼夜", "时刻", "time", "lut"]);
    let show_wetness = filter_matches(filter, &["湿度", "雨", "wetness", "大气"]);
    let show_fog = filter_matches(filter, &["雾", "fog", "远景", "大气"]);
    let show_gi = filter_matches(filter, &["gi", "全局光", "漫反射", "自发光", "溢色", "voxel"]);
    if show_night || show_sun || show_tod || show_wetness || show_fog || show_gi {
        shown = true;
        inspector_section(
            ui,
            "insp_world_atmo_gi",
            Palette::ACCENT_AMBER,
            icons::SUN_HORIZON,
            "大气与全局光照",
            None,
            true,
            filtering,
            |ui| {
                ui.spacing_mut().item_spacing.y = 5.0;
                if show_night {
                    let (night_changed, night_started) =
                        day_night_slider(ui, &mut session.world.settings.night);
                    if night_started {
                        capture_edit_snapshot(session, ui_state, "Adjust Day/Night");
                    }
                    if night_changed {
                        session.dirty = true;
                    }
                }

                if show_sun {
                    ui.add_space(3.0);
                    let (sun_changed, sun_started) = sun_compass_widget(
                        ui,
                        &mut session.world.settings.sun_azimuth_deg,
                        &mut session.world.settings.sun_elevation_deg,
                    );
                    if sun_started {
                        capture_edit_snapshot(session, ui_state, "Adjust Sun Direction");
                    }
                    if sun_changed {
                        session.dirty = true;
                    }
                }

                if show_tod {
                    let mut tod = session.world.settings.effective_time_of_day();
                    let is_mod = session.world.settings.time_of_day.is_some();
                    if property_row(
                        ui,
                        "昼夜 LUT",
                        Some("0.0=正午，0.5=黄昏，1.0=深夜（驱动 3 层色板 LUT）"),
                        is_mod,
                        "恢复跟随默认昼夜",
                        |ui| {
                            let r = ui.add(egui::Slider::new(&mut tod, 0.0..=1.0).fixed_decimals(2));
                            if r.drag_started() {
                                capture_edit_snapshot(session, ui_state, "Adjust Time of Day");
                            }
                            if r.changed() {
                                session.world.settings.time_of_day = Some(tod);
                                session.dirty = true;
                            }
                        },
                    ) {
                        session.push_undo_world("Reset Time of Day".to_string(), pre_world.clone());
                        session.world.settings.time_of_day = None;
                        session.dirty = true;
                    }
                }

                if show_wetness {
                    let is_mod = (session.world.settings.global_wetness - def_settings.global_wetness).abs() > 0.01;
                    if property_row(
                        ui,
                        "全局湿度",
                        Some("叠加地表雨后水渍与湿面破碎高光"),
                        is_mod,
                        "重置全局湿度为默认",
                        |ui| {
                            let r = ui.add(
                                egui::Slider::new(
                                    &mut session.world.settings.global_wetness,
                                    0.0..=1.0,
                                )
                                .fixed_decimals(2),
                            );
                            if r.drag_started() {
                                capture_edit_snapshot(session, ui_state, "Adjust Global Wetness");
                            }
                            if r.changed() {
                                session.dirty = true;
                            }
                        },
                    ) {
                        session.push_undo_world("Reset Wetness".to_string(), pre_world.clone());
                        session.world.settings.global_wetness = def_settings.global_wetness;
                        session.dirty = true;
                    }
                }

                if show_fog {
                    let is_mod = (session.world.settings.fog_density - def_settings.fog_density).abs() > 0.001;
                    if property_row(
                        ui,
                        "远景雾浓度",
                        Some("基于像素解析深度叠加远景大气雾"),
                        is_mod,
                        "重置远景雾浓度为默认",
                        |ui| {
                            let r = ui.add(
                                egui::Slider::new(
                                    &mut session.world.settings.fog_density,
                                    0.0..=0.25,
                                )
                                .fixed_decimals(3),
                            );
                            if r.drag_started() {
                                capture_edit_snapshot(session, ui_state, "Adjust Fog Density");
                            }
                            if r.changed() {
                                session.dirty = true;
                            }
                        },
                    ) {
                        session.push_undo_world("Reset Fog".to_string(), pre_world.clone());
                        session.world.settings.fog_density = def_settings.fog_density;
                        session.dirty = true;
                    }
                }

                if show_gi {
                    ui.separator();
                    if ui
                        .checkbox(
                            &mut session.world.style.voxel_gi.enabled,
                            "开启实时体素全局光 (Compute Voxel GI)",
                        )
                        .on_hover_text("在 GPU Compute Shader 中执行 3D DDA 软阴影与灯笼漫反射溢色")
                        .changed()
                    {
                        session.dirty = true;
                    }

                    ui.add_enabled_ui(session.world.style.voxel_gi.enabled, |ui| {
                        let gi_mod = (session.world.style.voxel_gi.gi_intensity
                            - def_style.voxel_gi.gi_intensity)
                            .abs()
                            > 0.01;
                        if property_row(
                            ui,
                            "GI 漫反射",
                            Some("控制体素软阴影补光与环境间色溢出的强度"),
                            gi_mod,
                            "重置 GI 漫反射强度为默认",
                            |ui| {
                                let r = ui.add(
                                    egui::Slider::new(
                                        &mut session.world.style.voxel_gi.gi_intensity,
                                        0.0..=2.0,
                                    )
                                    .fixed_decimals(2),
                                );
                                if r.drag_started() {
                                    capture_edit_snapshot(session, ui_state, "Adjust GI Intensity");
                                }
                                if r.changed() {
                                    session.dirty = true;
                                }
                            },
                        ) {
                            session.push_undo_world("Reset GI Intensity".to_string(), pre_world.clone());
                            session.world.style.voxel_gi.gi_intensity =
                                def_style.voxel_gi.gi_intensity;
                            session.dirty = true;
                        }

                        let em_mod = (session.world.style.voxel_gi.emissive_boost
                            - def_style.voxel_gi.emissive_boost)
                            .abs()
                            > 0.01;
                        if property_row(
                            ui,
                            "自发光溢色",
                            Some("放大灯笼、晶体等自发光体素对周围墙面的染色范围"),
                            em_mod,
                            "重置自发光溢色为默认",
                            |ui| {
                                let r = ui.add(
                                    egui::Slider::new(
                                        &mut session.world.style.voxel_gi.emissive_boost,
                                        0.0..=4.0,
                                    )
                                    .fixed_decimals(2),
                                );
                                if r.drag_started() {
                                    capture_edit_snapshot(session, ui_state, "Adjust GI Emissive");
                                }
                                if r.changed() {
                                    session.dirty = true;
                                }
                            },
                        ) {
                            session.push_undo_world("Reset GI Emissive".to_string(), pre_world.clone());
                            session.world.style.voxel_gi.emissive_boost =
                                def_style.voxel_gi.emissive_boost;
                            session.dirty = true;
                        }
                    });
                }
            },
        );
    }

    // 3. Pixel Compression & Voxel Scale
    let show_vpm = filter_matches(filter, &["体素", "密度", "vox", "scale", "尺度", "像素"]);
    let show_dither = filter_matches(filter, &["抖动", "dither", "bayer", "像素"]);
    let show_outline = filter_matches(filter, &["轮廓", "描边", "outline", "像素"]);
    if show_vpm || show_dither || show_outline {
        shown = true;
        inspector_section(
            ui,
            "insp_world_pixel_comp",
            Palette::ACCENT,
            icons::GRID_FOUR,
            "像素压缩与物理尺度",
            None,
            true,
            filtering,
            |ui| {
                ui.spacing_mut().item_spacing.y = 5.0;
                if show_vpm {
                    let is_mod = (session.world.style.scale.vox_per_meter
                        - def_style.scale.vox_per_meter)
                        .abs()
                        > 0.1;
                    if property_row(
                        ui,
                        "体素密度",
                        Some("每米世界空间包含多少个体素（Vox/m），越大模型细节越精细"),
                        is_mod,
                        "重置体素密度为默认",
                        |ui| {
                            let r = ui.add(
                                egui::Slider::new(
                                    &mut session.world.style.scale.vox_per_meter,
                                    4.0..=64.0,
                                )
                                .suffix(" v/m")
                                .fixed_decimals(0),
                            );
                            if r.drag_started() {
                                capture_edit_snapshot(session, ui_state, "Adjust Vox/m");
                            }
                            if r.changed() {
                                session.dirty = true;
                            }
                        },
                    ) {
                        session.push_undo_world("Reset Vox/m".to_string(), pre_world.clone());
                        session.world.style.scale.vox_per_meter = def_style.scale.vox_per_meter;
                        session.dirty = true;
                    }
                }

                if show_dither {
                    let is_mod = (session.world.style.pixel_compression.dither_strength
                        - def_style.pixel_compression.dither_strength)
                        .abs()
                        > 0.01;
                    if property_row(
                        ui,
                        "抖动过渡",
                        Some("Bayer 4×4 有序像素抖动强度，让明暗交界更有手绘颗粒感"),
                        is_mod,
                        "重置抖动强度为默认",
                        |ui| {
                            let r = ui.add(
                                egui::Slider::new(
                                    &mut session.world.style.pixel_compression.dither_strength,
                                    0.0..=1.0,
                                )
                                .fixed_decimals(2),
                            );
                            if r.drag_started() {
                                capture_edit_snapshot(session, ui_state, "Adjust Dither");
                            }
                            if r.changed() {
                                session.dirty = true;
                            }
                        },
                    ) {
                        session.push_undo_world("Reset Dither".to_string(), pre_world.clone());
                        session.world.style.pixel_compression.dither_strength =
                            def_style.pixel_compression.dither_strength;
                        session.dirty = true;
                    }
                }

                if show_outline {
                    let is_mod = session.world.style.pixel_compression.silhouette_outline_px
                        != def_style.pixel_compression.silhouette_outline_px;
                    if property_row(
                        ui,
                        "轮廓描边",
                        Some("在物体深度/ID 边界绘制的像素级外描边宽度 (0~2px)"),
                        is_mod,
                        "重置轮廓描边为默认",
                        |ui| {
                            let r = ui.add(
                                egui::Slider::new(
                                    &mut session.world.style.pixel_compression.silhouette_outline_px,
                                    0..=2,
                                )
                                .suffix(" px"),
                            );
                            if r.drag_started() {
                                capture_edit_snapshot(session, ui_state, "Adjust Outline");
                            }
                            if r.changed() {
                                session.dirty = true;
                            }
                        },
                    ) {
                        session.push_undo_world("Reset Outline".to_string(), pre_world.clone());
                        session.world.style.pixel_compression.silhouette_outline_px =
                            def_style.pixel_compression.silhouette_outline_px;
                        session.dirty = true;
                    }
                }
            },
        );
    }

    // 4. V4 Living World: Spatial Wind Field, Reactive Water & GPU Particles
    let show_wind = filter_matches(filter, &["风场", "风力", "阵风", "wind", "field", "v4"]);
    let show_water = filter_matches(filter, &["水面", "水位", "焦散", "倒影", "water", "caustic", "v4"]);
    let show_particles = filter_matches(filter, &["粒子", "gpu", "particle", "emitter", "v4"]);
    if show_wind || show_water || show_particles {
        shown = true;
        inspector_section(
            ui,
            "insp_world_v4_fields",
            Palette::PLAY_GREEN,
            icons::WIND,
            "动态世界与物理场 (V4)",
            None,
            false,
            filtering,
            |ui| {
                ui.spacing_mut().item_spacing.y = 5.0;
                if show_wind {
                    if ui
                        .checkbox(
                            &mut session.world.spatial_field.enabled,
                            "启用空间风场 (Spatial Field)",
                        )
                        .changed()
                    {
                        session.dirty = true;
                    }
                    ui.add_enabled_ui(session.world.spatial_field.enabled, |ui| {
                        let s_mod = (session.world.spatial_field.strength_scale
                            - def_field.strength_scale)
                            .abs()
                            > 0.01;
                        if property_row(ui, "风力倍率", None, s_mod, "重置风力倍率为默认", |ui| {
                            if ui
                                .add(
                                    egui::Slider::new(
                                        &mut session.world.spatial_field.strength_scale,
                                        0.0..=5.0,
                                    )
                                    .fixed_decimals(2),
                                )
                                .changed()
                            {
                                session.dirty = true;
                            }
                        }) {
                            session.push_undo_world("Reset Wind Strength".to_string(), pre_world.clone());
                            session.world.spatial_field.strength_scale = def_field.strength_scale;
                            session.dirty = true;
                        }

                        let w_mod = (session.world.spatial_field.wave_speed - def_field.wave_speed).abs() > 0.05;
                        if property_row(ui, "阵风波速", None, w_mod, "重置阵风波速为默认", |ui| {
                            if ui
                                .add(
                                    egui::Slider::new(
                                        &mut session.world.spatial_field.wave_speed,
                                        0.5..=20.0,
                                    )
                                    .fixed_decimals(1),
                                )
                                .changed()
                            {
                                session.dirty = true;
                            }
                        }) {
                            session.push_undo_world("Reset Wave Speed".to_string(), pre_world.clone());
                            session.world.spatial_field.wave_speed = def_field.wave_speed;
                            session.dirty = true;
                        }
                    });
                }

                if show_water {
                    if show_wind {
                        ui.separator();
                    }
                    if ui
                        .checkbox(
                            &mut session.world.water_surface.enabled,
                            "启用交互水面 (Gerstner + 焦散 + 倒影)",
                        )
                        .changed()
                    {
                        session.dirty = true;
                    }
                    ui.add_enabled_ui(session.world.water_surface.enabled, |ui| {
                        let y_mod = (session.world.water_surface.water_level_y
                            - def_water.water_level_y)
                            .abs()
                            > 0.01;
                        if property_row(ui, "水位高度", None, y_mod, "重置水位高度为默认", |ui| {
                            if ui
                                .add(
                                    egui::Slider::new(
                                        &mut session.world.water_surface.water_level_y,
                                        -1.0..=2.0,
                                    )
                                    .suffix("m")
                                    .fixed_decimals(2),
                                )
                                .changed()
                            {
                                session.dirty = true;
                            }
                        }) {
                            session.push_undo_world("Reset Water Level".to_string(), pre_world.clone());
                            session.world.water_surface.water_level_y = def_water.water_level_y;
                            session.dirty = true;
                        }

                        let c_mod = (session.world.water_surface.caustic_intensity
                            - def_water.caustic_intensity)
                            .abs()
                            > 0.01;
                        if property_row(ui, "焦散强度", None, c_mod, "重置焦散强度为默认", |ui| {
                            if ui
                                .add(
                                    egui::Slider::new(
                                        &mut session.world.water_surface.caustic_intensity,
                                        0.0..=1.5,
                                    )
                                    .fixed_decimals(2),
                                )
                                .changed()
                            {
                                session.dirty = true;
                            }
                        }) {
                            session.push_undo_world("Reset Caustic".to_string(), pre_world.clone());
                            session.world.water_surface.caustic_intensity =
                                def_water.caustic_intensity;
                            session.dirty = true;
                        }

                        let r_mod = (session.world.water_surface.reflection_intensity
                            - def_water.reflection_intensity)
                            .abs()
                            > 0.01;
                        if property_row(ui, "倒影强度", None, r_mod, "重置倒影强度为默认", |ui| {
                            if ui
                                .add(
                                    egui::Slider::new(
                                        &mut session.world.water_surface.reflection_intensity,
                                        0.0..=2.0,
                                    )
                                    .fixed_decimals(2),
                                )
                                .changed()
                            {
                                session.dirty = true;
                            }
                        }) {
                            session.push_undo_world("Reset Reflection".to_string(), pre_world.clone());
                            session.world.water_surface.reflection_intensity =
                                def_water.reflection_intensity;
                            session.dirty = true;
                        }
                    });
                }

                if show_particles {
                    if let Some(emitter) = session.world.emitters.first_mut() {
                        if show_wind || show_water {
                            ui.separator();
                        }
                        let mut gpu_mode = emitter.sim_mode == ParticleSimMode::GpuStateful;
                        if ui
                            .checkbox(&mut gpu_mode, "主粒子发射器使用 GPU Compute 模式")
                            .changed()
                        {
                            emitter.sim_mode = if gpu_mode {
                                ParticleSimMode::GpuStateful
                            } else {
                                ParticleSimMode::LegacyAnalytic
                            };
                            session.world.sim_epoch = session.world.sim_epoch.wrapping_add(1);
                            session.dirty = true;
                        }
                        if gpu_mode {
                            let mut max_p = emitter.max_particles.clamp(64, 32_768);
                            if property_row(ui, "粒子配额", None, false, "", |ui| {
                                if ui
                                    .add(egui::Slider::new(&mut max_p, 64..=32_768))
                                    .changed()
                                {
                                    emitter.max_particles = max_p;
                                    session.dirty = true;
                                }
                            }) {}
                        }
                    }
                }
            },
        );
    }
    shown
}
