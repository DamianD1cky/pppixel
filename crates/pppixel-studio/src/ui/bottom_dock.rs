use egui::{Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use egui_phosphor::regular as icons;
use crate::HotReloadKind;

use crate::session::{PlayState, StudioSession};

use super::state::{BottomDockTab, ToastKind, UiAction, UiState};
use super::theme::Palette;

pub fn draw_bottom_dock(
    ctx: &egui::Context,
    session: &mut StudioSession,
    ui_state: &mut UiState,
) {
    let Some(active_tab) = ui_state.bottom_dock_tab else {
        return;
    };

    let frame = Frame::new()
        .fill(Palette::BG_PANEL)
        .stroke(Stroke::new(1.0_f32, Palette::BORDER_SUBTLE))
        .inner_margin(Margin::symmetric(12, 8));

    let resp = egui::TopBottomPanel::bottom("director_bottom_dock")
        .resizable(true)
        .default_height(ui_state.bottom_dock_height)
        .height_range(120.0..=380.0)
        .frame(frame)
        .show(ctx, |ui| {
            // Dock header row
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (tab_icon, tab_title) = match active_tab {
                    BottomDockTab::Assets => (icons::CUBE, "VOX 资产库"),
                    BottomDockTab::ReloadLog => (icons::LIGHTNING, "AI / 磁盘热更新日志"),
                    BottomDockTab::Script => (icons::CODE, "Luau 脚本预览"),
                };
                ui.label(RichText::new(tab_icon).color(Palette::ACCENT).size(13.5));
                ui.label(
                    RichText::new(tab_title)
                        .color(Palette::TEXT_PRIMARY)
                        .strong()
                        .size(12.2),
                );

                if active_tab == BottomDockTab::Assets {
                    ui.add_space(8.0);
                    ui.add_sized(
                        [210.0, 22.0],
                        egui::TextEdit::singleline(&mut ui_state.bottom_asset_query)
                            .hint_text(format!("{} 筛选 .vox 文件…", icons::MAGNIFYING_GLASS)),
                    );
                } else if active_tab == BottomDockTab::Script {
                    if let Some(ref path) = session.script_path {
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(path.display().to_string())
                                .color(Palette::TEXT_MUTED)
                                .size(10.5)
                                .monospace(),
                        );
                    }
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if ui
                        .add_sized(
                            [22.0, 22.0],
                            egui::Button::new(RichText::new(icons::X).size(12.0))
                                .fill(Palette::BG_ELEVATED)
                                .stroke(Stroke::NONE)
                                .corner_radius(CornerRadius::same(5)),
                        )
                        .on_hover_text("收起底部面板")
                        .clicked()
                    {
                        ui_state.bottom_dock_tab = None;
                        ui_state.save_layout_prefs();
                    }

                    if active_tab == BottomDockTab::Assets
                        && ui
                            .button(format!("{} 连接 AI 造物", icons::SPARKLE))
                            .clicked()
                    {
                        ui_state.show_agent_modal = true;
                    } else if active_tab == BottomDockTab::Script {
                        if let Some(ref path) = session.script_path {
                            if ui
                                .button(format!("{} 在文件管理器中打开", icons::ARROW_SQUARE_OUT))
                                .clicked()
                            {
                                ui_state.queue(UiAction::RevealInFileManager(path.clone()));
                            }
                        }
                    }
                });
            });

            ui.add_space(5.0);
            ui.separator();
            ui.add_space(5.0);

            match active_tab {
                BottomDockTab::Assets => draw_assets_grid(ui, session, ui_state),
                BottomDockTab::ReloadLog => draw_reload_log_table(ui, session),
                BottomDockTab::Script => draw_script_preview(ui, session),
            }
        });

    let cur_h = resp.response.rect.height().clamp(120.0, 380.0);
    if (cur_h - ui_state.bottom_dock_height).abs() > 1.5 && !ctx.input(|i| i.pointer.any_down()) {
        ui_state.bottom_dock_height = cur_h;
        ui_state.save_layout_prefs();
    }
}

fn draw_assets_grid(ui: &mut egui::Ui, session: &mut StudioSession, ui_state: &mut UiState) {
    if session.available_vox_assets.is_empty() {
        ui.horizontal_centered(|ui| {
            ui.label(
                RichText::new(icons::CUBE_TRANSPARENT)
                    .color(Palette::AI_PURPLE)
                    .size(22.0),
            );
            ui.vertical(|ui| {
                ui.label(
                    RichText::new("工程 assets/vox/ 下暂无 .vox 模型")
                        .color(Palette::TEXT_PRIMARY)
                        .strong()
                        .size(12.0),
                );
                ui.label(
                    RichText::new("放入 MagicaVoxel .vox 或让 AI Agent 执行 `pppixel vox build` 即可毫秒热识别并在此网格一键放置。")
                        .color(Palette::TEXT_SECONDARY)
                        .size(11.0),
                );
            });
        });
        return;
    }

    let query = ui_state.bottom_asset_query.trim().to_ascii_lowercase();
    let assets: Vec<String> = session
        .available_vox_assets
        .iter()
        .filter(|rel| query.is_empty() || rel.to_ascii_lowercase().contains(&query))
        .cloned()
        .collect();

    if assets.is_empty() {
        ui.label(
            RichText::new("没有匹配的 .vox 模型")
                .color(Palette::TEXT_MUTED)
                .size(11.5),
        );
        return;
    }

    let avail_w = ui.available_width();
    let card_min_w = 260.0_f32;
    let cols = ((avail_w / card_min_w).floor() as usize).clamp(1, 6);
    let card_w = ((avail_w - (cols.saturating_sub(1) as f32) * 8.0) / cols as f32).max(160.0);
    let editing = session.play_state == PlayState::Editing;

    egui::ScrollArea::vertical()
        .id_salt("bottom_dock_assets_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for chunk in assets.chunks(cols) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    for rel in chunk {
                        let file_name = rel.rsplit('/').next().unwrap_or(rel);
                        Frame::new()
                            .fill(Palette::BG_CARD)
                            .stroke(Stroke::new(1.0_f32, Palette::BORDER_SUBTLE))
                            .corner_radius(CornerRadius::same(7))
                            .inner_margin(Margin::symmetric(9, 7))
                            .show(ui, |ui| {
                                ui.set_width((card_w - 20.0).max(140.0));
                                ui.horizontal(|ui| {
                                    let inner_w = ui.available_width();
                                    let btn_w = 56.0_f32;
                                    let text_w = (inner_w - btn_w - 30.0).max(72.0);
                                    ui.label(
                                        RichText::new(icons::CUBE_TRANSPARENT)
                                            .color(Palette::AI_PURPLE)
                                            .size(18.0),
                                    );
                                    ui.allocate_ui_with_layout(
                                        egui::Vec2::new(text_w, 30.0),
                                        egui::Layout::top_down(egui::Align::LEFT),
                                        |ui| {
                                            ui.set_max_width(text_w);
                                            ui.spacing_mut().item_spacing.y = 1.0;
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(file_name)
                                                        .color(Palette::TEXT_PRIMARY)
                                                        .strong()
                                                        .size(11.8),
                                                )
                                                .truncate(),
                                            );
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(rel)
                                                        .color(Palette::TEXT_MUTED)
                                                        .size(9.8)
                                                        .monospace(),
                                                )
                                                .truncate(),
                                            );
                                        },
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui
                                                .add_enabled(
                                                    editing,
                                                    egui::Button::new(
                                                        RichText::new(format!("{} 放置", icons::PLUS))
                                                            .color(Palette::ACCENT)
                                                            .size(11.0),
                                                    )
                                                    .fill(Palette::ACCENT_SOFT)
                                                    .stroke(Stroke::NONE)
                                                    .corner_radius(CornerRadius::same(5)),
                                                )
                                                .on_hover_text("放入当前镜头中心并选中")
                                                .clicked()
                                            {
                                                match session.spawn_vox_entity(rel) {
                                                    Ok(id) => {
                                                        ui_state.queue(UiAction::FocusEntity(id));
                                                        ui_state.push_toast(
                                                            ToastKind::Success,
                                                            format!("已放置 {file_name}"),
                                                            format!("实体 #{id} 已选中，拖动 3D 轴可精调"),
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
                    }
                });
                ui.add_space(6.0);
            }
        });
}

fn draw_reload_log_table(ui: &mut egui::Ui, session: &StudioSession) {
    if session.reload_log.is_empty() {
        ui.label(
            RichText::new(format!(
                "{} 尚未记录热重载事件。修改工程内的 .vox / style.dna.json / .scene.json / .luau / .wgsl 文件时，毫秒级同步流水会自动显示在此。",
                icons::BROADCAST
            ))
            .color(Palette::TEXT_MUTED)
            .size(11.5),
        );
        return;
    }

    egui::ScrollArea::vertical()
        .id_salt("bottom_dock_reload_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Grid::new("bottom_reload_grid")
                .num_columns(5)
                .spacing([12.0, 5.0])
                .striped(true)
                .show(ui, |ui| {
                    ui.label(RichText::new("状态").color(Palette::TEXT_MUTED).size(10.5));
                    ui.label(RichText::new("类型").color(Palette::TEXT_MUTED).size(10.5));
                    ui.label(RichText::new("文件").color(Palette::TEXT_MUTED).size(10.5));
                    ui.label(RichText::new("耗时").color(Palette::TEXT_MUTED).size(10.5));
                    ui.label(RichText::new("说明").color(Palette::TEXT_MUTED).size(10.5));
                    ui.end_row();

                    for rec in session.reload_log.iter().rev() {
                        let (icon, col) = if rec.ok {
                            (icons::CHECK_CIRCLE, Palette::PLAY_GREEN)
                        } else {
                            (icons::X_CIRCLE, Palette::DANGER_RED)
                        };
                        let kind_label = match rec.kind {
                            HotReloadKind::StyleDna => "Style",
                            HotReloadKind::Scene => "Scene",
                            HotReloadKind::Vox => "VOX",
                            HotReloadKind::Luau => "Luau",
                            HotReloadKind::Wgsl => "WGSL",
                        };
                        ui.label(RichText::new(icon).color(col).size(12.0));
                        Frame::new()
                            .fill(Palette::BG_ELEVATED)
                            .corner_radius(CornerRadius::same(4))
                            .inner_margin(Margin::symmetric(5, 1))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(kind_label)
                                        .color(Palette::ACCENT)
                                        .size(10.0)
                                        .monospace(),
                                );
                            });
                        ui.label(
                            RichText::new(&rec.rel_path)
                                .color(Palette::TEXT_PRIMARY)
                                .size(11.0)
                                .monospace(),
                        );
                        ui.label(
                            RichText::new(format!("{:.1} ms", rec.elapsed_ms))
                                .color(Palette::TEXT_SECONDARY)
                                .size(10.5)
                                .monospace(),
                        );
                        ui.label(
                            RichText::new(&rec.message)
                                .color(if rec.ok {
                                    Palette::TEXT_SECONDARY
                                } else {
                                    Palette::DANGER_RED
                                })
                                .size(11.0),
                        );
                        ui.end_row();
                    }
                });
        });
}

fn draw_script_preview(ui: &mut egui::Ui, session: &StudioSession) {
    let source = if session.script_source.trim().is_empty() {
        "-- 当前工程尚未绑定 scripts/main.luau 脚本。\n-- 你可以在工程目录中编辑 .luau 文件，或让 AI Coding Agent 生成玩法逻辑并自动热重载。"
    } else {
        session.script_source.as_str()
    };

    Frame::new()
        .fill(Palette::BG_INPUT)
        .stroke(Stroke::new(1.0_f32, Palette::BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::both()
                .id_salt("bottom_dock_script_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for (line_idx, line) in source.lines().enumerate() {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            ui.label(
                                RichText::new(format!("{:>3}", line_idx + 1))
                                    .color(Palette::TEXT_MUTED)
                                    .size(10.8)
                                    .monospace(),
                            );
                            let line_col = if line.trim_start().starts_with("--") {
                                Color32::from_rgb(112, 134, 152)
                            } else {
                                Palette::TEXT_PRIMARY
                            };
                            ui.label(RichText::new(line).color(line_col).size(11.2).monospace());
                        });
                    }
                });
        });
}
