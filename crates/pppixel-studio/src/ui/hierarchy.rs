use egui::{Color32, CornerRadius, Frame, Margin, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use egui_phosphor::regular as icons;
use pppixel_core::VoxelPrefab;

use crate::session::{PlayState, StudioSession};

use super::state::{LeftTab, ToastKind, UiAction, UiState};
use super::theme::Palette;

pub fn draw_hierarchy_panel(
    ctx: &egui::Context,
    session: &mut StudioSession,
    ui_state: &mut UiState,
) {
    if !ui_state.left_panel_open {
        return;
    }

    let panel_frame = Frame::new()
        .fill(Palette::BG_PANEL)
        .stroke(Stroke::new(1.0_f32, Palette::BORDER_SUBTLE))
        .inner_margin(Margin::symmetric(10, 10));

    egui::SidePanel::left("scene_hierarchy")
        .resizable(true)
        .default_width(232.0)
        .width_range(200.0..=360.0)
        .frame(panel_frame)
        .show(ctx, |ui| {
            // Segmented Tab Switcher: Hierarchy vs VOX Assets
            Frame::new()
                .fill(Palette::BG_INPUT)
                .stroke(Stroke::new(1.0_f32, Palette::BORDER_SUBTLE))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(3))
                .show(ui, |ui| {
                    let tab_w = ((ui.available_width() - 4.0) * 0.5).max(80.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let total_nodes = session.world.entities.len() + session.world.lights.len();
                        draw_tab_button(
                            ui,
                            tab_w,
                            ui_state.left_tab == LeftTab::Hierarchy,
                            icons::TREE_STRUCTURE,
                            &format!("层级 ({total_nodes})"),
                            || ui_state.left_tab = LeftTab::Hierarchy,
                        );
                        draw_tab_button(
                            ui,
                            tab_w,
                            ui_state.left_tab == LeftTab::Assets,
                            icons::CUBE,
                            &format!("VOX ({})", session.available_vox_assets.len()),
                            || ui_state.left_tab = LeftTab::Assets,
                        );
                    });
                });

            ui.add_space(8.0);

            // Search bar + Add button
            ui.horizontal(|ui| {
                let search_w = if ui_state.left_tab == LeftTab::Hierarchy {
                    (ui.available_width() - 68.0).max(90.0)
                } else {
                    ui.available_width()
                };
                ui.add_sized(
                    [search_w, 26.0],
                    egui::TextEdit::singleline(&mut ui_state.search_query)
                        .hint_text(format!("{} 筛选名称…", icons::MAGNIFYING_GLASS)),
                );

                if ui_state.left_tab == LeftTab::Hierarchy {
                    let editing = session.play_state == PlayState::Editing;
                    ui.add_enabled_ui(editing, |ui| {
                        ui.menu_button(
                            RichText::new(format!("{} 添加", icons::PLUS))
                                .color(Palette::ACCENT)
                                .strong()
                                .size(12.0),
                            |ui| {
                                ui.set_min_width(175.0);
                                ui.label(
                                    RichText::new("内置体素预制体")
                                        .color(Palette::TEXT_MUTED)
                                        .size(10.5),
                                );
                                for (prefab, label) in [
                                    (VoxelPrefab::Crate, "木箱 (Crate)"),
                                    (VoxelPrefab::Hero, "角色 (Hero)"),
                                    (VoxelPrefab::House, "小屋 (House)"),
                                    (VoxelPrefab::Tower, "哨塔 (Tower)"),
                                    (VoxelPrefab::Tree, "树木 (Tree)"),
                                    (VoxelPrefab::Crystal, "晶体 (Crystal)"),
                                    (VoxelPrefab::Mech, "机甲 (Mech)"),
                                    (VoxelPrefab::Pillar, "石柱 (Pillar)"),
                                ] {
                                    if ui
                                        .button(format!("{}  {label}", icons::CUBE))
                                        .clicked()
                                    {
                                        let id = session.spawn_prefab_entity(prefab);
                                        ui_state.queue(UiAction::FocusEntity(id));
                                        ui_state.push_toast(
                                            ToastKind::Info,
                                            format!("已创建 {label}"),
                                            format!("实体 #{id} 已置于镜头中心并选中"),
                                            None,
                                        );
                                        ui.close_menu();
                                    }
                                }
                                ui.separator();
                                if ui
                                    .button(format!("{}  点光源 (PointLight)", icons::LIGHTBULB))
                                    .clicked()
                                {
                                    let id = session.spawn_point_light();
                                    ui_state.queue(UiAction::FocusLight(id));
                                    ui_state.push_toast(
                                        ToastKind::Info,
                                        format!("已添加点光源 L#{id}"),
                                        "可在右侧面板调节颜色、半径与强度",
                                        None,
                                    );
                                    ui.close_menu();
                                }
                            },
                        );
                    });
                }
            });

            ui.add_space(6.0);

            let query = ui_state.search_query.trim().to_ascii_lowercase();
            match ui_state.left_tab {
                LeftTab::Hierarchy => draw_hierarchy_list(ui, session, ui_state, &query),
                LeftTab::Assets => draw_vox_assets_list(ui, session, ui_state, &query),
            }
        });
}

fn draw_tab_button(
    ui: &mut egui::Ui,
    width: f32,
    active: bool,
    icon: &str,
    label: &str,
    on_click: impl FnOnce(),
) {
    let fill = if active {
        Palette::BG_ELEVATED
    } else {
        Color32::TRANSPARENT
    };
    let color = if active {
        Palette::TEXT_PRIMARY
    } else {
        Palette::TEXT_MUTED
    };
    let stroke = if active {
        Stroke::new(1.0_f32, Palette::BORDER_STRONG)
    } else {
        Stroke::NONE
    };
    if ui
        .add_sized(
            [width, 25.0],
            egui::Button::new(RichText::new(format!("{icon} {label}")).color(color).size(11.5))
                .fill(fill)
                .stroke(stroke)
                .corner_radius(CornerRadius::same(6)),
        )
        .clicked()
    {
        on_click();
    }
}

fn draw_hierarchy_list(
    ui: &mut egui::Ui,
    session: &mut StudioSession,
    ui_state: &mut UiState,
    query: &str,
) {
    let mut toggle_active_id: Option<u32> = None;
    let mut select_entity_id: Option<u32> = None;
    let mut focus_entity_id: Option<u32> = None;
    let mut select_light_id: Option<u32> = None;
    let mut focus_light_id: Option<u32> = None;

    egui::ScrollArea::vertical()
        .id_salt("hierarchy_tree_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // Entities section
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("{} 场景实体", icons::CUBE))
                        .color(Palette::TEXT_MUTED)
                        .size(11.0)
                        .strong(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("{}", session.world.entities.len()))
                            .color(Palette::TEXT_MUTED)
                            .size(10.5)
                            .monospace(),
                    );
                });
            });
            ui.add_space(3.0);

            let mut matched_entities = 0usize;
            for ent in &session.world.entities {
                if !query.is_empty()
                    && !ent.name.to_ascii_lowercase().contains(query)
                    && !ent.tag.to_ascii_lowercase().contains(query)
                {
                    continue;
                }
                matched_entities += 1;
                let selected = session.world.selected_entity == Some(ent.id);
                let (icon, icon_color, badge) = if ent.vox_asset.is_some() {
                    (icons::CUBE_TRANSPARENT, Palette::AI_PURPLE, "VOX")
                } else {
                    (icons::CUBE, Palette::ACCENT, "PRE")
                };

                let row_h = 28.0;
                let avail_w = ui.available_width();
                let (row_rect, row_resp) =
                    ui.allocate_exact_size(Vec2::new(avail_w, row_h), Sense::click());
                let eye_rect = Rect::from_min_size(
                    Pos2::new(row_rect.right() - 26.0, row_rect.top() + 3.0),
                    Vec2::new(22.0, 22.0),
                );
                let eye_resp = ui.interact(
                    eye_rect,
                    ui.id().with(("ent_eye", ent.id)),
                    Sense::click(),
                );

                let painter = ui.painter();
                let bg = if selected {
                    Color32::from_rgba_unmultiplied(76, 194, 255, 34)
                } else if row_resp.hovered() {
                    Palette::BG_ELEVATED
                } else {
                    Color32::TRANSPARENT
                };
                painter.rect_filled(row_rect, CornerRadius::same(6), bg);
                if selected {
                    let bar = Rect::from_min_size(
                        Pos2::new(row_rect.left() + 1.0, row_rect.top() + 5.0),
                        Vec2::new(3.0, row_h - 10.0),
                    );
                    painter.rect_filled(bar, 1.5, Palette::ACCENT);
                }

                let text_col = if !ent.active {
                    Palette::TEXT_MUTED
                } else if selected {
                    Palette::TEXT_PRIMARY
                } else {
                    Palette::TEXT_SECONDARY
                };

                painter.text(
                    Pos2::new(row_rect.left() + 10.0, row_rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    icon,
                    egui::FontId::proportional(13.0),
                    if ent.active { icon_color } else { Palette::TEXT_MUTED },
                );
                painter.text(
                    Pos2::new(row_rect.left() + 28.0, row_rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    &ent.name,
                    egui::FontId::proportional(12.2),
                    text_col,
                );

                // Subtle type badge before eye icon
                painter.text(
                    Pos2::new(row_rect.right() - 32.0, row_rect.center().y),
                    egui::Align2::RIGHT_CENTER,
                    badge,
                    egui::FontId::monospace(9.5),
                    Palette::TEXT_MUTED,
                );

                let eye_icon = if ent.active {
                    icons::EYE
                } else {
                    icons::EYE_SLASH
                };
                let show_eye = !ent.active || row_resp.hovered() || eye_resp.hovered() || selected;
                if show_eye {
                    painter.text(
                        eye_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        eye_icon,
                        egui::FontId::proportional(12.5),
                        if eye_resp.hovered() {
                            Palette::TEXT_PRIMARY
                        } else if ent.active {
                            Palette::TEXT_MUTED
                        } else {
                            Palette::ACCENT_AMBER
                        },
                    );
                }

                if eye_resp.clicked() {
                    toggle_active_id = Some(ent.id);
                } else if row_resp.double_clicked() {
                    select_entity_id = Some(ent.id);
                    focus_entity_id = Some(ent.id);
                } else if row_resp.clicked() {
                    select_entity_id = Some(ent.id);
                }
            }
            if matched_entities == 0 {
                ui.label(
                    RichText::new("没有匹配的实体")
                        .color(Palette::TEXT_MUTED)
                        .size(11.5),
                );
            }

            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);

            // Point Lights section
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("{} 动态光源", icons::LIGHTBULB))
                        .color(Palette::TEXT_MUTED)
                        .size(11.0)
                        .strong(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("{}", session.world.lights.len()))
                            .color(Palette::TEXT_MUTED)
                            .size(10.5)
                            .monospace(),
                    );
                });
            });
            ui.add_space(3.0);

            for light in &session.world.lights {
                if !query.is_empty() && !light.name.to_ascii_lowercase().contains(query) {
                    continue;
                }
                let selected = session.world.selected_light == Some(light.id);
                let row_h = 28.0;
                let (row_rect, row_resp) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), row_h),
                    Sense::click(),
                );
                let painter = ui.painter();
                let bg = if selected {
                    Color32::from_rgba_unmultiplied(245, 176, 65, 34)
                } else if row_resp.hovered() {
                    Palette::BG_ELEVATED
                } else {
                    Color32::TRANSPARENT
                };
                painter.rect_filled(row_rect, CornerRadius::same(6), bg);
                if selected {
                    let bar = Rect::from_min_size(
                        Pos2::new(row_rect.left() + 1.0, row_rect.top() + 5.0),
                        Vec2::new(3.0, row_h - 10.0),
                    );
                    painter.rect_filled(bar, 1.5, Palette::ACCENT_AMBER);
                }
                let lc = Color32::from_rgb(
                    (light.color[0].clamp(0.0, 1.0) * 255.0) as u8,
                    (light.color[1].clamp(0.0, 1.0) * 255.0) as u8,
                    (light.color[2].clamp(0.0, 1.0) * 255.0) as u8,
                );
                painter.text(
                    Pos2::new(row_rect.left() + 10.0, row_rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    icons::LIGHTBULB,
                    egui::FontId::proportional(13.0),
                    lc,
                );
                painter.text(
                    Pos2::new(row_rect.left() + 28.0, row_rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    &light.name,
                    egui::FontId::proportional(12.2),
                    if selected {
                        Palette::TEXT_PRIMARY
                    } else {
                        Palette::TEXT_SECONDARY
                    },
                );
                painter.circle_filled(
                    Pos2::new(row_rect.right() - 12.0, row_rect.center().y),
                    4.0,
                    lc,
                );

                if row_resp.double_clicked() {
                    select_light_id = Some(light.id);
                    focus_light_id = Some(light.id);
                } else if row_resp.clicked() {
                    select_light_id = Some(light.id);
                }
            }
        });

    if let Some(id) = toggle_active_id {
        session.push_undo(format!("Toggle visibility #{id}"));
        if let Some(ent) = session.world.entities.iter_mut().find(|e| e.id == id) {
            ent.active = !ent.active;
            session.dirty = true;
        }
    }
    if let Some(id) = select_entity_id {
        session.world.selected_entity = Some(id);
        session.world.selected_light = None;
    }
    if let Some(id) = focus_entity_id {
        ui_state.queue(UiAction::FocusEntity(id));
    }
    if let Some(id) = select_light_id {
        session.world.selected_light = Some(id);
        session.world.selected_entity = None;
    }
    if let Some(id) = focus_light_id {
        ui_state.queue(UiAction::FocusLight(id));
    }
}

fn draw_vox_assets_list(
    ui: &mut egui::Ui,
    session: &mut StudioSession,
    ui_state: &mut UiState,
    query: &str,
) {
    if session.available_vox_assets.is_empty() {
        Frame::new()
            .fill(Palette::BG_CARD)
            .stroke(Stroke::new(1.0_f32, Palette::BORDER_SUBTLE))
            .corner_radius(CornerRadius::same(9))
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(icons::CUBE_TRANSPARENT)
                            .color(Palette::AI_PURPLE)
                            .size(28.0),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("尚未发现 .vox 体素资产")
                            .color(Palette::TEXT_PRIMARY)
                            .strong()
                            .size(12.5),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(
                            "把 MagicaVoxel .vox 放入工程的 assets/vox/ 目录，或让 AI Agent 调用 `pppixel vox build` 自动生成，界面会自动热识别。",
                        )
                        .color(Palette::TEXT_SECONDARY)
                        .size(11.5),
                    );
                    ui.add_space(10.0);
                    if ui
                        .button(format!("{} 连接 AI Agent 造物", icons::SPARKLE))
                        .clicked()
                    {
                        ui_state.show_agent_modal = true;
                    }
                    ui.add_space(4.0);
                });
            });
        return;
    }

    let vox_list = session.available_vox_assets.clone();
    egui::ScrollArea::vertical()
        .id_salt("vox_assets_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for rel in vox_list {
                if !query.is_empty() && !rel.to_ascii_lowercase().contains(query) {
                    continue;
                }
                let file_name = rel.rsplit('/').next().unwrap_or(&rel);
                Frame::new()
                    .fill(Palette::BG_CARD)
                    .stroke(Stroke::new(1.0_f32, Palette::BORDER_SUBTLE))
                    .corner_radius(CornerRadius::same(7))
                    .inner_margin(Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(icons::CUBE_TRANSPARENT)
                                    .color(Palette::AI_PURPLE)
                                    .size(15.0),
                            );
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.label(
                                    RichText::new(file_name)
                                        .color(Palette::TEXT_PRIMARY)
                                        .size(12.0),
                                );
                                ui.label(
                                    RichText::new(&rel)
                                        .color(Palette::TEXT_MUTED)
                                        .size(10.0)
                                        .monospace(),
                                );
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui
                                        .add_enabled(
                                            session.play_state == PlayState::Editing,
                                            egui::Button::new(
                                                RichText::new(format!("{} 放置", icons::PLUS))
                                                    .color(Palette::ACCENT)
                                                    .size(11.0),
                                            )
                                            .fill(Palette::ACCENT_SOFT)
                                            .stroke(Stroke::NONE)
                                            .corner_radius(CornerRadius::same(5)),
                                        )
                                        .on_hover_text("将此 .vox 模型放入当前镜头中心")
                                        .clicked()
                                    {
                                        match session.spawn_vox_entity(&rel) {
                                            Ok(id) => {
                                                ui_state.queue(UiAction::FocusEntity(id));
                                                ui_state.push_toast(
                                                    ToastKind::Success,
                                                    format!("已放置 {file_name}"),
                                                    format!("实体 #{id} 已选中，拖动 3D 轴可调整位置"),
                                                    None,
                                                );
                                            }
                                            Err(err) => {
                                                ui_state.push_toast(
                                                    ToastKind::Error,
                                                    "加载 VOX 失败",
                                                    err,
                                                    None,
                                                );
                                            }
                                        }
                                    }
                                },
                            );
                        });
                    });
                ui.add_space(4.0);
            }
        });
}
