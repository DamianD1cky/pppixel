use egui::{Color32, CornerRadius, Frame, Margin, RichText, Sense, Stroke, Vec2};
use egui_phosphor::regular as icons;

use crate::session::{PlayState, StudioSession};

use super::state::{UiAction, UiState};
use super::theme::{mod_key_prefix, Palette};

pub fn draw_topbar(ctx: &egui::Context, session: &mut StudioSession, ui_state: &mut UiState) {
    let is_playing = session.play_state != PlayState::Editing;
    let bottom_stroke_color = if is_playing {
        Palette::PLAY_GREEN
    } else {
        Palette::BORDER_SUBTLE
    };

    let top_frame = Frame::new()
        .fill(Palette::BG_TOPBAR)
        .stroke(Stroke::new(1.0_f32, bottom_stroke_color))
        .inner_margin(Margin {
            left: if cfg!(target_os = "macos") { 80 } else { 12 },
            right: 12,
            top: 7,
            bottom: 7,
        });

    egui::TopBottomPanel::top("director_top_bar")
        .exact_height(44.0)
        .frame(top_frame)
        .show(ctx, |ui| {
            let bar_rect = ui.max_rect();

            // Allow dragging the macOS transparent titlebar background area
            if cfg!(target_os = "macos") {
                let drag_resp = ui.interact(
                    bar_rect,
                    ui.id().with("topbar_window_drag"),
                    Sense::drag(),
                );
                if drag_resp.drag_started_by(egui::PointerButton::Primary) {
                    ui_state.queue(UiAction::StartWindowDrag);
                }
            }

            ui.horizontal_centered(|ui| {
                // LEFT: Brand + Project Menu + Save + Undo/Redo
                ui.spacing_mut().item_spacing.x = 6.0;

                Frame::new()
                    .fill(Palette::ACCENT_SOFT)
                    .stroke(Stroke::new(1.0_f32, Palette::ACCENT))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(6, 3))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(format!("{} PPPixel", icons::CUBE_TRANSPARENT))
                                .color(Palette::ACCENT)
                                .strong()
                                .size(12.5),
                        );
                    });

                let dirty_dot = if session.dirty { " ●" } else { "" };
                let proj_label = format!(
                    "{}{dirty_dot} {}",
                    truncate_title(&session.title, 22),
                    icons::CARET_DOWN
                );
                ui.menu_button(
                    RichText::new(proj_label)
                        .color(Palette::TEXT_PRIMARY)
                        .size(12.5),
                    |ui| {
                        ui.set_min_width(210.0);
                        if ui
                            .button(format!("{}  新建工程…", icons::FOLDER_PLUS))
                            .clicked()
                        {
                            ui_state.show_new_project_modal = true;
                            ui.close_menu();
                        }
                        if ui
                            .button(format!("{}  打开工程目录…  (⌘O)", icons::FOLDER_OPEN))
                            .clicked()
                        {
                            ui_state.queue(UiAction::OpenProjectDialog);
                            ui.close_menu();
                        }
                        if ui
                            .button(format!("{}  打开场景 / .pppak…", icons::FILE_CODE))
                            .clicked()
                        {
                            ui_state.queue(UiAction::OpenSceneFileDialog);
                            ui.close_menu();
                        }
                        ui.separator();
                        ui.menu_button(
                            format!("{}  切换内置示例模板", icons::SQUARES_FOUR),
                            |ui| {
                                for (id, label) in [
                                    ("arpg", "ARPG 动作冒险 (arpg)"),
                                    ("tactics", "战棋策略棋盘 (tactics)"),
                                    ("platformer", "横版跳跃平台 (platformer)"),
                                    ("night_raid", "夜间突袭光照 (night_raid)"),
                                ] {
                                    if ui.button(label).clicked() {
                                        ui_state.queue(UiAction::SwitchTemplate(id.to_string()));
                                        ui.close_menu();
                                    }
                                }
                            },
                        );
                        ui.separator();
                        if ui
                            .button(format!("{}  保存工程  (⌘S)", icons::FLOPPY_DISK))
                            .clicked()
                        {
                            ui_state.queue(UiAction::SaveProject);
                            ui.close_menu();
                        }
                        if !session.is_template_session
                            && ui
                                .button(format!("{}  在文件管理器中打开目录", icons::ARROW_SQUARE_OUT))
                                .clicked()
                        {
                            ui_state.queue(UiAction::RevealInFileManager(
                                session.project_root.clone(),
                            ));
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui
                            .button(format!("{}  欢迎引导与快捷说明", icons::SPARKLE))
                            .clicked()
                        {
                            ui_state.show_welcome = true;
                            ui.close_menu();
                        }
                    },
                );

                // Save button
                let save_color = if session.dirty {
                    Palette::ACCENT_AMBER
                } else {
                    Palette::TEXT_SECONDARY
                };
                let save_fill = if session.dirty {
                    Palette::ACCENT_AMBER_SOFT
                } else {
                    Color32::TRANSPARENT
                };
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(icons::FLOPPY_DISK).color(save_color).size(14.5),
                        )
                        .fill(save_fill)
                        .stroke(Stroke::new(
                            1.0_f32,
                            if session.dirty {
                                Palette::ACCENT_AMBER
                            } else {
                                Color32::TRANSPARENT
                            },
                        ))
                        .corner_radius(CornerRadius::same(6)),
                    )
                    .on_hover_text(if session.dirty {
                        "有未保存改动 — 点击保存 (⌘S / Ctrl+S)"
                    } else {
                        "已保存 (⌘S / Ctrl+S)"
                    })
                    .clicked()
                {
                    ui_state.queue(UiAction::SaveProject);
                }

                // Undo / Redo buttons
                let undo_tip = session
                    .undo_label()
                    .map(|l| format!("撤销: {l} (⌘Z)"))
                    .unwrap_or_else(|| "无可撤销操作 (⌘Z)".to_string());
                if ui
                    .add_enabled(
                        session.can_undo(),
                        egui::Button::new(
                            RichText::new(icons::ARROW_COUNTER_CLOCKWISE).size(14.0),
                        )
                        .fill(Color32::TRANSPARENT)
                        .stroke(Stroke::NONE),
                    )
                    .on_hover_text(undo_tip)
                    .clicked()
                {
                    ui_state.queue(UiAction::Undo);
                }

                let redo_tip = session
                    .redo_label()
                    .map(|l| format!("重做: {l} (⇧⌘Z)"))
                    .unwrap_or_else(|| "无可重做操作 (⇧⌘Z)".to_string());
                if ui
                    .add_enabled(
                        session.can_redo(),
                        egui::Button::new(RichText::new(icons::ARROW_CLOCKWISE).size(14.0))
                            .fill(Color32::TRANSPARENT)
                            .stroke(Stroke::NONE),
                    )
                    .on_hover_text(redo_tip)
                    .clicked()
                {
                    ui_state.queue(UiAction::Redo);
                }

                // RIGHT: Export + Cmd+K + Live AI Sync indicator
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 7.0;

                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(format!("{} 导出", icons::PACKAGE))
                                    .color(Palette::TEXT_PRIMARY)
                                    .size(12.0),
                            )
                            .fill(Palette::BG_ELEVATED)
                            .stroke(Stroke::new(1.0_f32, Palette::BORDER_STRONG))
                            .corner_radius(CornerRadius::same(7)),
                        )
                        .on_hover_text("打包 PPPAK v2 或导出独立原生桌面游戏")
                        .clicked()
                    {
                        ui_state.show_export_modal = true;
                    }

                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(format!(
                                    "{} {}K",
                                    icons::MAGNIFYING_GLASS,
                                    mod_key_prefix()
                                ))
                                    .color(Palette::TEXT_SECONDARY)
                                    .size(11.5),
                            )
                            .fill(Palette::BG_CARD)
                            .stroke(Stroke::new(1.0_f32, Palette::BORDER_SUBTLE))
                            .corner_radius(CornerRadius::same(7)),
                        )
                        .on_hover_text("打开全局命令面板 (⌘K / Ctrl+K)")
                        .clicked()
                    {
                        ui_state.show_cmd_palette = true;
                        ui_state.cmd_focus_input = true;
                        ui_state.cmd_query.clear();
                        ui_state.cmd_selected_idx = 0;
                    }

                    // Live AI Agent Sync Status Pill
                    let recent_pulse = session
                        .last_reload_at
                        .map(|ts| (1.0 - ts.elapsed().as_secs_f32() / 2.6).clamp(0.0, 1.0))
                        .unwrap_or(0.0);
                    let rev = session.manifest.as_ref().map(|m| m.revision).unwrap_or(0);
                    let (dot_color, pill_text, pill_bg, pill_border, tip) =
                        if session.is_template_session {
                            (
                                Palette::AI_PURPLE,
                                format!("{} 连接 AI Agent", icons::SPARKLE),
                                Color32::from_rgba_unmultiplied(167, 139, 250, 26),
                                Palette::AI_PURPLE,
                                "当前为内置示例模板：点击了解如何新建/打开本地工程并与 AI Coding Agent 实时协同",
                            )
                        } else if recent_pulse > 0.01 {
                            (
                                Palette::AI_PURPLE,
                                format!("{} AI 刚热更新 · rev {rev}", icons::LIGHTNING),
                                Color32::from_rgba_unmultiplied(
                                    167,
                                    139,
                                    250,
                                    (35.0 + recent_pulse * 55.0) as u8,
                                ),
                                Palette::AI_PURPLE,
                                "检测到外部文件变更并已完成热重载 — 点击查看 AI 协同详情",
                            )
                        } else if session.reloader.is_some() {
                            (
                                Palette::PLAY_GREEN,
                                format!("{} Live Sync · rev {rev}", icons::BROADCAST),
                                Color32::from_rgba_unmultiplied(52, 211, 153, 20),
                                Color32::from_rgba_unmultiplied(52, 211, 153, 120),
                                "正在实时监听磁盘 .vox / style.dna.json / .scene.json / .luau / .wgsl — 点击复制 AI Agent 接入指令",
                            )
                        } else {
                            (
                                Palette::TEXT_MUTED,
                                format!("{} 离线预览", icons::PLUGS),
                                Palette::BG_CARD,
                                Palette::BORDER_SUBTLE,
                                "未开启磁盘监听 — 点击查看 AI Agent 接入方式",
                            )
                        };

                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(pill_text).color(dot_color).size(11.5),
                            )
                            .fill(pill_bg)
                            .stroke(Stroke::new(1.0_f32, pill_border))
                            .corner_radius(CornerRadius::same(14)),
                        )
                        .on_hover_text(tip)
                        .clicked()
                    {
                        ui_state.show_agent_modal = true;
                    }
                });
            });

            // CENTER: Unity / UE5 Transport Bar anchored exactly at horizontal center
            let center_x = bar_rect.center().x;
            let center_y = bar_rect.center().y;
            egui::Area::new(egui::Id::new("director_transport_center"))
                .order(egui::Order::Foreground)
                .fixed_pos(egui::pos2(center_x - 110.0, center_y - 15.0))
                .show(ctx, |ui| {
                    ui.allocate_ui_with_layout(
                        Vec2::new(220.0, 30.0),
                        egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
                        |ui| {
                            Frame::new()
                                .fill(if is_playing {
                                    Palette::PLAY_GREEN_BG
                                } else {
                                    Palette::BG_CARD
                                })
                                .stroke(Stroke::new(
                                    1.0_f32,
                                    if is_playing {
                                        Palette::PLAY_GREEN
                                    } else {
                                        Palette::BORDER_STRONG
                                    },
                                ))
                                .corner_radius(CornerRadius::same(16))
                                .inner_margin(Margin::symmetric(6, 2))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 4.0;
                                        match session.play_state {
                                            PlayState::Editing => {
                                                if ui
                                                    .add(
                                                        egui::Button::new(
                                                            RichText::new(format!(
                                                                "{} 试玩",
                                                                icons::PLAY
                                                            ))
                                                            .color(Palette::PLAY_GREEN)
                                                            .strong()
                                                            .size(12.5),
                                                        )
                                                        .fill(Color32::TRANSPARENT)
                                                        .stroke(Stroke::NONE)
                                                        .corner_radius(CornerRadius::same(12)),
                                                    )
                                                    .on_hover_text(
                                                        "进入实时试玩沙箱（停止后自动 100% 无损回滚场景）",
                                                    )
                                                    .clicked()
                                                {
                                                    ui_state.queue(UiAction::TogglePlay);
                                                }
                                            }
                                            PlayState::Playing | PlayState::Paused => {
                                                let is_paused =
                                                    session.play_state == PlayState::Paused;
                                                let label = if is_paused {
                                                    format!("{} 继续", icons::PLAY)
                                                } else {
                                                    format!("{} 暂停", icons::PAUSE)
                                                };
                                                if ui
                                                    .add(
                                                        egui::Button::new(
                                                            RichText::new(label)
                                                                .color(Palette::PLAY_GREEN)
                                                                .strong()
                                                                .size(12.0),
                                                        )
                                                        .fill(Color32::TRANSPARENT)
                                                        .stroke(Stroke::NONE),
                                                    )
                                                    .on_hover_text("暂停 / 继续试玩仿真")
                                                    .clicked()
                                                {
                                                    ui_state.queue(UiAction::TogglePlay);
                                                }

                                                if is_paused
                                                    && ui
                                                        .add(
                                                            egui::Button::new(
                                                                RichText::new(icons::SKIP_FORWARD)
                                                                    .color(Palette::TEXT_PRIMARY)
                                                                    .size(13.0),
                                                            )
                                                            .fill(Color32::TRANSPARENT)
                                                            .stroke(Stroke::NONE),
                                                        )
                                                        .on_hover_text("单步推进 1 帧 (60Hz 确定性步长)")
                                                        .clicked()
                                                    {
                                                        ui_state.queue(UiAction::StepPlayOnce);
                                                    }

                                                if ui
                                                    .add(
                                                        egui::Button::new(
                                                            RichText::new(format!(
                                                                "{} 停止回滚",
                                                                icons::STOP
                                                            ))
                                                            .color(Palette::DANGER_RED)
                                                            .strong()
                                                            .size(12.0),
                                                        )
                                                        .fill(Palette::DANGER_RED_BG)
                                                        .stroke(Stroke::new(
                                                            1.0_f32,
                                                            Palette::DANGER_RED,
                                                        ))
                                                        .corner_radius(CornerRadius::same(11)),
                                                    )
                                                    .on_hover_text(
                                                        "退出试玩并无损恢复进入前的场景快照 (Esc)",
                                                    )
                                                    .clicked()
                                                {
                                                    ui_state.queue(UiAction::StopPlay);
                                                }
                                            }
                                        }
                                    });
                                });
                        },
                    );
                });
        });
}

fn truncate_title(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}
