use egui::{Color32, CornerRadius, Frame, Key, Margin, RichText, Stroke, Vec2};
use egui_phosphor::regular as icons;
use pppixel_core::{DebugView, VoxelPrefab};

use crate::session::{GizmoTool, PlayState, StudioSession};

use super::state::{BottomDockTab, ToastKind, UiAction, UiState};
use super::theme::{mod_key_prefix, Palette};

pub fn draw_bottom_status_bar(
    ctx: &egui::Context,
    session: &StudioSession,
    ui_state: &mut UiState,
    backend_name: &str,
    fps: f32,
) {
    let frame = Frame::new()
        .fill(Palette::BG_TOPBAR)
        .stroke(Stroke::new(1.0_f32, Palette::BORDER_SUBTLE))
        .inner_margin(Margin::symmetric(10, 4));

    egui::TopBottomPanel::bottom("director_status_bar")
        .exact_height(30.0)
        .frame(frame)
        .show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;

                // LEFT: Godot-style Bottom Dock toggle tabs (0 viewport cost when collapsed)
                let vox_count = session.available_vox_assets.len();
                let reload_count = session.reload_log.len();
                draw_dock_tab_btn(
                    ui,
                    ui_state.bottom_dock_tab == Some(BottomDockTab::Assets),
                    icons::CUBE,
                    &format!("资产库 ({vox_count})"),
                    "展开 / 收起底部 VOX 资产库网格",
                    || ui_state.toggle_bottom_dock(BottomDockTab::Assets),
                );
                draw_dock_tab_btn(
                    ui,
                    ui_state.bottom_dock_tab == Some(BottomDockTab::ReloadLog),
                    icons::LIGHTNING,
                    &format!("热更新 ({reload_count})"),
                    "展开 / 收起 AI 与磁盘热更新流水",
                    || ui_state.toggle_bottom_dock(BottomDockTab::ReloadLog),
                );
                draw_dock_tab_btn(
                    ui,
                    ui_state.bottom_dock_tab == Some(BottomDockTab::Script),
                    icons::CODE,
                    "Luau 脚本",
                    "展开 / 收起主 Luau 脚本预览",
                    || ui_state.toggle_bottom_dock(BottomDockTab::Script),
                );

                ui.separator();

                // Dynamic Blender-style context action hints
                if session.play_state != PlayState::Editing {
                    hint_badge(ui, "WASD", "移动角色");
                    hint_badge(ui, "Space", "交互/动作");
                    hint_badge(ui, "Esc", "停止试玩并无损回滚");
                } else if let Some(axis) = ui_state.active_gizmo_axis {
                    let mode = match session.gizmo_tool {
                        GizmoTool::Translate => format!(
                            "沿 {axis:?} {}移动",
                            if session.gizmo_local_space { "局部" } else { "世界" }
                        ),
                        GizmoTool::RotateY => "旋转朝向".to_string(),
                        GizmoTool::Scale => "调整缩放".to_string(),
                    };
                    ui.label(
                        RichText::new(format!("{} {mode}", icons::ARROWS_OUT_CARDINAL))
                            .color(Palette::ACCENT)
                            .strong()
                            .size(11.5),
                    );
                    hint_badge(ui, "Shift", "0.25× 精细微调");
                    hint_badge(ui, "右键 / Esc", "取消变换");
                    if session.gizmo_snap {
                        hint_badge(ui, "Snap", "已开启网格吸附");
                    }
                } else if session.world.selected_entity.is_some()
                    || session.world.selected_light.is_some()
                {
                    let mk = mod_key_prefix();
                    hint_badge(ui, "W/E/R", "移动/旋转/缩放");
                    hint_badge(ui, "T", if session.gizmo_local_space { "局部坐标" } else { "世界坐标" });
                    hint_badge(ui, "F2", "重命名");
                    hint_badge(ui, "F", "聚焦镜头");
                    hint_badge(ui, &format!("{mk}D"), "复制");
                    hint_badge(ui, "Del", "删除");
                } else {
                    let mk = mod_key_prefix();
                    hint_badge(ui, "左键", "选中物体");
                    hint_badge(ui, "右键拖动", "旋转视角");
                    hint_badge(ui, "中键拖动", "平移");
                    hint_badge(ui, "滚轮", "缩放");
                    hint_badge(ui, &format!("{mk}K"), "命令面板");
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;

                    // One-click Zen / Focus Viewport toggle (Shift+F11 / F11)
                    let zen = ui_state.is_zen_mode();
                    draw_dock_tab_btn(
                        ui,
                        zen,
                        if zen { icons::CORNERS_IN } else { icons::CORNERS_OUT },
                        if zen { "退出专注" } else { "专注视口" },
                        "一键折叠/恢复左右与底部面板，最大化 3D 视口 (F11 / Shift+F11)",
                        || ui_state.toggle_zen_mode(),
                    );

                    ui.separator();

                    let short_gpu = short_backend_label(backend_name);
                    ui.label(
                        RichText::new(short_gpu)
                            .color(Palette::TEXT_MUTED)
                            .size(11.0)
                            .monospace(),
                    )
                    .on_hover_text(format!("GPU 渲染后端: {backend_name}"));

                    let res = session.world.style.camera.virtual_resolution;
                    ui.label(
                        RichText::new(format!("{}×{}px", res[0], res[1]))
                            .color(Palette::TEXT_SECONDARY)
                            .size(11.0)
                            .monospace(),
                    )
                    .on_hover_text("Style DNA 锁定的 1× 虚拟像素画布分辨率");

                    let fps_col = if fps >= 50.0 {
                        Palette::PLAY_GREEN
                    } else if fps >= 28.0 {
                        Palette::ACCENT_AMBER
                    } else {
                        Palette::DANGER_RED
                    };
                    ui.label(
                        RichText::new(format!("{fps:.0} FPS"))
                            .color(fps_col)
                            .size(11.0)
                            .monospace(),
                    );
                });
            });
        });
}

fn draw_dock_tab_btn(
    ui: &mut egui::Ui,
    active: bool,
    icon: &str,
    label: &str,
    tooltip: &str,
    on_click: impl FnOnce(),
) {
    let fill = if active {
        Color32::from_rgba_unmultiplied(76, 194, 255, 36)
    } else {
        Color32::TRANSPARENT
    };
    let stroke = if active {
        Stroke::new(1.0_f32, Palette::ACCENT)
    } else {
        Stroke::new(1.0_f32, Color32::TRANSPARENT)
    };
    let col = if active {
        Palette::ACCENT
    } else {
        Palette::TEXT_SECONDARY
    };
    if ui
        .add(
            egui::Button::new(RichText::new(format!("{icon} {label}")).color(col).size(11.0))
                .fill(fill)
                .stroke(stroke)
                .corner_radius(CornerRadius::same(5)),
        )
        .on_hover_text(tooltip)
        .clicked()
    {
        on_click();
    }
}

fn hint_badge(ui: &mut egui::Ui, key: &str, desc: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        Frame::new()
            .fill(Palette::BG_ELEVATED)
            .stroke(Stroke::new(1.0_f32, Palette::BORDER_SUBTLE))
            .corner_radius(CornerRadius::same(4))
            .inner_margin(Margin::symmetric(5, 1))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(key)
                        .color(Palette::TEXT_PRIMARY)
                        .size(10.0)
                        .monospace(),
                );
            });
        ui.label(
            RichText::new(desc)
                .color(Palette::TEXT_SECONDARY)
                .size(11.0),
        );
    });
}

fn short_backend_label(raw: &str) -> String {
    if let Some((backend, rest)) = raw.split_once('(') {
        let gpu = rest.trim_end_matches(')');
        let short_gpu: String = gpu.chars().take(24).collect();
        format!("{} · {}", backend.trim(), short_gpu.trim())
    } else {
        raw.chars().take(28).collect()
    }
}

pub fn draw_all_modals(
    ctx: &egui::Context,
    session: &mut StudioSession,
    ui_state: &mut UiState,
) {
    if ui_state.show_cmd_palette {
        draw_command_palette(ctx, session, ui_state);
    }
    if ui_state.show_welcome {
        draw_welcome_modal(ctx, session, ui_state);
    }
    if ui_state.show_new_project_modal {
        draw_new_project_modal(ctx, ui_state);
    }
    if ui_state.show_agent_modal {
        draw_agent_modal(ctx, session, ui_state);
    }
    if ui_state.show_export_modal {
        draw_export_modal(ctx, session, ui_state);
    }
}

enum CmdExec {
    Action(UiAction),
    SpawnPrefab(VoxelPrefab, &'static str),
    SpawnLight,
    SetDebugView(DebugView),
    ToggleZenMode,
    ToggleBottomDock(BottomDockTab),
    OpenNewProject,
    OpenAgentModal,
    OpenExportModal,
}

struct CmdEntry {
    icon: &'static str,
    category: &'static str,
    title: String,
    subtitle: String,
    exec: CmdExec,
}

fn draw_command_palette(
    ctx: &egui::Context,
    session: &mut StudioSession,
    ui_state: &mut UiState,
) {
    let mut entries: Vec<CmdEntry> = vec![
        CmdEntry {
            icon: icons::PLAY,
            category: "运控",
            title: if session.play_state == PlayState::Editing {
                "开始试玩沙箱 (Play)".into()
            } else {
                "停止试玩并无损回滚 (Stop)".into()
            },
            subtitle: "运行 Luau 脚本与物理并支持退出回滚".into(),
            exec: CmdExec::Action(if session.play_state == PlayState::Editing {
                UiAction::TogglePlay
            } else {
                UiAction::StopPlay
            }),
        },
        CmdEntry {
            icon: icons::FLOPPY_DISK,
            category: "工程",
            title: "保存当前工程 (Save)".into(),
            subtitle: "原子写入 scene.json 与 style.dna.json".into(),
            exec: CmdExec::Action(UiAction::SaveProject),
        },
        CmdEntry {
            icon: icons::FOLDER_PLUS,
            category: "工程",
            title: "新建 PPPixel 本地工程".into(),
            subtitle: "初始化磁盘目录以启用 AI Agent 实时热重载".into(),
            exec: CmdExec::OpenNewProject,
        },
        CmdEntry {
            icon: icons::FOLDER_OPEN,
            category: "工程",
            title: "打开本地工程目录…".into(),
            subtitle: "调用系统文件选择器打开 project.pppixel.json 目录".into(),
            exec: CmdExec::Action(UiAction::OpenProjectDialog),
        },
        CmdEntry {
            icon: icons::SPARKLE,
            category: "AI 协同",
            title: "连接 AI Coding Agent（复制指令与 Skill 提示词）".into(),
            subtitle: "让 Codex / Claude Code / Cursor 实时造物并毫秒热重载".into(),
            exec: CmdExec::OpenAgentModal,
        },
        CmdEntry {
            icon: icons::PACKAGE,
            category: "交付",
            title: "导出 PPPAK v2 / 独立原生游戏包".into(),
            subtitle: "打包为 ~10-15MB 原生桌面游戏".into(),
            exec: CmdExec::OpenExportModal,
        },
        CmdEntry {
            icon: icons::CROSSHAIR,
            category: "视角",
            title: "复位默认镜头".into(),
            subtitle: "恢复等距视角与默认缩放".into(),
            exec: CmdExec::Action(UiAction::ResetCamera),
        },
        CmdEntry {
            icon: icons::CORNERS_OUT,
            category: "布局",
            title: "切换专注视口模式 (Zen Mode · F11)".into(),
            subtitle: "一键折叠/恢复左右面板与底部 Dock，最大化 3D 视口".into(),
            exec: CmdExec::ToggleZenMode,
        },
        CmdEntry {
            icon: icons::CUBE,
            category: "布局",
            title: "展开 / 收起底部 VOX 资产库".into(),
            subtitle: "在底栏多列网格中浏览并放置 .vox 模型".into(),
            exec: CmdExec::ToggleBottomDock(BottomDockTab::Assets),
        },
        CmdEntry {
            icon: icons::LIGHTNING,
            category: "布局",
            title: "展开 / 收起底部热更新日志".into(),
            subtitle: "查看 AI Agent 与磁盘文件的毫秒级热重载流水".into(),
            exec: CmdExec::ToggleBottomDock(BottomDockTab::ReloadLog),
        },
        CmdEntry {
            icon: icons::CODE,
            category: "布局",
            title: "展开 / 收起底部 Luau 脚本预览".into(),
            subtitle: "查看工程主脚本内容并在文件管理器中定位".into(),
            exec: CmdExec::ToggleBottomDock(BottomDockTab::Script),
        },
    ];

    for (id, zh) in [
        ("cozy-pastel", "柔和手绘 Cozy Pastel"),
        ("coastal-clockwork", "海岸发条 Coastal Clockwork"),
        ("neon-noir", "赛博霓虹 Neon Noir"),
        ("dungeon-ember", "地牢余烬 Dungeon Ember"),
    ] {
        entries.push(CmdEntry {
            icon: icons::PALETTE,
            category: "Style DNA",
            title: format!("切换风格：{zh}"),
            subtitle: format!("1 帧重编译 OKLab 色板 ({id})"),
            exec: CmdExec::Action(UiAction::ApplyStylePreset(id.to_string())),
        });
    }

    for (view, zh) in [
        (DebugView::Lit, "实景渲染 (Lit)"),
        (DebugView::Normals, "表面法线调试 (Normals)"),
        (DebugView::Depth, "场景深度缓冲 (Depth)"),
        (DebugView::Albedo, "原始语义固有色 (Albedo)"),
        (DebugView::Wetness, "地表湿润场调试 (Wetness)"),
    ] {
        entries.push(CmdEntry {
            icon: icons::EYE,
            category: "视图",
            title: format!("切换渲染视图：{zh}"),
            subtitle: "实时检查 2× 超采样 G-Buffer 输出".into(),
            exec: CmdExec::SetDebugView(view),
        });
    }

    for (prefab, label) in [
        (VoxelPrefab::Crate, "木箱 Crate"),
        (VoxelPrefab::Hero, "角色 Hero"),
        (VoxelPrefab::House, "小屋 House"),
        (VoxelPrefab::Tower, "哨塔 Tower"),
        (VoxelPrefab::Tree, "树木 Tree"),
        (VoxelPrefab::Crystal, "晶体 Crystal"),
    ] {
        entries.push(CmdEntry {
            icon: icons::PLUS_CIRCLE,
            category: "添加",
            title: format!("添加预制体：{label}"),
            subtitle: "放置到当前镜头中心并自动聚焦".into(),
            exec: CmdExec::SpawnPrefab(prefab, label),
        });
    }
    entries.push(CmdEntry {
        icon: icons::LIGHTBULB,
        category: "添加",
        title: "添加动态点光源 (PointLight)".into(),
        subtitle: "参与 Compute Voxel GI 与像素光照".into(),
        exec: CmdExec::SpawnLight,
    });

    for ent in &session.world.entities {
        entries.push(CmdEntry {
            icon: icons::CUBE,
            category: "定位实体",
            title: format!("选中并聚焦：{} (#{})", ent.name, ent.id),
            subtitle: format!(
                "位置 ({:.1}, {:.1}, {:.1})",
                ent.pos[0], ent.pos[1], ent.pos[2]
            ),
            exec: CmdExec::Action(UiAction::FocusEntity(ent.id)),
        });
    }

    let q = ui_state.cmd_query.trim().to_ascii_lowercase();
    let filtered: Vec<usize> = entries
        .iter()
        .enumerate()
        .filter(|(_, e)| {
            q.is_empty()
                || e.title.to_ascii_lowercase().contains(&q)
                || e.subtitle.to_ascii_lowercase().contains(&q)
                || e.category.to_ascii_lowercase().contains(&q)
        })
        .map(|(idx, _)| idx)
        .collect();

    if !filtered.is_empty() {
        ui_state.cmd_selected_idx = ui_state.cmd_selected_idx.min(filtered.len() - 1);
    } else {
        ui_state.cmd_selected_idx = 0;
    }

    let mut execute_idx: Option<usize> = None;
    let mut close_palette = false;

    ctx.input(|i| {
        if i.key_pressed(Key::Escape) {
            close_palette = true;
        }
        if i.key_pressed(Key::ArrowDown) && !filtered.is_empty() {
            ui_state.cmd_selected_idx = (ui_state.cmd_selected_idx + 1) % filtered.len();
        }
        if i.key_pressed(Key::ArrowUp) && !filtered.is_empty() {
            ui_state.cmd_selected_idx =
                (ui_state.cmd_selected_idx + filtered.len() - 1) % filtered.len();
        }
        if i.key_pressed(Key::Enter) && !filtered.is_empty() {
            execute_idx = Some(filtered[ui_state.cmd_selected_idx]);
        }
    });

    let screen = ctx.screen_rect();
    // Dim backdrop
    egui::Area::new(egui::Id::new("cmd_palette_backdrop"))
        .order(egui::Order::Middle)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(screen.size(), egui::Sense::click());
            ui.painter()
                .rect_filled(rect, 0.0, Color32::from_black_alpha(120));
            if resp.clicked() {
                close_palette = true;
            }
        });

    egui::Window::new("命令面板")
        .id(egui::Id::new("cmd_palette_window"))
        .title_bar(false)
        .resizable(false)
        .collapsible(false)
        .anchor(egui::Align2::CENTER_TOP, Vec2::new(0.0, 78.0))
        .min_width(520.0)
        .max_width(520.0)
        .frame(
            Frame::new()
                .fill(Palette::BG_CARD)
                .stroke(Stroke::new(1.2_f32, Palette::BORDER_STRONG))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::same(12)),
        )
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(icons::MAGNIFYING_GLASS)
                        .color(Palette::ACCENT)
                        .size(16.0),
                );
                let input = ui.add_sized(
                    [ui.available_width() - 48.0, 30.0],
                    egui::TextEdit::singleline(&mut ui_state.cmd_query)
                        .hint_text("搜索命令、Style DNA 风格、渲染视图或场景实体…")
                        .frame(false),
                );
                if ui_state.cmd_focus_input {
                    input.request_focus();
                    ui_state.cmd_focus_input = false;
                }
                ui.label(
                    RichText::new("ESC")
                        .color(Palette::TEXT_MUTED)
                        .size(10.0)
                        .monospace(),
                );
            });
            ui.separator();
            ui.add_space(4.0);

            egui::ScrollArea::vertical()
                .max_height(340.0)
                .show(ui, |ui| {
                    if filtered.is_empty() {
                        ui.label(
                            RichText::new("没有找到匹配的命令或实体")
                                .color(Palette::TEXT_MUTED)
                                .size(12.0),
                        );
                    }
                    for (pos, &entry_idx) in filtered.iter().take(24).enumerate() {
                        let entry = &entries[entry_idx];
                        let selected = pos == ui_state.cmd_selected_idx;
                        let (r, resp) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 40.0),
                            egui::Sense::click(),
                        );
                        if resp.hovered() {
                            ui_state.cmd_selected_idx = pos;
                        }
                        let bg = if selected {
                            Color32::from_rgba_unmultiplied(76, 194, 255, 34)
                        } else {
                            Color32::TRANSPARENT
                        };
                        let p = ui.painter();
                        p.rect_filled(r, CornerRadius::same(7), bg);
                        p.text(
                            egui::pos2(r.left() + 12.0, r.center().y),
                            egui::Align2::LEFT_CENTER,
                            entry.icon,
                            egui::FontId::proportional(15.0),
                            if selected {
                                Palette::ACCENT
                            } else {
                                Palette::TEXT_SECONDARY
                            },
                        );
                        p.text(
                            egui::pos2(r.left() + 36.0, r.top() + 8.0),
                            egui::Align2::LEFT_TOP,
                            &entry.title,
                            egui::FontId::proportional(12.5),
                            Palette::TEXT_PRIMARY,
                        );
                        p.text(
                            egui::pos2(r.left() + 36.0, r.top() + 23.0),
                            egui::Align2::LEFT_TOP,
                            &entry.subtitle,
                            egui::FontId::proportional(10.5),
                            Palette::TEXT_MUTED,
                        );
                        p.text(
                            egui::pos2(r.right() - 10.0, r.center().y),
                            egui::Align2::RIGHT_CENTER,
                            entry.category,
                            egui::FontId::proportional(10.5),
                            Palette::TEXT_MUTED,
                        );
                        if resp.clicked() {
                            execute_idx = Some(entry_idx);
                        }
                    }
                });
        });

    if let Some(idx) = execute_idx {
        let entry = entries.swap_remove(idx);
        match entry.exec {
            CmdExec::Action(act) => ui_state.queue(act),
            CmdExec::SpawnPrefab(prefab, label) => {
                let id = session.spawn_prefab_entity(prefab);
                ui_state.queue(UiAction::FocusEntity(id));
                ui_state.push_toast(
                    ToastKind::Info,
                    format!("已创建 {label}"),
                    format!("实体 #{id} 已置入镜头中心"),
                    None,
                );
            }
            CmdExec::SpawnLight => {
                let id = session.spawn_point_light();
                ui_state.queue(UiAction::FocusLight(id));
            }
            CmdExec::SetDebugView(view) => {
                session.world.settings.debug_view = view;
            }
            CmdExec::ToggleZenMode => ui_state.toggle_zen_mode(),
            CmdExec::ToggleBottomDock(tab) => ui_state.toggle_bottom_dock(tab),
            CmdExec::OpenNewProject => ui_state.show_new_project_modal = true,
            CmdExec::OpenAgentModal => ui_state.show_agent_modal = true,
            CmdExec::OpenExportModal => ui_state.show_export_modal = true,
        }
        close_palette = true;
    }

    if close_palette {
        ui_state.show_cmd_palette = false;
    }
}

fn draw_welcome_modal(
    ctx: &egui::Context,
    session: &StudioSession,
    ui_state: &mut UiState,
) {
    let mut open = ui_state.show_welcome;
    egui::Window::new("欢迎使用 PPPixel Studio")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
        .min_width(540.0)
        .max_width(540.0)
        .frame(
            Frame::new()
                .fill(Palette::BG_CARD)
                .stroke(Stroke::new(1.2_f32, Palette::BORDER_STRONG))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::same(18)),
        )
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(icons::CUBE_TRANSPARENT)
                        .color(Palette::ACCENT)
                        .size(28.0),
                );
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new("PPPixel Studio — AI 时代体素像素导演台")
                            .color(Palette::TEXT_PRIMARY)
                            .strong()
                            .size(16.0),
                    );
                    ui.label(
                        RichText::new(
                            "3D 高精度体素 · Compute Voxel GI 全局光 · OKLab 色板锁定 · 与 Coding Agent 毫秒热重载协同",
                        )
                        .color(Palette::TEXT_SECONDARY)
                        .size(11.5),
                    );
                });
            });

            ui.add_space(14.0);

            // 3 Action Cards
            ui.columns(3, |cols| {
                if welcome_action_card(
                    &mut cols[0],
                    icons::FOLDER_PLUS,
                    Palette::ACCENT,
                    "新建本地工程",
                    "在磁盘创建工程并开启 AI 实时热同步",
                ) {
                    ui_state.show_welcome = false;
                    ui_state.show_new_project_modal = true;
                }
                if welcome_action_card(
                    &mut cols[1],
                    icons::FOLDER_OPEN,
                    Palette::PLAY_GREEN,
                    "打开已有工程",
                    "打开包含 project.pppixel.json 的目录",
                ) {
                    ui_state.show_welcome = false;
                    ui_state.queue(UiAction::OpenProjectDialog);
                }
                if welcome_action_card(
                    &mut cols[2],
                    icons::SPARKLE,
                    Palette::AI_PURPLE,
                    "连接 AI Agent",
                    "让 Codex / Claude / Cursor 自动造物",
                ) {
                    ui_state.show_welcome = false;
                    ui_state.show_agent_modal = true;
                }
            });

            ui.add_space(12.0);
            ui.label(
                RichText::new("或直接切换内置可玩示例模板：")
                    .color(Palette::TEXT_SECONDARY)
                    .size(12.0),
            );
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                for (id, label) in [
                    ("arpg", "ARPG 冒险"),
                    ("tactics", "战棋棋盘"),
                    ("platformer", "横版平台"),
                    ("night_raid", "夜袭光影"),
                ] {
                    let active = session.scene_name == id;
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(label).color(if active {
                                    Palette::ACCENT
                                } else {
                                    Palette::TEXT_PRIMARY
                                }),
                            )
                            .fill(if active {
                                Palette::ACCENT_SOFT
                            } else {
                                Palette::BG_ELEVATED
                            })
                            .stroke(Stroke::new(
                                1.0_f32,
                                if active {
                                    Palette::ACCENT
                                } else {
                                    Palette::BORDER_SUBTLE
                                },
                            )),
                        )
                        .clicked()
                    {
                        ui_state.queue(UiAction::SwitchTemplate(id.to_string()));
                        ui_state.show_welcome = false;
                    }
                }
            });

            ui.add_space(12.0);
            ui.separator();
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("快速上手：左键选物 · 右键旋转视角 · 顶栏居中「▶ 试玩」· ⌘K 全能搜索")
                        .color(Palette::TEXT_MUTED)
                        .size(11.0),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("开始体验")
                                    .color(Palette::BG_CANVAS)
                                    .strong()
                                    .size(12.0),
                            )
                            .fill(Palette::ACCENT)
                            .corner_radius(CornerRadius::same(7)),
                        )
                        .clicked()
                    {
                        ui_state.show_welcome = false;
                    }
                });
            });
        });
    if !open {
        ui_state.show_welcome = false;
    }
}

fn welcome_action_card(
    ui: &mut egui::Ui,
    icon: &str,
    color: Color32,
    title: &str,
    desc: &str,
) -> bool {
    let resp = Frame::new()
        .fill(Palette::BG_ELEVATED)
        .stroke(Stroke::new(1.0_f32, Palette::BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::same(11))
        .show(ui, |ui| {
            ui.set_min_height(92.0);
            ui.vertical(|ui| {
                ui.label(RichText::new(icon).color(color).size(22.0));
                ui.add_space(4.0);
                ui.label(
                    RichText::new(title)
                        .color(Palette::TEXT_PRIMARY)
                        .strong()
                        .size(12.5),
                );
                ui.add_space(2.0);
                ui.label(RichText::new(desc).color(Palette::TEXT_MUTED).size(10.5));
            });
        })
        .response
        .interact(egui::Sense::click());
    if resp.hovered() {
        ui.painter().rect_stroke(
            resp.rect,
            CornerRadius::same(9),
            Stroke::new(1.2_f32, color),
            egui::StrokeKind::Inside,
        );
    }
    resp.clicked()
}

fn draw_new_project_modal(ctx: &egui::Context, ui_state: &mut UiState) {
    let mut open = ui_state.show_new_project_modal;
    egui::Window::new("新建 PPPixel 工程")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
        .min_width(400.0)
        .max_width(400.0)
        .show(ctx, |ui| {
            ui.label(
                RichText::new("创建完整的工程目录（包含 project.pppixel.json、style.dna.json、scenes/、assets/vox/、scripts/main.luau），自动开启热重载监听。")
                    .color(Palette::TEXT_SECONDARY)
                    .size(11.5),
            );
            ui.add_space(10.0);
            egui::Grid::new("new_proj_grid")
                .num_columns(2)
                .spacing([12.0, 8.0])
                .show(ui, |ui| {
                    ui.label("工程名称");
                    ui.text_edit_singleline(&mut ui_state.new_project_name);
                    ui.end_row();

                    ui.label("初始模板");
                    egui::ComboBox::from_id_salt("new_proj_tpl")
                        .selected_text(&ui_state.new_project_template)
                        .show_ui(ui, |ui| {
                            for (id, name) in [
                                ("arpg", "arpg (动作冒险)"),
                                ("tactics", "tactics (战棋棋盘)"),
                                ("platformer", "platformer (横版平台)"),
                                ("night_raid", "night_raid (夜间光影)"),
                            ] {
                                ui.selectable_value(
                                    &mut ui_state.new_project_template,
                                    id.to_string(),
                                    name,
                                );
                            }
                        });
                    ui.end_row();

                    ui.label("初始风格");
                    egui::ComboBox::from_id_salt("new_proj_style")
                        .selected_text(&ui_state.new_project_style)
                        .show_ui(ui, |ui| {
                            for (id, name) in [
                                ("cozy-pastel", "cozy-pastel (柔和手绘)"),
                                ("coastal-clockwork", "coastal-clockwork (海岸发条)"),
                                ("neon-noir", "neon-noir (赛博霓虹)"),
                                ("dungeon-ember", "dungeon-ember (地牢余烬)"),
                            ] {
                                ui.selectable_value(
                                    &mut ui_state.new_project_style,
                                    id.to_string(),
                                    name,
                                );
                            }
                        });
                    ui.end_row();
                });

            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(format!(
                                    "{} 选择目录并创建",
                                    icons::FOLDER_PLUS
                                ))
                                .color(Palette::BG_CANVAS)
                                .strong(),
                            )
                            .fill(Palette::ACCENT),
                        )
                        .clicked()
                    {
                        ui_state.queue(UiAction::NewProjectDialog {
                            name: ui_state.new_project_name.clone(),
                            template: ui_state.new_project_template.clone(),
                            style: ui_state.new_project_style.clone(),
                        });
                        ui_state.show_new_project_modal = false;
                    }
                    if ui.button("取消").clicked() {
                        ui_state.show_new_project_modal = false;
                    }
                });
            });
        });
    if !open {
        ui_state.show_new_project_modal = false;
    }
}

fn draw_agent_modal(
    ctx: &egui::Context,
    session: &StudioSession,
    ui_state: &mut UiState,
) {
    let mut open = ui_state.show_agent_modal;
    egui::Window::new("连接 AI Coding Agent 实时协同")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
        .min_width(520.0)
        .max_width(520.0)
        .show(ctx, |ui| {
            if session.is_template_session {
                Frame::new()
                    .fill(Palette::ACCENT_AMBER_SOFT)
                    .stroke(Stroke::new(1.0_f32, Palette::ACCENT_AMBER))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(icons::WARNING)
                                    .color(Palette::ACCENT_AMBER)
                                    .size(16.0),
                            );
                            ui.label(
                                RichText::new("当前正在预览内置内存模板，尚未绑定磁盘目录。新建或打开本地工程后即可开启毫秒级 AI 热重载！")
                                    .color(Palette::TEXT_PRIMARY)
                                    .size(11.5),
                            );
                        });
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if ui
                                .button(format!("{} 新建本地工程", icons::FOLDER_PLUS))
                                .clicked()
                            {
                                ui_state.show_agent_modal = false;
                                ui_state.show_new_project_modal = true;
                            }
                            if ui
                                .button(format!("{} 打开本地工程", icons::FOLDER_OPEN))
                                .clicked()
                            {
                                ui_state.show_agent_modal = false;
                                ui_state.queue(UiAction::OpenProjectDialog);
                            }
                        });
                    });
                ui.add_space(10.0);
            } else {
                let rev = session.manifest.as_ref().map(|m| m.revision).unwrap_or(0);
                Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(52, 211, 153, 22))
                    .stroke(Stroke::new(1.0_f32, Palette::PLAY_GREEN))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(format!(
                                "{} Live Sync 监听已就绪 (rev {rev}) — 自动热更新 .vox / style.dna.json / .scene.json / .luau / .wgsl",
                                icons::BROADCAST
                            ))
                            .color(Palette::PLAY_GREEN)
                            .strong()
                            .size(12.0),
                        );
                    });
                ui.add_space(10.0);
            }

            let proj_path = session.project_root.display().to_string();
            ui.label(
                RichText::new("工程目录")
                    .color(Palette::TEXT_SECONDARY)
                    .size(11.5),
            );
            Frame::new()
                .fill(Palette::BG_INPUT)
                .stroke(Stroke::new(1.0_f32, Palette::BORDER_SUBTLE))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(&proj_path)
                            .color(Palette::ACCENT)
                            .size(11.5)
                            .monospace(),
                    );
                });

            ui.add_space(10.0);
            ui.label(
                RichText::new("把下面这段提示词直接发给 Codex / Claude Code / Cursor，它修改资产时本窗口会自动弹出 Toast 并高亮变化：")
                    .color(Palette::TEXT_SECONDARY)
                    .size(11.5),
            );
            let agent_prompt = format!(
                "请使用 PPPixel CLI (`pppixel --project \"{proj_path}\"`) 协助我开发像素游戏。\n\
                 Studio 导演台已打开并开启 Live Sync 实时热重载：\n\
                 1. 先用 `pppixel --project \"{proj_path}\" style validate` 与 `scene validate` 检查工程。\n\
                 2. 使用 `vox build` 生成高精度 .vox 资产放入 assets/vox/，并用 `scene place` 摆入场景。\n\
                 3. 修改 scripts/main.luau 实现玩法逻辑，并用 `sim verify --frames 120` 验收。"
            );
            Frame::new()
                .fill(Palette::BG_INPUT)
                .stroke(Stroke::new(1.0_f32, Palette::BORDER_SUBTLE))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::same(8))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(&agent_prompt)
                            .color(Palette::TEXT_PRIMARY)
                            .size(11.0)
                            .monospace(),
                    );
                });

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(format!("{} 一键复制 AI 协同提示词", icons::COPY))
                                .color(Palette::BG_CANVAS)
                                .strong(),
                        )
                        .fill(Palette::AI_PURPLE),
                    )
                    .clicked()
                {
                    ui_state.queue(UiAction::CopyToClipboard {
                        text: agent_prompt,
                        toast_title: "已复制 AI Agent 协同提示词".to_string(),
                    });
                }

                let cli_cmd = format!(
                    "pppixel --project \"{proj_path}\" vox build --preset cottage --out assets/vox/cottage.vox"
                );
                if ui
                    .button(format!("{} 复制造物 CLI 示例", icons::TERMINAL_WINDOW))
                    .clicked()
                {
                    ui_state.queue(UiAction::CopyToClipboard {
                        text: cli_cmd,
                        toast_title: "已复制 CLI 示例命令".to_string(),
                    });
                }
            });
        });
    if !open {
        ui_state.show_agent_modal = false;
    }
}

fn draw_export_modal(
    ctx: &egui::Context,
    session: &StudioSession,
    ui_state: &mut UiState,
) {
    let mut open = ui_state.show_export_modal;
    egui::Window::new("导出与原生交付")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
        .min_width(470.0)
        .max_width(470.0)
        .show(ctx, |ui| {
            if session.is_template_session {
                ui.label(
                    RichText::new(format!(
                        "{} 提示：当前为内存模板，建议先新建或保存为本地工程后再导出完整资源。",
                        icons::INFO
                    ))
                    .color(Palette::ACCENT_AMBER)
                    .size(11.5),
                );
                ui.add_space(6.0);
            }

            // Card 1: PPPAK v2
            Frame::new()
                .fill(Palette::BG_ELEVATED)
                .stroke(Stroke::new(1.0_f32, Palette::BORDER_SUBTLE))
                .corner_radius(CornerRadius::same(9))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(icons::ARCHIVE).color(Palette::ACCENT).size(22.0));
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new("PPPAK v2 二进制资源归档")
                                    .color(Palette::TEXT_PRIMARY)
                                    .strong()
                                    .size(13.0),
                            );
                            ui.label(
                                RichText::new("将场景、Style DNA、.vox 资产与 Luau 脚本打包为单文件（带 CRC32 校验）")
                                    .color(Palette::TEXT_SECONDARY)
                                    .size(11.0),
                            );
                        });
                    });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui
                            .button(format!("{} 导出到 dist/game.pppak", icons::EXPORT))
                            .clicked()
                        {
                            ui_state.queue(UiAction::ExportPppak { choose_path: false });
                        }
                        if ui
                            .button(format!("{} 另存为…", icons::FOLDER_OPEN))
                            .clicked()
                        {
                            ui_state.queue(UiAction::ExportPppak { choose_path: true });
                        }
                    });
                });

            ui.add_space(8.0);

            // Card 2: Native Bundle
            Frame::new()
                .fill(Palette::BG_ELEVATED)
                .stroke(Stroke::new(1.0_f32, Palette::BORDER_SUBTLE))
                .corner_radius(CornerRadius::same(9))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(icons::ROCKET_LAUNCH)
                                .color(Palette::PLAY_GREEN)
                                .size(22.0),
                        );
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new("独立原生桌面游戏包 (Native Bundle)")
                                    .color(Palette::TEXT_PRIMARY)
                                    .strong()
                                    .size(13.0),
                            );
                            ui.label(
                                RichText::new("整合 ~10-15MB 独立 pppixel-player、game.pppak 与启动脚本，逐像素与导演台一致")
                                    .color(Palette::TEXT_SECONDARY)
                                    .size(11.0),
                            );
                        });
                    });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(format!("{} 一键导出原生包", icons::ROCKET_LAUNCH))
                                        .color(Palette::BG_CANVAS)
                                        .strong(),
                                )
                                .fill(Palette::PLAY_GREEN),
                            )
                            .clicked()
                        {
                            ui_state.queue(UiAction::ExportNative { choose_path: false });
                        }
                        if ui
                            .button(format!("{} 选择输出目录…", icons::FOLDER_OPEN))
                            .clicked()
                        {
                            ui_state.queue(UiAction::ExportNative { choose_path: true });
                        }
                    });
                });

            let export_info = ui_state
                .last_export_summary
                .clone()
                .zip(ui_state.last_export_path.clone());
            if let Some((summary, path)) = export_info {
                ui.add_space(10.0);
                Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(52, 211, 153, 22))
                    .stroke(Stroke::new(1.0_f32, Palette::PLAY_GREEN))
                    .corner_radius(CornerRadius::same(7))
                    .inner_margin(Margin::same(9))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(&summary)
                                .color(Palette::TEXT_PRIMARY)
                                .size(11.5),
                        );
                        ui.add_space(4.0);
                        if ui
                            .button(format!("{} 在文件管理器中打开", icons::ARROW_SQUARE_OUT))
                            .clicked()
                        {
                            ui_state.queue(UiAction::RevealInFileManager(path.clone()));
                        }
                    });
            }
        });
    if !open {
        ui_state.show_export_modal = false;
    }
}
