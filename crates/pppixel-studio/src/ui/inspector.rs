use egui::{Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use egui_phosphor::regular as icons;
use pppixel_core::{water::BuoyancyBody, ParticleSimMode, StyleDna};

use crate::session::StudioSession;

use super::state::{UiAction, UiState};
use super::theme::Palette;
use super::widgets::{
    day_night_slider, draw_palette_ramp_matrix, label_with_tooltip, section_card,
    style_preset_card, sun_compass_widget, vec3_drag_row,
};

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

    egui::SidePanel::right("director_inspector")
        .resizable(true)
        .default_width(284.0)
        .width_range(256.0..=420.0)
        .frame(panel_frame)
        .show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;

                    if let Some(eid) = session.world.selected_entity {
                        draw_entity_inspector(ui, session, ui_state, eid);
                        ui.add_space(2.0);
                        egui::CollapsingHeader::new(
                            RichText::new(format!(
                                "{} 世界观 Style DNA 与光照",
                                icons::PALETTE
                            ))
                            .color(Palette::TEXT_SECONDARY)
                            .size(12.5),
                        )
                        .default_open(false)
                        .show(ui, |ui| {
                            draw_world_style_sections(ui, session, ui_state);
                        });
                    } else if let Some(lid) = session.world.selected_light {
                        draw_light_inspector(ui, session, ui_state, lid);
                        ui.add_space(2.0);
                        egui::CollapsingHeader::new(
                            RichText::new(format!(
                                "{} 世界观 Style DNA 与光照",
                                icons::PALETTE
                            ))
                            .color(Palette::TEXT_SECONDARY)
                            .size(12.5),
                        )
                        .default_open(false)
                        .show(ui, |ui| {
                            draw_world_style_sections(ui, session, ui_state);
                        });
                    } else {
                        // Smart Empty State: Scene Overview + Style DNA Director Controls
                        draw_scene_overview_header(ui, session);
                        draw_world_style_sections(ui, session, ui_state);
                    }

                    if !session.reload_log.is_empty() {
                        draw_reload_history_card(ui, session);
                    }
                });
        });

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
) {
    let Some(idx) = session.world.entities.iter().position(|e| e.id == eid) else {
        return;
    };
    let pre_world = session.world.clone();
    let is_vox = session.world.entities[idx].vox_asset.is_some();
    let badge = if is_vox {
        format!("VOX #{eid}")
    } else {
        format!("PRE #{eid}")
    };

    section_card(ui, icons::CUBE, "选中实体", Some(&badge), |ui| {
        ui.horizontal(|ui| {
            let name_w = (ui.available_width() - 92.0).max(110.0);
            let resp = ui.add_sized(
                [name_w, 26.0],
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
    });

    section_card(ui, icons::ARROWS_OUT_CARDINAL, "空间变换 (Transform)", None, |ui| {
        ui.label(RichText::new("世界坐标 (m)").color(Palette::TEXT_SECONDARY).size(11.5));
        let (pos_changed, pos_started) =
            vec3_drag_row(ui, &mut session.world.entities[idx].pos, 0.05);
        if pos_started && ui_state.inspector_edit_snapshot.is_none() {
            ui_state.inspector_edit_snapshot = Some(("Move entity".to_string(), pre_world.clone()));
        }
        if pos_changed {
            session.dirty = true;
        }

        ui.add_space(4.0);
        egui::Grid::new("ent_transform_grid")
            .num_columns(2)
            .spacing([10.0, 6.0])
            .show(ui, |ui| {
                ui.label(RichText::new("朝向 Yaw").color(Palette::TEXT_SECONDARY).size(12.0));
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
                ui.end_row();

                ui.label(RichText::new("俯仰 Pitch").color(Palette::TEXT_SECONDARY).size(12.0));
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
                ui.end_row();

                ui.label(RichText::new("横滚 Roll").color(Palette::TEXT_SECONDARY).size(12.0));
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
                ui.end_row();

                ui.label(RichText::new("缩放 Scale").color(Palette::TEXT_SECONDARY).size(12.0));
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
                ui.end_row();

                ui.label(RichText::new("风场摇曳").color(Palette::TEXT_SECONDARY).size(12.0));
                let r = ui.add(
                    egui::Slider::new(&mut session.world.entities[idx].sway_strength, 0.0..=2.0)
                        .fixed_decimals(2),
                );
                if r.drag_started() && ui_state.inspector_edit_snapshot.is_none() {
                    ui_state.inspector_edit_snapshot =
                        Some(("Entity sway".to_string(), pre_world.clone()));
                }
                if r.changed() {
                    session.dirty = true;
                }
                ui.end_row();

                ui.label(RichText::new("水面浮力").color(Palette::TEXT_SECONDARY).size(12.0));
                let mut has_buoyancy = session.world.entities[idx].buoyancy.is_some();
                if ui.checkbox(&mut has_buoyancy, "启用 4 点浮力").changed() {
                    session.world.entities[idx].buoyancy = if has_buoyancy {
                        Some(BuoyancyBody::default())
                    } else {
                        None
                    };
                    session.dirty = true;
                }
                ui.end_row();
            });
    });

    section_card(ui, icons::PAINT_BRUSH, "材质与物理", None, |ui| {
        egui::Grid::new("ent_mat_grid")
            .num_columns(2)
            .spacing([10.0, 6.0])
            .show(ui, |ui| {
                ui.label(RichText::new("染色 Tint").color(Palette::TEXT_SECONDARY).size(12.0));
                if ui
                    .color_edit_button_rgb(&mut session.world.entities[idx].color)
                    .changed()
                {
                    session.dirty = true;
                }
                ui.end_row();

                label_with_tooltip(
                    ui,
                    "自发光",
                    "在 2× 超采样像素 Resolve 中保留发光峰值，并参与 Compute Voxel GI 漫反射溢色",
                );
                let r = ui.add(
                    egui::Slider::new(&mut session.world.entities[idx].emissive, 0.0..=2.0)
                        .fixed_decimals(2),
                );
                if r.drag_started() && ui_state.inspector_edit_snapshot.is_none() {
                    ui_state.inspector_edit_snapshot =
                        Some(("Edit emissive".to_string(), pre_world.clone()));
                }
                if r.changed() {
                    session.dirty = true;
                }
                ui.end_row();
            });

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui
                .checkbox(&mut session.world.entities[idx].active, "显示 (Active)")
                .changed()
            {
                session.dirty = true;
            }
            if ui
                .checkbox(&mut session.world.entities[idx].solid, "碰撞阻挡 (Solid)")
                .changed()
            {
                session.dirty = true;
            }
        });
    });
}

fn draw_light_inspector(
    ui: &mut egui::Ui,
    session: &mut StudioSession,
    ui_state: &mut UiState,
    lid: u32,
) {
    let Some(idx) = session.world.lights.iter().position(|l| l.id == lid) else {
        return;
    };
    let pre_world = session.world.clone();

    section_card(
        ui,
        icons::LIGHTBULB,
        "动态点光源",
        Some(&format!("L#{lid}")),
        |ui| {
            ui.horizontal(|ui| {
                let name_w = (ui.available_width() - 92.0).max(110.0);
                if ui
                    .add_sized(
                        [name_w, 26.0],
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

            ui.add_space(6.0);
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

            ui.add_space(6.0);
            egui::Grid::new("light_prop_grid")
                .num_columns(2)
                .spacing([10.0, 6.0])
                .show(ui, |ui| {
                    ui.label(RichText::new("光色").color(Palette::TEXT_SECONDARY).size(12.0));
                    if ui
                        .color_edit_button_rgb(&mut session.world.lights[idx].color)
                        .changed()
                    {
                        session.dirty = true;
                    }
                    ui.end_row();

                    ui.label(RichText::new("影响半径").color(Palette::TEXT_SECONDARY).size(12.0));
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
                    ui.end_row();

                    ui.label(RichText::new("光照强度").color(Palette::TEXT_SECONDARY).size(12.0));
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
                    ui.end_row();

                    ui.label(RichText::new("火光摇曳").color(Palette::TEXT_SECONDARY).size(12.0));
                    if ui
                        .add(
                            egui::Slider::new(&mut session.world.lights[idx].flicker, 0.0..=0.5)
                                .fixed_decimals(2),
                        )
                        .changed()
                    {
                        session.dirty = true;
                    }
                    ui.end_row();

                    ui.label(RichText::new("内锥角").color(Palette::TEXT_SECONDARY).size(12.0));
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
                    ui.end_row();

                    ui.label(RichText::new("外锥角").color(Palette::TEXT_SECONDARY).size(12.0));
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
                    ui.end_row();

                    ui.label(RichText::new("湿面高光").color(Palette::TEXT_SECONDARY).size(12.0));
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
                    ui.end_row();
                });
        },
    );
}

fn draw_world_style_sections(
    ui: &mut egui::Ui,
    session: &mut StudioSession,
    ui_state: &mut UiState,
) {
    // 1. Style DNA Preset Cards + Live OKLab Ramp Matrix
    let current_name = session.world.style.name.clone();
    section_card(
        ui,
        icons::PALETTE,
        "世界观 Style DNA",
        Some(&current_name),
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

    // 2. Atmosphere, Day/Night & Compute Voxel GI
    section_card(ui, icons::SUN_HORIZON, "大气与全局光照", None, |ui| {
        let (night_changed, night_started) =
            day_night_slider(ui, &mut session.world.settings.night);
        if night_started {
            capture_edit_snapshot(session, ui_state, "Adjust Day/Night");
        }
        if night_changed {
            session.dirty = true;
        }

        ui.add_space(6.0);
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

        ui.add_space(6.0);
        egui::Grid::new("v4_atmo_grid")
            .num_columns(2)
            .spacing([10.0, 6.0])
            .show(ui, |ui| {
                label_with_tooltip(ui, "昼夜时刻", "0.0=正午，0.5=黄昏，1.0=深夜（驱动 3 层色板 LUT）");
                let mut tod = session.world.settings.effective_time_of_day();
                let r = ui.add(egui::Slider::new(&mut tod, 0.0..=1.0).fixed_decimals(2));
                if r.drag_started() {
                    capture_edit_snapshot(session, ui_state, "Adjust Time of Day");
                }
                if r.changed() {
                    session.world.settings.time_of_day = Some(tod);
                    session.dirty = true;
                }
                ui.end_row();

                label_with_tooltip(ui, "全局湿度", "叠加地表雨后水渍与湿面破碎高光");
                let r = ui.add(
                    egui::Slider::new(&mut session.world.settings.global_wetness, 0.0..=1.0)
                        .fixed_decimals(2),
                );
                if r.drag_started() {
                    capture_edit_snapshot(session, ui_state, "Adjust Global Wetness");
                }
                if r.changed() {
                    session.dirty = true;
                }
                ui.end_row();

                label_with_tooltip(ui, "远景雾浓度", "基于像素解析深度叠加远景大气雾");
                let r = ui.add(
                    egui::Slider::new(&mut session.world.settings.fog_density, 0.0..=0.25)
                        .fixed_decimals(3),
                );
                if r.drag_started() {
                    capture_edit_snapshot(session, ui_state, "Adjust Fog Density");
                }
                if r.changed() {
                    session.dirty = true;
                }
                ui.end_row();
            });

        ui.add_space(6.0);
        ui.separator();
        ui.add_space(4.0);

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
            egui::Grid::new("gi_tuning_grid")
                .num_columns(2)
                .spacing([10.0, 6.0])
                .show(ui, |ui| {
                    label_with_tooltip(
                        ui,
                        "GI 漫反射",
                        "控制体素软阴影补光与环境间色溢出的强度",
                    );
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
                    ui.end_row();

                    label_with_tooltip(
                        ui,
                        "自发光溢色",
                        "放大灯笼、晶体等自发光体素对周围墙面的染色范围",
                    );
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
                    ui.end_row();
                });
        });
    });

    // 3. Pixel Compression & Voxel Scale
    section_card(ui, icons::GRID_FOUR, "像素压缩与物理尺度", None, |ui| {
        egui::Grid::new("pixel_comp_grid")
            .num_columns(2)
            .spacing([10.0, 6.0])
            .show(ui, |ui| {
                label_with_tooltip(
                    ui,
                    "体素密度",
                    "每米世界空间包含多少个体素（Vox/m），越大模型细节越精细",
                );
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
                ui.end_row();

                label_with_tooltip(
                    ui,
                    "抖动过渡",
                    "Bayer 4×4 有序像素抖动强度，让明暗交界更有手绘颗粒感",
                );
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
                ui.end_row();

                label_with_tooltip(
                    ui,
                    "轮廓描边",
                    "在物体深度/ID 边界绘制的像素级外描边宽度 (0~2px)",
                );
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
                ui.end_row();
            });
    });

    // 4. V4 Living World: Spatial Wind Field, Reactive Water & GPU Particles
    section_card(ui, icons::WIND, "动态世界与物理场 (V4)", None, |ui| {
        if ui
            .checkbox(&mut session.world.spatial_field.enabled, "启用空间风场 (Spatial Field)")
            .changed()
        {
            session.dirty = true;
        }
        ui.add_enabled_ui(session.world.spatial_field.enabled, |ui| {
            egui::Grid::new("v4_wind_grid")
                .num_columns(2)
                .spacing([10.0, 6.0])
                .show(ui, |ui| {
                    ui.label(RichText::new("风力倍率").color(Palette::TEXT_SECONDARY).size(12.0));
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
                    ui.end_row();

                    ui.label(RichText::new("阵风波速").color(Palette::TEXT_SECONDARY).size(12.0));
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
                    ui.end_row();
                });
        });

        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);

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
            egui::Grid::new("v4_water_grid")
                .num_columns(2)
                .spacing([10.0, 6.0])
                .show(ui, |ui| {
                    ui.label(RichText::new("水位高度").color(Palette::TEXT_SECONDARY).size(12.0));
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
                    ui.end_row();

                    ui.label(RichText::new("焦散强度").color(Palette::TEXT_SECONDARY).size(12.0));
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
                    ui.end_row();

                    ui.label(RichText::new("倒影强度").color(Palette::TEXT_SECONDARY).size(12.0));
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
                    ui.end_row();
                });
        });

        if let Some(emitter) = session.world.emitters.first_mut() {
            ui.add_space(4.0);
            ui.separator();
            ui.add_space(4.0);
            let mut gpu_mode = emitter.sim_mode == ParticleSimMode::GpuStateful;
            if ui.checkbox(&mut gpu_mode, "主粒子发射器使用 GPU Compute 模式").changed() {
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
                if ui
                    .add(egui::Slider::new(&mut max_p, 64..=32_768).text("粒子配额"))
                    .changed()
                {
                    emitter.max_particles = max_p;
                    session.dirty = true;
                }
            }
        }
    });
}

fn draw_reload_history_card(ui: &mut egui::Ui, session: &StudioSession) {
    let count = format!("{}", session.reload_log.len());
    section_card(
        ui,
        icons::LIGHTNING,
        "AI / 磁盘热重载日志",
        Some(&count),
        |ui| {
            for rec in session.reload_log.iter().rev().take(6) {
                let (icon, col) = if rec.ok {
                    (icons::CHECK_CIRCLE, Palette::PLAY_GREEN)
                } else {
                    (icons::X_CIRCLE, Palette::DANGER_RED)
                };
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icon).color(col).size(12.0));
                    ui.label(
                        RichText::new(format!("{:.1}ms", rec.elapsed_ms))
                            .color(Palette::TEXT_MUTED)
                            .size(10.5)
                            .monospace(),
                    );
                    ui.label(
                        RichText::new(&rec.rel_path)
                            .color(Palette::TEXT_PRIMARY)
                            .size(11.0),
                    )
                    .on_hover_text(&rec.message);
                });
            }
        },
    );
}
