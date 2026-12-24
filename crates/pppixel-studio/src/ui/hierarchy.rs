use std::collections::{HashMap, HashSet};

use egui::{
    Color32, CornerRadius, Frame, Id, Key, LayerId, Margin, Order, Pos2, Rect, RichText, Sense,
    Stroke, Vec2,
};
use egui_phosphor::regular as icons;
use pppixel_core::VoxelPrefab;

use crate::session::{PlayState, StudioSession};

use super::state::{HierarchyFilter, LeftTab, RenameTarget, ToastKind, UiAction, UiState};
use super::theme::Palette;

const PREFAB_MENU_ITEMS: &[(VoxelPrefab, &str)] = &[
    (VoxelPrefab::Crate, "木箱 (Crate)"),
    (VoxelPrefab::Hero, "角色 (Hero)"),
    (VoxelPrefab::House, "小屋 (House)"),
    (VoxelPrefab::Tower, "哨塔 (Tower)"),
    (VoxelPrefab::Tree, "树木 (Tree)"),
    (VoxelPrefab::Crystal, "晶体 (Crystal)"),
    (VoxelPrefab::Mech, "机甲 (Mech)"),
    (VoxelPrefab::Pillar, "石柱 (Pillar)"),
];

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

    let resp = egui::SidePanel::left("scene_hierarchy")
        .resizable(true)
        .default_width(ui_state.left_panel_width)
        .width_range(190.0..=380.0)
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
                                for &(prefab, label) in PREFAB_MENU_ITEMS {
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

            if ui_state.left_tab == LeftTab::Hierarchy {
                draw_filter_pills(ui, ui_state);
                ui.add_space(6.0);
            }

            let query = ui_state.search_query.trim().to_ascii_lowercase();
            match ui_state.left_tab {
                LeftTab::Hierarchy => draw_hierarchy_list(ctx, ui, session, ui_state, &query),
                LeftTab::Assets => draw_vox_assets_list(ui, session, ui_state, &query),
            }
        });

    let cur_width = resp.response.rect.width().clamp(190.0, 380.0);
    if (cur_width - ui_state.left_panel_width).abs() > 1.5 && !ctx.input(|i| i.pointer.any_down()) {
        ui_state.left_panel_width = cur_width;
        ui_state.save_layout_prefs();
    }
}

fn draw_filter_pills(ui: &mut egui::Ui, ui_state: &mut UiState) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (filter, label) in [
            (HierarchyFilter::All, "全部"),
            (HierarchyFilter::Vox, "VOX"),
            (HierarchyFilter::Prefab, "预制"),
            (HierarchyFilter::Lights, "光源"),
        ] {
            let active = ui_state.hierarchy_filter == filter;
            let fill = if active {
                Color32::from_rgba_unmultiplied(76, 194, 255, 36)
            } else {
                Palette::BG_INPUT
            };
            let stroke = if active {
                Stroke::new(1.0_f32, Palette::ACCENT)
            } else {
                Stroke::new(1.0_f32, Palette::BORDER_SUBTLE)
            };
            let text_col = if active {
                Palette::ACCENT
            } else {
                Palette::TEXT_MUTED
            };
            if ui
                .add(
                    egui::Button::new(RichText::new(label).color(text_col).size(10.5))
                        .fill(fill)
                        .stroke(stroke)
                        .corner_radius(CornerRadius::same(10)),
                )
                .clicked()
            {
                ui_state.hierarchy_filter = filter;
            }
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

struct TreeRow {
    id: u32,
    depth: usize,
    has_children: bool,
    child_count: usize,
    is_collapsed: bool,
    is_ancestor_only: bool,
}

fn build_visible_entity_tree(
    session: &StudioSession,
    ui_state: &UiState,
    query: &str,
) -> Vec<TreeRow> {
    if ui_state.hierarchy_filter == HierarchyFilter::Lights {
        return Vec::new();
    }

    let id_set: HashSet<u32> = session.world.entities.iter().map(|e| e.id).collect();
    let mut children_map: HashMap<Option<u32>, Vec<u32>> = HashMap::new();
    let mut parent_map: HashMap<u32, Option<u32>> = HashMap::new();

    for ent in &session.world.entities {
        let effective_parent = ent.parent_id.filter(|pid| *pid != ent.id && id_set.contains(pid));
        parent_map.insert(ent.id, effective_parent);
        children_map.entry(effective_parent).or_default().push(ent.id);
    }

    let filtering = !query.is_empty() || ui_state.hierarchy_filter != HierarchyFilter::All;
    let mut direct_match: HashSet<u32> = HashSet::new();
    let mut include_set: HashSet<u32> = HashSet::new();

    for ent in &session.world.entities {
        let type_ok = match ui_state.hierarchy_filter {
            HierarchyFilter::All => true,
            HierarchyFilter::Vox => ent.vox_asset.is_some(),
            HierarchyFilter::Prefab => ent.vox_asset.is_none(),
            HierarchyFilter::Lights => false,
        };
        let text_ok = query.is_empty()
            || ent.name.to_ascii_lowercase().contains(query)
            || ent.tag.to_ascii_lowercase().contains(query);
        if type_ok && text_ok {
            direct_match.insert(ent.id);
            include_set.insert(ent.id);
            // Keep ancestor chain visible when filtering
            let mut cur = parent_map.get(&ent.id).copied().flatten();
            let mut guard = 0usize;
            while let Some(pid) = cur {
                include_set.insert(pid);
                cur = parent_map.get(&pid).copied().flatten();
                guard += 1;
                if guard > session.world.entities.len() {
                    break;
                }
            }
        }
    }

    let mut rows = Vec::new();
    let mut visited = HashSet::new();

    #[allow(clippy::too_many_arguments)]
    fn visit(
        parent: Option<u32>,
        depth: usize,
        children_map: &HashMap<Option<u32>, Vec<u32>>,
        include_set: &HashSet<u32>,
        direct_match: &HashSet<u32>,
        collapsed: &HashSet<u32>,
        filtering: bool,
        visited: &mut HashSet<u32>,
        rows: &mut Vec<TreeRow>,
    ) {
        let Some(list) = children_map.get(&parent) else {
            return;
        };
        for &eid in list {
            if !include_set.contains(&eid) || !visited.insert(eid) {
                continue;
            }
            let kids: Vec<u32> = children_map
                .get(&Some(eid))
                .map(|v| v.iter().copied().filter(|c| include_set.contains(c)).collect())
                .unwrap_or_default();
            let has_children = !kids.is_empty();
            let is_collapsed = !filtering && collapsed.contains(&eid);
            rows.push(TreeRow {
                id: eid,
                depth,
                has_children,
                child_count: kids.len(),
                is_collapsed,
                is_ancestor_only: filtering && !direct_match.contains(&eid),
            });
            if has_children && !is_collapsed {
                visit(
                    Some(eid),
                    depth + 1,
                    children_map,
                    include_set,
                    direct_match,
                    collapsed,
                    filtering,
                    visited,
                    rows,
                );
            }
        }
    }

    visit(
        None,
        0,
        &children_map,
        &include_set,
        &direct_match,
        &ui_state.collapsed_entities,
        filtering,
        &mut visited,
        &mut rows,
    );
    rows
}

fn draw_hierarchy_list(
    ctx: &egui::Context,
    ui: &mut egui::Ui,
    session: &mut StudioSession,
    ui_state: &mut UiState,
    query: &str,
) {
    let mut toggle_active_id: Option<u32> = None;
    let mut toggle_collapse_id: Option<u32> = None;
    let mut select_entity_id: Option<u32> = None;
    let mut focus_entity_id: Option<u32> = None;
    let mut duplicate_entity_id: Option<u32> = None;
    let mut delete_entity_id: Option<u32> = None;
    let mut reparent_op: Option<(u32, Option<u32>)> = None;
    let mut spawn_child_op: Option<(u32, VoxelPrefab, &'static str)> = None;
    let mut select_light_id: Option<u32> = None;
    let mut focus_light_id: Option<u32> = None;
    let mut duplicate_light_id: Option<u32> = None;
    let mut delete_light_id: Option<u32> = None;
    let mut start_rename: Option<(RenameTarget, String)> = None;
    let mut commit_rename: Option<(RenameTarget, String)> = None;
    let mut cancel_rename = false;

    let editing = session.play_state == PlayState::Editing;
    let pointer_released = ctx.input(|i| i.pointer.any_released());
    let pointer_pos = ctx.input(|i| i.pointer.interact_pos());
    let tree_rows = build_visible_entity_tree(session, ui_state, query);
    ui_state.visible_entity_order = tree_rows.iter().map(|r| r.id).collect();

    let entity_map: HashMap<u32, usize> = session
        .world
        .entities
        .iter()
        .enumerate()
        .map(|(i, e)| (e.id, i))
        .collect();

    egui::ScrollArea::vertical()
        .id_salt("hierarchy_tree_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if ui_state.hierarchy_filter != HierarchyFilter::Lights {
                // Entities section header
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("{} 场景实体", icons::TREE_STRUCTURE))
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

                // Root drop zone while dragging an entity
                if let Some(drag_id) = ui_state.dragging_entity_id {
                    let (drop_rect, _) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), 24.0),
                        Sense::hover(),
                    );
                    let hovered = pointer_pos.is_some_and(|p| drop_rect.contains(p));
                    let fill = if hovered {
                        Color32::from_rgba_unmultiplied(76, 194, 255, 48)
                    } else {
                        Palette::BG_INPUT
                    };
                    let stroke = Stroke::new(
                        1.0_f32,
                        if hovered {
                            Palette::ACCENT
                        } else {
                            Palette::BORDER_STRONG
                        },
                    );
                    ui.painter().rect(
                        drop_rect,
                        CornerRadius::same(6),
                        fill,
                        stroke,
                        egui::StrokeKind::Inside,
                    );
                    ui.painter().text(
                        drop_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        format!("{} 释放到此处：移回场景根层级 (Root)", icons::ARROW_LINE_UP),
                        egui::FontId::proportional(10.8),
                        if hovered {
                            Palette::ACCENT
                        } else {
                            Palette::TEXT_SECONDARY
                        },
                    );
                    if hovered && pointer_released {
                        reparent_op = Some((drag_id, None));
                    }
                    ui.add_space(3.0);
                }

                for row in &tree_rows {
                    let Some(&idx) = entity_map.get(&row.id) else {
                        continue;
                    };
                    let ent = &session.world.entities[idx];
                    let ent_id = ent.id;
                    let ent_name = ent.name.clone();
                    let ent_active = ent.active;
                    let has_parent = ent.parent_id.is_some();
                    let selected = session.world.selected_entity == Some(ent_id);
                    let is_renaming = ui_state.rename_target == Some(RenameTarget::Entity(ent_id));
                    let (icon, icon_color, badge) = if ent.vox_asset.is_some() {
                        (icons::CUBE_TRANSPARENT, Palette::AI_PURPLE, "VOX")
                    } else {
                        (icons::CUBE, Palette::ACCENT, "PRE")
                    };

                    let row_h = 27.0;
                    let avail_w = ui.available_width();
                    let sense = if is_renaming {
                        Sense::hover()
                    } else {
                        Sense::click_and_drag()
                    };
                    let (row_rect, row_resp) =
                        ui.allocate_exact_size(Vec2::new(avail_w, row_h), sense);

                    let indent = (row.depth as f32) * 14.0;
                    let caret_rect = Rect::from_min_size(
                        Pos2::new(row_rect.left() + 4.0 + indent, row_rect.top() + 3.0),
                        Vec2::new(16.0, 21.0),
                    );
                    let caret_resp = if row.has_children {
                        Some(ui.interact(
                            caret_rect,
                            ui.id().with(("ent_caret", ent_id)),
                            Sense::click(),
                        ))
                    } else {
                        None
                    };

                    let eye_rect = Rect::from_min_size(
                        Pos2::new(row_rect.right() - 24.0, row_rect.top() + 3.0),
                        Vec2::new(20.0, 21.0),
                    );
                    let eye_resp = ui.interact(
                        eye_rect,
                        ui.id().with(("ent_eye", ent_id)),
                        Sense::click(),
                    );

                    // Drag-to-reparent detection
                    if editing && !is_renaming && row_resp.drag_started_by(egui::PointerButton::Primary) {
                        ui_state.dragging_entity_id = Some(ent_id);
                    }
                    let is_drag_source = ui_state.dragging_entity_id == Some(ent_id);
                    let drag_hover = ui_state
                        .dragging_entity_id
                        .filter(|&d| d != ent_id)
                        .and_then(|d| {
                            pointer_pos
                                .filter(|p| row_rect.contains(*p))
                                .map(|_| (d, !session.would_create_cycle(d, ent_id)))
                        });
                    if let Some((drag_id, valid)) = drag_hover {
                        if pointer_released {
                            if valid {
                                reparent_op = Some((drag_id, Some(ent_id)));
                            } else {
                                ui_state.push_toast(
                                    ToastKind::Warning,
                                    "无法建立父子关系",
                                    "不能把父物体拖入自己的子层级（会产生循环引用）",
                                    None,
                                );
                            }
                        }
                    }

                    // Background & selection / drop highlight
                    let painter = ui.painter();
                    let bg = if let Some((_, valid)) = drag_hover {
                        if valid {
                            Color32::from_rgba_unmultiplied(52, 211, 153, 38)
                        } else {
                            Color32::from_rgba_unmultiplied(248, 113, 113, 38)
                        }
                    } else if selected {
                        Color32::from_rgba_unmultiplied(76, 194, 255, 34)
                    } else if row_resp.hovered() {
                        Palette::BG_ELEVATED
                    } else {
                        Color32::TRANSPARENT
                    };
                    painter.rect_filled(row_rect, CornerRadius::same(6), bg);

                    if let Some((_, valid)) = drag_hover {
                        painter.rect_stroke(
                            row_rect,
                            CornerRadius::same(6),
                            Stroke::new(
                                1.2_f32,
                                if valid {
                                    Palette::PLAY_GREEN
                                } else {
                                    Palette::DANGER_RED
                                },
                            ),
                            egui::StrokeKind::Inside,
                        );
                    } else if selected {
                        let bar = Rect::from_min_size(
                            Pos2::new(row_rect.left() + 1.0, row_rect.top() + 5.0),
                            Vec2::new(3.0, row_h - 10.0),
                        );
                        painter.rect_filled(bar, 1.5, Palette::ACCENT);
                    }

                    // Vertical tree guide lines for nested rows
                    for d in 0..row.depth {
                        let gx = row_rect.left() + 11.0 + (d as f32) * 14.0;
                        painter.line_segment(
                            [
                                Pos2::new(gx, row_rect.top()),
                                Pos2::new(gx, row_rect.bottom()),
                            ],
                            Stroke::new(1.0_f32, Palette::BORDER_SUBTLE),
                        );
                    }
                    if row.depth > 0 {
                        let gx = row_rect.left() + 11.0 + ((row.depth - 1) as f32) * 14.0;
                        painter.line_segment(
                            [
                                Pos2::new(gx, row_rect.center().y),
                                Pos2::new(gx + 7.0, row_rect.center().y),
                            ],
                            Stroke::new(1.0_f32, Palette::BORDER_SUBTLE),
                        );
                    }

                    // Collapse/expand caret
                    if row.has_children {
                        let caret = if row.is_collapsed {
                            icons::CARET_RIGHT
                        } else {
                            icons::CARET_DOWN
                        };
                        let caret_hovered = caret_resp.as_ref().is_some_and(|r| r.hovered());
                        painter.text(
                            caret_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            caret,
                            egui::FontId::proportional(11.0),
                            if caret_hovered {
                                Palette::TEXT_PRIMARY
                            } else {
                                Palette::TEXT_MUTED
                            },
                        );
                    }

                    let icon_x = row_rect.left() + 21.0 + indent;
                    let name_x = icon_x + 17.0;
                    let text_col = if is_drag_source || !ent_active || row.is_ancestor_only {
                        Palette::TEXT_MUTED
                    } else if selected {
                        Palette::TEXT_PRIMARY
                    } else {
                        Palette::TEXT_SECONDARY
                    };

                    painter.text(
                        Pos2::new(icon_x, row_rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        icon,
                        egui::FontId::proportional(12.5),
                        if ent_active && !row.is_ancestor_only {
                            icon_color
                        } else {
                            Palette::TEXT_MUTED
                        },
                    );

                    if is_renaming {
                        let edit_rect = Rect::from_min_max(
                            Pos2::new(name_x - 2.0, row_rect.top() + 2.0),
                            Pos2::new(row_rect.right() - 28.0, row_rect.bottom() - 2.0),
                        );
                        let mut child_ui = ui.new_child(egui::UiBuilder::new().max_rect(edit_rect));
                        let edit_resp = child_ui.add_sized(
                            edit_rect.size(),
                            egui::TextEdit::singleline(&mut ui_state.rename_buffer),
                        );
                        if ui_state.rename_focus_requested {
                            edit_resp.request_focus();
                            ui_state.rename_focus_requested = false;
                        }
                        if ctx.input(|i| i.key_pressed(Key::Escape)) {
                            cancel_rename = true;
                        } else if (edit_resp.lost_focus() && ctx.input(|i| i.key_pressed(Key::Enter)))
                            || edit_resp.lost_focus()
                        {
                            commit_rename = Some((
                                RenameTarget::Entity(ent_id),
                                ui_state.rename_buffer.clone(),
                            ));
                        }
                    } else {
                        ui.painter().text(
                            Pos2::new(name_x, row_rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            &ent_name,
                            egui::FontId::proportional(12.0),
                            text_col,
                        );
                    }

                    // Right badge: child count or VOX/PRE tag
                    let painter = ui.painter();
                    let right_badge = if row.has_children {
                        format!("{badge} ·{}", row.child_count)
                    } else {
                        badge.to_string()
                    };
                    painter.text(
                        Pos2::new(row_rect.right() - 28.0, row_rect.center().y),
                        egui::Align2::RIGHT_CENTER,
                        right_badge,
                        egui::FontId::monospace(9.2),
                        Palette::TEXT_MUTED,
                    );

                    let eye_icon = if ent_active {
                        icons::EYE
                    } else {
                        icons::EYE_SLASH
                    };
                    let show_eye = !ent_active || row_resp.hovered() || eye_resp.hovered() || selected;
                    if show_eye {
                        painter.text(
                            eye_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            eye_icon,
                            egui::FontId::proportional(12.5),
                            if eye_resp.hovered() {
                                Palette::TEXT_PRIMARY
                            } else if ent_active {
                                Palette::TEXT_MUTED
                            } else {
                                Palette::ACCENT_AMBER
                            },
                        );
                    }

                    // Context menu (Godot SceneTreeDock style)
                    row_resp.context_menu(|ui| {
                        ui.set_min_width(176.0);
                        if ui
                            .add_enabled(editing, egui::Button::new(format!("{}  重命名 (F2)", icons::PENCIL_SIMPLE)))
                            .clicked()
                        {
                            start_rename = Some((RenameTarget::Entity(ent_id), ent_name.clone()));
                            ui.close_menu();
                        }
                        if ui.button(format!("{}  聚焦镜头 (F)", icons::CROSSHAIR)).clicked() {
                            select_entity_id = Some(ent_id);
                            focus_entity_id = Some(ent_id);
                            ui.close_menu();
                        }
                        if ui
                            .add_enabled(editing, egui::Button::new(format!("{}  复制实体", icons::COPY)))
                            .clicked()
                        {
                            duplicate_entity_id = Some(ent_id);
                            ui.close_menu();
                        }
                        ui.separator();
                        ui.add_enabled_ui(editing, |ui| {
                            ui.menu_button(format!("{}  添加子物体…", icons::PLUS), |ui| {
                                ui.set_min_width(164.0);
                                for &(prefab, label) in PREFAB_MENU_ITEMS {
                                    if ui.button(format!("{}  {label}", icons::CUBE)).clicked() {
                                        spawn_child_op = Some((ent_id, prefab, label));
                                        ui.close_menu();
                                    }
                                }
                            });
                        });
                        if has_parent
                            && ui
                                .add_enabled(
                                    editing,
                                    egui::Button::new(format!("{}  移回根层级 (Detach)", icons::ARROW_LINE_UP)),
                                )
                                .clicked()
                        {
                            reparent_op = Some((ent_id, None));
                            ui.close_menu();
                        }
                        if ui
                            .button(format!(
                                "{}  {}",
                                if ent_active { icons::EYE_SLASH } else { icons::EYE },
                                if ent_active { "隐藏实体" } else { "显示实体" }
                            ))
                            .clicked()
                        {
                            toggle_active_id = Some(ent_id);
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui
                            .add_enabled(
                                editing,
                                egui::Button::new(
                                    RichText::new(format!("{}  删除实体", icons::TRASH))
                                        .color(Palette::DANGER_RED),
                                ),
                            )
                            .clicked()
                        {
                            delete_entity_id = Some(ent_id);
                            ui.close_menu();
                        }
                    });

                    if caret_resp.is_some_and(|r| r.clicked()) {
                        toggle_collapse_id = Some(ent_id);
                    } else if eye_resp.clicked() {
                        toggle_active_id = Some(ent_id);
                    } else if !is_renaming && row_resp.double_clicked() {
                        select_entity_id = Some(ent_id);
                        focus_entity_id = Some(ent_id);
                    } else if !is_renaming && row_resp.clicked() {
                        select_entity_id = Some(ent_id);
                    }
                }

                if tree_rows.is_empty() {
                    ui.label(
                        RichText::new("没有匹配的实体")
                            .color(Palette::TEXT_MUTED)
                            .size(11.5),
                    );
                }
            }

            if ui_state.hierarchy_filter == HierarchyFilter::All {
                ui.add_space(10.0);
                ui.separator();
                ui.add_space(6.0);
            }

            if matches!(
                ui_state.hierarchy_filter,
                HierarchyFilter::All | HierarchyFilter::Lights
            ) {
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

                let mut matched_lights = 0usize;
                for light in &session.world.lights {
                    if !query.is_empty() && !light.name.to_ascii_lowercase().contains(query) {
                        continue;
                    }
                    matched_lights += 1;
                    let light_id = light.id;
                    let light_name = light.name.clone();
                    let selected = session.world.selected_light == Some(light_id);
                    let is_renaming = ui_state.rename_target == Some(RenameTarget::Light(light_id));
                    let row_h = 27.0;
                    let (row_rect, row_resp) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), row_h),
                        if is_renaming { Sense::hover() } else { Sense::click() },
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
                    if is_renaming {
                        let edit_rect = Rect::from_min_max(
                            Pos2::new(row_rect.left() + 26.0, row_rect.top() + 2.0),
                            Pos2::new(row_rect.right() - 22.0, row_rect.bottom() - 2.0),
                        );
                        let mut child_ui = ui.new_child(egui::UiBuilder::new().max_rect(edit_rect));
                        let edit_resp = child_ui.add_sized(
                            edit_rect.size(),
                            egui::TextEdit::singleline(&mut ui_state.rename_buffer),
                        );
                        if ui_state.rename_focus_requested {
                            edit_resp.request_focus();
                            ui_state.rename_focus_requested = false;
                        }
                        if ctx.input(|i| i.key_pressed(Key::Escape)) {
                            cancel_rename = true;
                        } else if (edit_resp.lost_focus() && ctx.input(|i| i.key_pressed(Key::Enter)))
                            || edit_resp.lost_focus()
                        {
                            commit_rename = Some((
                                RenameTarget::Light(light_id),
                                ui_state.rename_buffer.clone(),
                            ));
                        }
                    } else {
                        ui.painter().text(
                            Pos2::new(row_rect.left() + 28.0, row_rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            &light_name,
                            egui::FontId::proportional(12.0),
                            if selected {
                                Palette::TEXT_PRIMARY
                            } else {
                                Palette::TEXT_SECONDARY
                            },
                        );
                    }
                    ui.painter().circle_filled(
                        Pos2::new(row_rect.right() - 12.0, row_rect.center().y),
                        4.0,
                        lc,
                    );

                    row_resp.context_menu(|ui| {
                        ui.set_min_width(160.0);
                        if ui
                            .add_enabled(editing, egui::Button::new(format!("{}  重命名 (F2)", icons::PENCIL_SIMPLE)))
                            .clicked()
                        {
                            start_rename = Some((RenameTarget::Light(light_id), light_name.clone()));
                            ui.close_menu();
                        }
                        if ui.button(format!("{}  聚焦镜头 (F)", icons::CROSSHAIR)).clicked() {
                            select_light_id = Some(light_id);
                            focus_light_id = Some(light_id);
                            ui.close_menu();
                        }
                        if ui
                            .add_enabled(editing, egui::Button::new(format!("{}  复制光源", icons::COPY)))
                            .clicked()
                        {
                            duplicate_light_id = Some(light_id);
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui
                            .add_enabled(
                                editing,
                                egui::Button::new(
                                    RichText::new(format!("{}  删除光源", icons::TRASH))
                                        .color(Palette::DANGER_RED),
                                ),
                            )
                            .clicked()
                        {
                            delete_light_id = Some(light_id);
                            ui.close_menu();
                        }
                    });

                    if !is_renaming && row_resp.double_clicked() {
                        select_light_id = Some(light_id);
                        focus_light_id = Some(light_id);
                    } else if !is_renaming && row_resp.clicked() {
                        select_light_id = Some(light_id);
                    }
                }
                if matched_lights == 0 {
                    ui.label(
                        RichText::new("没有匹配的光源")
                            .color(Palette::TEXT_MUTED)
                            .size(11.5),
                    );
                }
            }
        });

    // Floating drag ghost pill following the cursor
    if let (Some(drag_id), Some(pos)) = (ui_state.dragging_entity_id, pointer_pos) {
        if let Some(ent) = session.world.entities.iter().find(|e| e.id == drag_id) {
            let painter = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::new("tree_drag_ghost")));
            let text = format!("{} {}  → 拖到目标物体设为子级", icons::TREE_STRUCTURE, ent.name);
            let galley = painter.layout_no_wrap(
                text,
                egui::FontId::proportional(11.5),
                Palette::TEXT_PRIMARY,
            );
            let badge_rect = Rect::from_min_size(
                pos + Vec2::new(14.0, 10.0),
                galley.size() + Vec2::new(16.0, 10.0),
            );
            painter.rect(
                badge_rect,
                CornerRadius::same(7),
                Palette::BG_HUD_SOLID,
                Stroke::new(1.0_f32, Palette::ACCENT),
                egui::StrokeKind::Inside,
            );
            painter.galley(badge_rect.min + Vec2::new(8.0, 5.0), galley, Palette::TEXT_PRIMARY);
        }
    }

    if !ctx.input(|i| i.pointer.any_down()) {
        ui_state.dragging_entity_id = None;
    }

    if let Some(id) = toggle_collapse_id {
        if !ui_state.collapsed_entities.remove(&id) {
            ui_state.collapsed_entities.insert(id);
        }
    }
    if let Some(id) = toggle_active_id {
        session.push_undo(format!("Toggle visibility #{id}"));
        if let Some(ent) = session.world.entities.iter_mut().find(|e| e.id == id) {
            ent.active = !ent.active;
            session.dirty = true;
        }
    }
    if let Some((child_id, new_parent)) = reparent_op {
        match session.reparent_entity(child_id, new_parent) {
            Ok(()) => {
                if let Some(pid) = new_parent {
                    ui_state.collapsed_entities.remove(&pid);
                    ui_state.push_toast(
                        ToastKind::Success,
                        "层级关系已更新",
                        format!("实体 #{child_id} 已挂入 #{pid} 子层级（世界坐标保持不变）"),
                        None,
                    );
                } else {
                    ui_state.push_toast(
                        ToastKind::Info,
                        "已移回根层级",
                        format!("实体 #{child_id} 已脱离父级"),
                        None,
                    );
                }
            }
            Err(err) => {
                ui_state.push_toast(ToastKind::Warning, "无法更改父级", err, None);
            }
        }
    }
    if let Some((parent_id, prefab, label)) = spawn_child_op {
        if let Some(new_id) = session.spawn_child_prefab(parent_id, prefab) {
            ui_state.collapsed_entities.remove(&parent_id);
            ui_state.queue(UiAction::FocusEntity(new_id));
            ui_state.push_toast(
                ToastKind::Success,
                format!("已添加子物体 {label}"),
                format!("实体 #{new_id} 已挂在 #{parent_id} 下"),
                None,
            );
        }
    }
    if let Some(id) = duplicate_entity_id {
        session.world.selected_entity = Some(id);
        session.world.selected_light = None;
        ui_state.queue(UiAction::DuplicateSelected);
    }
    if let Some(id) = delete_entity_id {
        session.delete_entity_by_id(id);
        ui_state.push_toast(
            ToastKind::Info,
            format!("已删除实体 #{id}"),
            "如有子物体已自动保留世界坐标移回根层级",
            None,
        );
    }
    if let Some(id) = duplicate_light_id {
        session.world.selected_light = Some(id);
        session.world.selected_entity = None;
        ui_state.queue(UiAction::DuplicateSelected);
    }
    if let Some(id) = delete_light_id {
        session.delete_light_by_id(id);
    }
    if cancel_rename {
        ui_state.rename_target = None;
    } else if let Some((target, new_name)) = commit_rename {
        match target {
            RenameTarget::Entity(id) => {
                session.rename_entity(id, new_name);
            }
            RenameTarget::Light(id) => {
                session.rename_light(id, new_name);
            }
        }
        ui_state.rename_target = None;
    }
    if let Some((target, name)) = start_rename {
        ui_state.begin_rename(target, &name);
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
