use std::time::Instant;

use egui::{Color32, CornerRadius, Frame, Margin, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use egui_phosphor::regular as icons;
use glam::Vec3;
use pppixel_core::DebugView;

use crate::session::{
    ray_closest_param_on_axis, ray_intersect_plane, GizmoAxis, GizmoTool, PlayState,
    StudioSession, ViewportRay,
};

use super::state::{ToastAction, ToastKind, UiAction, UiState};
use super::theme::Palette;
use super::widgets::{hud_pill_frame, pill_toggle};

#[allow(clippy::too_many_arguments)]
pub fn draw_viewport(
    ctx: &egui::Context,
    session: &mut StudioSession,
    ui_state: &mut UiState,
    desired_vp_size: &mut [u32; 2],
    vp_tex_id: egui::TextureId,
    _prev_vp_w: u32,
    _prev_vp_h: u32,
) {
    let central_frame = Frame::NONE.fill(Palette::BG_CANVAS);

    egui::CentralPanel::default()
        .frame(central_frame)
        .show(ctx, |ui| {
            let avail = ui.available_size();
            let ppp = ctx.pixels_per_point();
            let target_w = (avail.x.max(160.0) * ppp).round() as u32;
            let target_h = (avail.y.max(120.0) * ppp).round() as u32;
            let vp_w = target_w.clamp(160, 3840);
            let vp_h = target_h.clamp(120, 2160);
            *desired_vp_size = [vp_w, vp_h];

            let (rect, response) = ui.allocate_exact_size(avail, Sense::click_and_drag());
            let painter = ui.painter_at(rect);

            // 1. Render 3D PixelRenderer offscreen texture edge-to-edge
            painter.image(
                vp_tex_id,
                rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );

            // 2. Camera navigation (Right-drag orbit, Middle-drag pan, Scroll zoom)
            if response.hovered() {
                let scroll_y = ctx.input(|i| i.raw_scroll_delta.y);
                if scroll_y.abs() > 0.1 {
                    ui_state.camera_anim = None;
                    session.world.camera.zoom =
                        (session.world.camera.zoom * (1.0 + scroll_y * 0.0015)).clamp(0.35, 3.5);
                }
            }
            if response.dragged_by(egui::PointerButton::Secondary)
                && ui_state.active_gizmo_axis.is_none()
                && !ui_state.gizmo_drag_canceled
            {
                ui_state.camera_anim = None;
                let d = response.drag_delta();
                session.world.camera.yaw_deg =
                    (session.world.camera.yaw_deg - d.x * 0.45).rem_euclid(360.0);
                session.world.camera.elevation_deg =
                    (session.world.camera.elevation_deg + d.y * 0.35).clamp(12.0, 86.0);
            }
            if !ctx.input(|i| i.pointer.secondary_down()) && ui_state.active_gizmo_axis.is_none() {
                ui_state.gizmo_drag_canceled = false;
            }
            if response.dragged_by(egui::PointerButton::Middle) {
                ui_state.camera_anim = None;
                let d = response.drag_delta();
                let target_world = [
                    session.world.camera.target[0],
                    0.6,
                    session.world.camera.target[1],
                ];
                if let Some(delta_xz) =
                    solve_screen_delta_on_xz(session, rect, vp_w, vp_h, target_world, d)
                {
                    session.world.camera.target[0] -= delta_xz[0];
                    session.world.camera.target[1] -= delta_xz[1];
                }
            }

            // 3. Draw AI Hot-Reload / Spawn highlight pulses over updated entities
            draw_entity_highlight_pulses(&painter, rect, session, vp_w, vp_h);

            // 4. Editing mode: selection reticles, lights indicators, enhanced 3D Gizmo, click-picking
            if session.play_state == PlayState::Editing {
                draw_light_markers(&painter, rect, session, vp_w, vp_h);

                let mut gizmo_consumed = false;
                if let Some(eid) = session.world.selected_entity {
                    if session.world.entities.iter().any(|e| e.id == eid) {
                        gizmo_consumed = draw_and_handle_gizmo(
                            ctx,
                            &painter,
                            rect,
                            &response,
                            session,
                            ui_state,
                            GizmoTarget::Entity(eid),
                            vp_w,
                            vp_h,
                        );
                    }
                } else if let Some(lid) = session.world.selected_light {
                    if session.world.lights.iter().any(|l| l.id == lid) {
                        gizmo_consumed = draw_and_handle_gizmo(
                            ctx,
                            &painter,
                            rect,
                            &response,
                            session,
                            ui_state,
                            GizmoTarget::Light(lid),
                            vp_w,
                            vp_h,
                        );
                    } else {
                        ui_state.hovered_gizmo_axis = None;
                    }
                } else {
                    ui_state.hovered_gizmo_axis = None;
                }

                if !gizmo_consumed && response.clicked_by(egui::PointerButton::Primary) {
                    if let Some(pos) = response.interact_pointer_pos() {
                        let u = (pos.x - rect.left()) / rect.width().max(1.0);
                        let v = (pos.y - rect.top()) / rect.height().max(1.0);
                        let ray_hits = session.pick_entities_along_ray(u, v, vp_w, vp_h);
                        let repeated_click = ui_state
                            .last_pick_screen_pos
                            .is_some_and(|prev| prev.distance(pos) < 6.0);
                        ui_state.last_pick_screen_pos = Some(pos);

                        if !ray_hits.is_empty() {
                            let chosen = if repeated_click {
                                if let Some(cur) = session.world.selected_entity {
                                    if let Some(idx) = ray_hits.iter().position(|&id| id == cur) {
                                        ray_hits[(idx + 1) % ray_hits.len()]
                                    } else {
                                        ray_hits[0]
                                    }
                                } else {
                                    ray_hits[0]
                                }
                            } else {
                                ray_hits[0]
                            };
                            session.world.selected_entity = Some(chosen);
                            session.world.selected_light = None;
                        } else if let Some(picked_light) = pick_light_at_uv(session, u, v, vp_w, vp_h)
                        {
                            session.world.selected_light = Some(picked_light);
                            session.world.selected_entity = None;
                        } else if let Some(picked_ent) = session.pick_entity_at_uv(u, v, vp_w, vp_h)
                        {
                            session.world.selected_entity = Some(picked_ent);
                            session.world.selected_light = None;
                        } else {
                            session.world.selected_entity = None;
                            session.world.selected_light = None;
                        }
                    }
                }
            } else {
                // Play mode visual perimeter glow
                painter.rect_stroke(
                    rect.shrink(1.5),
                    CornerRadius::ZERO,
                    Stroke::new(3.0_f32, Palette::PLAY_GREEN),
                    egui::StrokeKind::Inside,
                );
                painter.rect_stroke(
                    rect.shrink(4.5),
                    CornerRadius::ZERO,
                    Stroke::new(
                        1.0_f32,
                        Color32::from_rgba_unmultiplied(52, 211, 153, 70),
                    ),
                    egui::StrokeKind::Inside,
                );
            }

            // 5. Floating Viewport HUD Overlays (UE5 / Blender style)
            draw_top_left_hud(ctx, rect, session, ui_state);
            draw_top_right_hud(ctx, rect, session, ui_state);
            draw_view_axis_ball(ctx, rect, session, ui_state);
            if session.play_state != PlayState::Editing {
                draw_play_mode_banner(ctx, rect, session);
            }
            draw_toast_stack(ctx, rect, ui_state);
        });
}

fn draw_top_left_hud(
    ctx: &egui::Context,
    vp_rect: Rect,
    session: &mut StudioSession,
    ui_state: &mut UiState,
) {
    egui::Area::new(egui::Id::new("vp_hud_top_left"))
        .order(egui::Order::Foreground)
        .fixed_pos(vp_rect.left_top() + Vec2::new(12.0, 12.0))
        .show(ctx, |ui| {
            hud_pill_frame().show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    if pill_toggle(
                        ui,
                        ui_state.left_panel_open,
                        icons::SIDEBAR_SIMPLE,
                        "",
                        "展开 / 折叠左侧场景层级面板",
                    )
                    .clicked()
                    {
                        ui_state.left_panel_open = !ui_state.left_panel_open;
                        ui_state.save_layout_prefs();
                    }

                    if session.play_state == PlayState::Editing {
                        ui.separator();
                        if pill_toggle(
                            ui,
                            session.gizmo_tool == GizmoTool::Translate,
                            icons::ARROWS_OUT_CARDINAL,
                            "移动",
                            "平移工具 (W) — 拖动红/绿/蓝轴或中心方框",
                        )
                        .clicked()
                        {
                            session.gizmo_tool = GizmoTool::Translate;
                        }
                        if pill_toggle(
                            ui,
                            session.gizmo_tool == GizmoTool::RotateY,
                            icons::ARROWS_CLOCKWISE,
                            "旋转",
                            "Y 轴旋转工具 (E) — 左右拖动旋转物体",
                        )
                        .clicked()
                        {
                            session.gizmo_tool = GizmoTool::RotateY;
                        }
                        if pill_toggle(
                            ui,
                            session.gizmo_tool == GizmoTool::Scale,
                            icons::ARROWS_OUT,
                            "缩放",
                            "等比缩放工具 (R)",
                        )
                        .clicked()
                        {
                            session.gizmo_tool = GizmoTool::Scale;
                        }
                        ui.separator();
                        if pill_toggle(
                            ui,
                            session.gizmo_snap,
                            icons::MAGNET,
                            "吸附",
                            "网格与角度吸附（0.25m / 15°）",
                        )
                        .clicked()
                        {
                            session.gizmo_snap = !session.gizmo_snap;
                        }
                        if pill_toggle(
                            ui,
                            session.gizmo_local_space,
                            icons::COMPASS,
                            if session.gizmo_local_space { "局部" } else { "世界" },
                            "切换局部 / 世界坐标系 (T) — 局部坐标沿物体旋转后的自身朝向移动",
                        )
                        .clicked()
                        {
                            session.gizmo_local_space = !session.gizmo_local_space;
                        }
                    }
                });
            });
        });
}

fn draw_top_right_hud(
    ctx: &egui::Context,
    vp_rect: Rect,
    session: &mut StudioSession,
    ui_state: &mut UiState,
) {
    egui::Area::new(egui::Id::new("vp_hud_top_right"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::RIGHT_TOP, Vec2::new(vp_rect.right() - ctx.screen_rect().right() - 12.0, vp_rect.top() - ctx.screen_rect().top() + 12.0))
        .show(ctx, |ui| {
            hud_pill_frame().show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    for (mode, label, tip) in [
                        (DebugView::Lit, "实景", "完整 6-Pass 像素渲染与 Voxel GI"),
                        (DebugView::Normals, "法线", "查看 2× G-Buffer 表面法线朝向"),
                        (DebugView::Depth, "深度", "查看场景深度缓冲"),
                        (DebugView::Albedo, "固有色", "查看去光照后的原始语义色板"),
                        (DebugView::Wetness, "湿度", "查看地表水渍与雨雪湿润场"),
                    ] {
                        if pill_toggle(
                            ui,
                            session.world.settings.debug_view == mode,
                            "",
                            label,
                            tip,
                        )
                        .clicked()
                        {
                            session.world.settings.debug_view = mode;
                        }
                    }
                    ui.separator();
                    if pill_toggle(
                        ui,
                        session.world.style.voxel_gi.enabled,
                        icons::SUN,
                        "GI",
                        "实时 Compute Shader 体素全局光照（软阴影 + 自发光溢色）",
                    )
                    .clicked()
                    {
                        session.push_undo("Toggle Voxel GI");
                        session.world.style.voxel_gi.enabled = !session.world.style.voxel_gi.enabled;
                        session.dirty = true;
                    }
                    if pill_toggle(
                        ui,
                        false,
                        icons::CROSSHAIR,
                        "",
                        "复位默认视角 / 按 F 聚焦选中对象",
                    )
                    .clicked()
                    {
                        ui_state.queue(UiAction::ResetCamera);
                    }
                    if pill_toggle(
                        ui,
                        ui_state.right_panel_open,
                        icons::SLIDERS_HORIZONTAL,
                        "",
                        "展开 / 折叠右侧属性与 Style DNA 面板",
                    )
                    .clicked()
                    {
                        ui_state.right_panel_open = !ui_state.right_panel_open;
                        ui_state.save_layout_prefs();
                    }
                });
            });
        });
}

/// Blender-inspired interactive 3D Axis Orientation Ball in the upper-right viewport corner.
fn draw_view_axis_ball(
    ctx: &egui::Context,
    vp_rect: Rect,
    session: &StudioSession,
    ui_state: &mut UiState,
) {
    if vp_rect.width() < 360.0 || vp_rect.height() < 240.0 {
        return;
    }
    let ball_size = 78.0;
    let pos = Pos2::new(vp_rect.right() - ball_size - 14.0, vp_rect.top() + 58.0);

    egui::Area::new(egui::Id::new("vp_axis_ball"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            let (rect, response) =
                ui.allocate_exact_size(Vec2::splat(ball_size), Sense::click());
            let center = rect.center();
            let radius = 27.0;
            let painter = ui.painter();

            painter.circle_filled(
                center,
                radius + 9.0,
                Color32::from_rgba_unmultiplied(15, 18, 25, 175),
            );
            painter.circle_stroke(
                center,
                radius + 9.0,
                Stroke::new(1.0_f32, Palette::BORDER_SUBTLE),
            );

            let yaw = session.world.camera.yaw_deg.to_radians();
            let elev = session.world.camera.elevation_deg.to_radians();
            let right = Vec3::new(yaw.cos(), 0.0, -yaw.sin());
            let forward = Vec3::new(
                -yaw.sin() * elev.cos(),
                -elev.sin(),
                -yaw.cos() * elev.cos(),
            );
            let up = right.cross(forward).normalize();

            struct AxisNode {
                label: &'static str,
                color: Color32,
                positive: bool,
                screen: Pos2,
                depth: f32,
                preset_yaw: f32,
                preset_elev: f32,
                tip: &'static str,
            }

            let defs = [
                ("X", Palette::AXIS_X, true, Vec3::X, 90.0, 28.0, "切换到 +X 侧视"),
                ("-X", Palette::AXIS_X, false, -Vec3::X, 270.0, 28.0, "切换到 -X 侧视"),
                ("Y", Palette::AXIS_Y, true, Vec3::Y, session.world.camera.yaw_deg, 84.0, "切换到顶视 (Top)"),
                ("Z", Palette::AXIS_Z, true, Vec3::Z, 0.0, 28.0, "切换到正视 (+Z)"),
                ("-Z", Palette::AXIS_Z, false, -Vec3::Z, 180.0, 28.0, "切换到背视 (-Z)"),
            ];

            let mut nodes: Vec<AxisNode> = defs
                .into_iter()
                .map(|(label, color, positive, dir, pyaw, pelev, tip)| {
                    let sx = dir.dot(right);
                    let sy = -dir.dot(up);
                    let depth = dir.dot(forward);
                    AxisNode {
                        label,
                        color,
                        positive,
                        screen: Pos2::new(center.x + sx * radius, center.y + sy * radius),
                        depth,
                        preset_yaw: pyaw,
                        preset_elev: pelev,
                        tip,
                    }
                })
                .collect();
            nodes.sort_by(|a, b| b.depth.total_cmp(&a.depth));

            let hover_pos = response.hover_pos();
            let mut hovered_tip: Option<&'static str> = None;
            let mut clicked_preset: Option<(f32, f32)> = None;

            for node in &nodes {
                let r = if node.positive { 8.5 } else { 5.5 };
                let is_hov = hover_pos.is_some_and(|p| p.distance(node.screen) <= r + 4.0);
                if is_hov {
                    hovered_tip = Some(node.tip);
                    if response.clicked() {
                        clicked_preset = Some((node.preset_yaw, node.preset_elev));
                    }
                }
                if node.positive {
                    painter.line_segment(
                        [center, node.screen],
                        Stroke::new(1.8_f32, node.color.linear_multiply(0.85)),
                    );
                    painter.circle_filled(
                        node.screen,
                        if is_hov { r + 1.5 } else { r },
                        node.color,
                    );
                    painter.text(
                        node.screen,
                        egui::Align2::CENTER_CENTER,
                        node.label,
                        egui::FontId::proportional(9.5),
                        Color32::from_rgb(12, 15, 20),
                    );
                } else {
                    let fill = Color32::from_rgba_unmultiplied(
                        node.color.r(),
                        node.color.g(),
                        node.color.b(),
                        if is_hov { 210 } else { 110 },
                    );
                    painter.circle_filled(node.screen, if is_hov { r + 1.5 } else { r }, fill);
                    painter.circle_stroke(node.screen, r, Stroke::new(1.0_f32, node.color));
                }
            }

            if let Some((pyaw, pelev)) = clicked_preset {
                ui_state.queue(UiAction::SetCameraPreset {
                    yaw: pyaw,
                    elev: pelev,
                });
            } else if response.clicked() {
                ui_state.queue(UiAction::SetCameraPreset {
                    yaw: 45.0,
                    elev: 46.0,
                });
            }

            response.on_hover_text(
                hovered_tip.unwrap_or("3D 方位球 — 点击轴点快速切换视角，点击空白切等距 45°"),
            );
        });
}

fn draw_play_mode_banner(ctx: &egui::Context, vp_rect: Rect, session: &StudioSession) {
    let text = if session.play_state == PlayState::Paused {
        format!(
            "{} 试玩已暂停 · 可单步调试或按 Esc 无损回滚",
            icons::PAUSE_CIRCLE
        )
    } else {
        format!(
            "{} 试玩沙箱运行中 · WASD 移动 · Space 交互 · 停止后自动无损回滚",
            icons::GAME_CONTROLLER
        )
    };

    egui::Area::new(egui::Id::new("vp_play_banner"))
        .order(egui::Order::Foreground)
        .fixed_pos(Pos2::new(vp_rect.center().x - 210.0, vp_rect.top() + 14.0))
        .show(ctx, |ui| {
            ui.allocate_ui_with_layout(
                Vec2::new(420.0, 28.0),
                egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
                |ui| {
                    Frame::new()
                        .fill(Color32::from_rgba_unmultiplied(16, 52, 40, 228))
                        .stroke(Stroke::new(1.0_f32, Palette::PLAY_GREEN))
                        .corner_radius(CornerRadius::same(14))
                        .inner_margin(Margin::symmetric(12, 4))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(text)
                                    .color(Palette::PLAY_GREEN)
                                    .size(11.5)
                                    .strong(),
                            );
                        });
                },
            );
        });
}

fn draw_toast_stack(ctx: &egui::Context, vp_rect: Rect, ui_state: &mut UiState) {
    if ui_state.toasts.is_empty() {
        return;
    }
    let width = 310.0;
    let mut y_bottom = vp_rect.bottom() - 14.0;
    let mut dismiss_ids: Vec<u64> = Vec::new();
    let mut trigger_actions: Vec<UiAction> = Vec::new();
    let now = Instant::now();

    for toast in ui_state.toasts.iter().rev() {
        let age = now.duration_since(toast.created_at).as_secs_f32();
        let progress = (1.0 - age / toast.duration_secs).clamp(0.0, 1.0);
        let (accent, icon) = match toast.kind {
            ToastKind::HotReload => (Palette::AI_PURPLE, icons::LIGHTNING),
            ToastKind::Success => (Palette::PLAY_GREEN, icons::CHECK_CIRCLE),
            ToastKind::Warning => (Palette::ACCENT_AMBER, icons::WARNING),
            ToastKind::Error => (Palette::DANGER_RED, icons::X_CIRCLE),
            ToastKind::Info => (Palette::ACCENT, icons::INFO),
        };

        let card_h = if toast.detail.is_empty() { 48.0 } else { 64.0 };
        y_bottom -= card_h;
        let pos = Pos2::new((vp_rect.right() - width - 14.0).max(vp_rect.left() + 10.0), y_bottom);

        egui::Area::new(egui::Id::new(("vp_toast", toast.id)))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                let resp = Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(18, 22, 31, 240))
                    .stroke(Stroke::new(1.0_f32, accent))
                    .corner_radius(CornerRadius::same(9))
                    .inner_margin(Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.set_width(width - 20.0);
                        ui.set_min_width(width - 20.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(icon).color(accent).size(15.0));
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(&toast.title)
                                            .color(Palette::TEXT_PRIMARY)
                                            .strong()
                                            .size(12.0),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new(icons::X)
                                                            .color(Palette::TEXT_MUTED)
                                                            .size(11.0),
                                                    )
                                                    .fill(Color32::TRANSPARENT)
                                                    .stroke(Stroke::NONE),
                                                )
                                                .clicked()
                                            {
                                                dismiss_ids.push(toast.id);
                                            }
                                            if let (Some(lbl), Some(act)) =
                                                (&toast.action_label, &toast.action)
                                            {
                                                if ui
                                                    .add(
                                                        egui::Button::new(
                                                            RichText::new(lbl)
                                                                .color(accent)
                                                                .size(11.0),
                                                        )
                                                        .fill(Color32::from_rgba_unmultiplied(
                                                            accent.r(),
                                                            accent.g(),
                                                            accent.b(),
                                                            30,
                                                        ))
                                                        .stroke(Stroke::NONE)
                                                        .corner_radius(CornerRadius::same(5)),
                                                    )
                                                    .clicked()
                                                {
                                                    match act {
                                                        ToastAction::FocusEntity(eid) => {
                                                            trigger_actions.push(
                                                                UiAction::FocusEntity(*eid),
                                                            );
                                                        }
                                                        ToastAction::RevealPath(p) => {
                                                            trigger_actions.push(
                                                                UiAction::RevealInFileManager(
                                                                    p.clone(),
                                                                ),
                                                            );
                                                        }
                                                    }
                                                    dismiss_ids.push(toast.id);
                                                }
                                            }
                                        },
                                    );
                                });
                                if !toast.detail.is_empty() {
                                    ui.label(
                                        RichText::new(&toast.detail)
                                            .color(Palette::TEXT_SECONDARY)
                                            .size(11.0),
                                    );
                                }
                            });
                        });
                    })
                    .response;

                // Progress decay bar along bottom edge
                let bar_rect = Rect::from_min_max(
                    Pos2::new(resp.rect.left() + 8.0, resp.rect.bottom() - 2.5),
                    Pos2::new(
                        resp.rect.left() + 8.0 + (resp.rect.width() - 16.0) * progress,
                        resp.rect.bottom() - 0.5,
                    ),
                );
                ui.painter().rect_filled(bar_rect, 1.0, accent);
            });

        y_bottom -= 8.0;
    }

    if !dismiss_ids.is_empty() {
        ui_state.toasts.retain(|t| !dismiss_ids.contains(&t.id));
    }
    for act in trigger_actions {
        ui_state.queue(act);
    }
}

fn draw_entity_highlight_pulses(
    painter: &egui::Painter,
    rect: Rect,
    session: &StudioSession,
    vp_w: u32,
    vp_h: u32,
) {
    let now = Instant::now();
    for &(eid, started) in &session.highlighted_entities {
        let age = now.duration_since(started).as_secs_f32();
        if age >= 2.4 {
            continue;
        }
        let Some(wpos) = session.entity_world_pos(eid) else {
            continue;
        };
        let Some([u, v]) =
            session.project_world_to_uv([wpos[0], wpos[1] + 0.5, wpos[2]], vp_w, vp_h)
        else {
            continue;
        };
        let center = Pos2::new(rect.left() + u * rect.width(), rect.top() + v * rect.height());
        let fade = (1.0 - age / 2.4).clamp(0.0, 1.0);
        let pulse = (age * 6.0).sin() * 0.5 + 0.5;
        let r = 24.0 + (1.0 - fade) * 18.0;
        let alpha = (fade * (120.0 + pulse * 100.0)) as u8;
        let col = Color32::from_rgba_unmultiplied(167, 139, 250, alpha);
        painter.circle_stroke(center, r, Stroke::new(2.2_f32, col));
        painter.circle_stroke(
            center,
            r * 0.72,
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(76, 194, 255, alpha)),
        );
    }
}

fn draw_light_markers(
    painter: &egui::Painter,
    rect: Rect,
    session: &StudioSession,
    vp_w: u32,
    vp_h: u32,
) {
    for light in &session.world.lights {
        let Some([u, v]) = session.project_world_to_uv(light.pos, vp_w, vp_h) else {
            continue;
        };
        let p = Pos2::new(rect.left() + u * rect.width(), rect.top() + v * rect.height());
        if !rect.contains(p) {
            continue;
        }
        let selected = session.world.selected_light == Some(light.id);
        let c = Color32::from_rgb(
            (light.color[0].clamp(0.0, 1.0) * 255.0) as u8,
            (light.color[1].clamp(0.0, 1.0) * 255.0) as u8,
            (light.color[2].clamp(0.0, 1.0) * 255.0) as u8,
        );
        painter.circle_filled(
            p,
            if selected { 13.0 } else { 9.0 },
            Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 44),
        );
        painter.circle_filled(p, 4.5, c);
        painter.circle_stroke(
            p,
            if selected { 8.5 } else { 6.5 },
            Stroke::new(if selected { 1.8_f32 } else { 1.0_f32 }, c),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_selection_brackets(
    painter: &egui::Painter,
    rect: Rect,
    session: &StudioSession,
    world_pos: [f32; 3],
    world_aabb: Option<(Vec3, Vec3)>,
    label: &str,
    color: Color32,
    vp_w: u32,
    vp_h: u32,
) {
    let box_rect = if let Some((wmin, wmax)) = world_aabb {
        let mut smin = Pos2::new(f32::INFINITY, f32::INFINITY);
        let mut smax = Pos2::new(f32::NEG_INFINITY, f32::NEG_INFINITY);
        let mut projected_any = false;
        for ix in 0..2 {
            for iy in 0..2 {
                for iz in 0..2 {
                    let wp = [
                        if ix == 0 { wmin.x } else { wmax.x },
                        if iy == 0 { wmin.y } else { wmax.y },
                        if iz == 0 { wmin.z } else { wmax.z },
                    ];
                    if let Some(sp) = project_world_to_screen(session, rect, vp_w, vp_h, wp) {
                        smin.x = smin.x.min(sp.x);
                        smin.y = smin.y.min(sp.y);
                        smax.x = smax.x.max(sp.x);
                        smax.y = smax.y.max(sp.y);
                        projected_any = true;
                    }
                }
            }
        }
        if !projected_any {
            return;
        }
        let raw = Rect::from_min_max(smin, smax).expand(4.0);
        let min_size = Vec2::splat(34.0);
        Rect::from_center_size(raw.center(), raw.size().max(min_size))
    } else {
        let Some(center) = project_world_to_screen(session, rect, vp_w, vp_h, world_pos) else {
            return;
        };
        Rect::from_center_size(center, Vec2::splat(44.0))
    };

    let center = box_rect.center();
    let arm = (box_rect.width().min(box_rect.height()) * 0.22).clamp(7.0, 14.0);
    let stroke = Stroke::new(1.6_f32, Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 190));

    // 4 crisp corner brackets
    for (corner, dx, dy) in [
        (box_rect.left_top(), arm, arm),
        (box_rect.right_top(), -arm, arm),
        (box_rect.left_bottom(), arm, -arm),
        (box_rect.right_bottom(), -arm, -arm),
    ] {
        painter.line_segment([corner, corner + Vec2::new(dx, 0.0)], stroke);
        painter.line_segment([corner, corner + Vec2::new(0.0, dy)], stroke);
    }

    // Small floating name tag above selection
    let tag_pos = Pos2::new(center.x, box_rect.top() - 12.0);
    let galley = painter.layout_no_wrap(
        label.to_string(),
        egui::FontId::proportional(10.5),
        Palette::TEXT_PRIMARY,
    );
    let tag_bg = Rect::from_center_size(tag_pos, galley.size() + Vec2::new(10.0, 4.0));
    painter.rect_filled(tag_bg, CornerRadius::same(4), Palette::BG_HUD);
    painter.rect_stroke(
        tag_bg,
        CornerRadius::same(4),
        Stroke::new(1.0_f32, color.linear_multiply(0.7)),
        egui::StrokeKind::Inside,
    );
    painter.galley(tag_bg.min + Vec2::new(5.0, 2.0), galley, Palette::TEXT_PRIMARY);
}

fn pick_light_at_uv(
    session: &StudioSession,
    u: f32,
    v: f32,
    vp_w: u32,
    vp_h: u32,
) -> Option<u32> {
    let mut best: Option<(u32, f32)> = None;
    for light in &session.world.lights {
        if let Some([lu, lv]) = session.project_world_to_uv(light.pos, vp_w, vp_h) {
            let d = ((lu - u).powi(2) + (lv - v).powi(2)).sqrt();
            if d < 0.035 && best.is_none_or(|(_, bd)| d < bd) {
                best = Some((light.id, d));
            }
        }
    }
    best.map(|(id, _)| id)
}

fn project_world_to_screen(
    session: &StudioSession,
    rect: Rect,
    vp_w: u32,
    vp_h: u32,
    world_pos: [f32; 3],
) -> Option<Pos2> {
    let [u, v] = session.project_world_to_uv(world_pos, vp_w, vp_h)?;
    Some(Pos2::new(
        rect.left() + u * rect.width(),
        rect.top() + v * rect.height(),
    ))
}

fn screen_pos_to_ray(
    session: &StudioSession,
    rect: Rect,
    vp_w: u32,
    vp_h: u32,
    pos: Pos2,
) -> Option<ViewportRay> {
    let u = (pos.x - rect.left()) / rect.width().max(1.0);
    let v = (pos.y - rect.top()) / rect.height().max(1.0);
    session.screen_uv_to_ray(u, v, vp_w, vp_h)
}

/// Computes a world-space Gizmo axis length that maintains a constant, comfortable screen size
/// across all camera zoom levels and viewport heights (ported from Godot's `update_transform_gizmo_view`).
pub(crate) fn compute_constant_screen_axis_len(
    session: &StudioSession,
    rect: Rect,
    vp_w: u32,
    vp_h: u32,
    anchor: [f32; 3],
) -> f32 {
    let yaw = session.world.camera.yaw_deg.to_radians();
    let cam_right = Vec3::new(yaw.cos(), 0.0, -yaw.sin());
    let Some(p0) = project_world_to_screen(session, rect, vp_w, vp_h, anchor) else {
        return 1.25;
    };
    let Some(p1) = project_world_to_screen(
        session,
        rect,
        vp_w,
        vp_h,
        [
            anchor[0] + cam_right.x,
            anchor[1] + cam_right.y,
            anchor[2] + cam_right.z,
        ],
    ) else {
        return 1.25;
    };
    let px_per_unit = (p1 - p0).length().max(1e-3);
    let vp_factor = (rect.height().min(480.0) / 480.0).clamp(0.65, 1.0);
    let target_px = 70.0 * vp_factor;
    (target_px / px_per_unit).clamp(0.25, 14.0)
}

/// Intersects a viewport ray against the active Gizmo axis line or plane in 3D space.
fn ray_drag_point_for_axis(
    ray: ViewportRay,
    anchor: Vec3,
    basis: [Vec3; 3],
    axis: GizmoAxis,
) -> Option<Vec3> {
    match axis {
        GizmoAxis::X => {
            let s = ray_closest_param_on_axis(ray, anchor, basis[0])?;
            Some(anchor + basis[0] * s)
        }
        GizmoAxis::Y => {
            let s = ray_closest_param_on_axis(ray, anchor, basis[1])?;
            Some(anchor + basis[1] * s)
        }
        GizmoAxis::Z => {
            let s = ray_closest_param_on_axis(ray, anchor, basis[2])?;
            Some(anchor + basis[2] * s)
        }
        GizmoAxis::XY => ray_intersect_plane(ray, anchor, basis[2]),
        GizmoAxis::XZ => ray_intersect_plane(ray, anchor, basis[1]),
        GizmoAxis::YZ => ray_intersect_plane(ray, anchor, basis[0]),
    }
}

#[derive(Clone, Copy)]
enum GizmoTarget {
    Entity(u32),
    Light(u32),
}

struct PlaneHandle {
    axis: GizmoAxis,
    quad: [Pos2; 4],
    color: Color32,
}

fn build_plane_handles(
    session: &StudioSession,
    rect: Rect,
    vp_w: u32,
    vp_h: u32,
    anchor: Vec3,
    basis: [Vec3; 3],
    axis_len: f32,
    to_cam: Vec3,
) -> Vec<PlaneHandle> {
    let s0 = if basis[0].dot(to_cam) < -0.05 { -1.0 } else { 1.0 };
    let s1 = if basis[1].dot(to_cam) < -0.05 { -1.0 } else { 1.0 };
    let s2 = if basis[2].dot(to_cam) < -0.05 { -1.0 } else { 1.0 };

    let inner = axis_len * 0.24;
    let outer = axis_len * 0.48;
    let defs = [
        (GizmoAxis::XY, basis[0] * s0, basis[1] * s1, basis[2], Palette::AXIS_Z),
        (GizmoAxis::XZ, basis[0] * s0, basis[2] * s2, basis[1], Palette::AXIS_Y),
        (GizmoAxis::YZ, basis[1] * s1, basis[2] * s2, basis[0], Palette::AXIS_X),
    ];

    let mut out = Vec::with_capacity(3);
    for (axis, va, vb, normal, color) in defs {
        if normal.dot(to_cam).abs() < 0.14 {
            continue;
        }
        let p00 = anchor + va * inner + vb * inner;
        let p10 = anchor + va * outer + vb * inner;
        let p11 = anchor + va * outer + vb * outer;
        let p01 = anchor + va * inner + vb * outer;
        if let (Some(q0), Some(q1), Some(q2), Some(q3)) = (
            project_world_to_screen(session, rect, vp_w, vp_h, p00.to_array()),
            project_world_to_screen(session, rect, vp_w, vp_h, p10.to_array()),
            project_world_to_screen(session, rect, vp_w, vp_h, p11.to_array()),
            project_world_to_screen(session, rect, vp_w, vp_h, p01.to_array()),
        ) {
            out.push(PlaneHandle {
                axis,
                quad: [q0, q1, q2, q3],
                color,
            });
        }
    }
    out
}

fn point_in_quad(p: Pos2, q: [Pos2; 4]) -> bool {
    let mut pos_sign = 0;
    let mut neg_sign = 0;
    for i in 0..4 {
        let a = q[i];
        let b = q[(i + 1) % 4];
        let cross = (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x);
        if cross > 0.0 {
            pos_sign += 1;
        } else if cross < 0.0 {
            neg_sign += 1;
        }
    }
    pos_sign == 0 || neg_sign == 0
}

/// Exactly inverts a screen-space pixel drag `delta` onto the horizontal XZ plane at `anchor`.
/// Because the camera projection is orthographic, solving the 2x2 basis system `(vx, vz)`
/// matches `PixelRenderer`'s virtual resolution and integer present fit with zero drift.
pub(crate) fn solve_screen_delta_on_xz(
    session: &StudioSession,
    rect: Rect,
    vp_w: u32,
    vp_h: u32,
    anchor: [f32; 3],
    delta: Vec2,
) -> Option<[f32; 2]> {
    let origin = project_world_to_screen(session, rect, vp_w, vp_h, anchor)?;
    let x_end = project_world_to_screen(
        session,
        rect,
        vp_w,
        vp_h,
        [anchor[0] + 1.0, anchor[1], anchor[2]],
    )?;
    let z_end = project_world_to_screen(
        session,
        rect,
        vp_w,
        vp_h,
        [anchor[0], anchor[1], anchor[2] + 1.0],
    )?;
    let vx = x_end - origin;
    let vz = z_end - origin;
    let det = vx.x * vz.y - vx.y * vz.x;
    if det.abs() < 1e-4 {
        return None;
    }
    let dx = (delta.x * vz.y - delta.y * vz.x) / det;
    let dz = (vx.x * delta.y - vx.y * delta.x) / det;
    Some([dx, dz])
}

#[allow(clippy::too_many_arguments)]
fn draw_and_handle_gizmo(
    ctx: &egui::Context,
    painter: &egui::Painter,
    rect: Rect,
    response: &egui::Response,
    session: &mut StudioSession,
    ui_state: &mut UiState,
    target: GizmoTarget,
    vp_w: u32,
    vp_h: u32,
) -> bool {
    let (pre_world_pos, pre_yaw, pre_scale, target_name, anchor_y_offset, effective_tool, basis) =
        match target {
            GizmoTarget::Entity(eid) => {
                let Some(wpos) = session.entity_world_pos(eid) else {
                    return false;
                };
                let Some((yaw, scale, name)) = session
                    .world
                    .entities
                    .iter()
                    .find(|e| e.id == eid)
                    .map(|e| (e.yaw_deg, e.scale, e.name.clone()))
                else {
                    return false;
                };
                (
                    wpos,
                    yaw,
                    scale,
                    name,
                    0.5f32,
                    session.gizmo_tool,
                    session.entity_gizmo_basis(eid),
                )
            }
            GizmoTarget::Light(lid) => {
                let Some((lpos, name)) = session
                    .world
                    .lights
                    .iter()
                    .find(|l| l.id == lid)
                    .map(|l| (l.pos, l.name.clone()))
                else {
                    return false;
                };
                (
                    lpos,
                    0.0,
                    1.0,
                    name,
                    0.0f32,
                    GizmoTool::Translate,
                    [Vec3::X, Vec3::Y, Vec3::Z],
                )
            }
        };

    let pre_anchor = Vec3::new(
        pre_world_pos[0],
        pre_world_pos[1] + anchor_y_offset,
        pre_world_pos[2],
    );
    let axis_len =
        compute_constant_screen_axis_len(session, rect, vp_w, vp_h, pre_anchor.to_array());
    let Some(pre_origin) = project_world_to_screen(session, rect, vp_w, vp_h, pre_anchor.to_array())
    else {
        return false;
    };
    let to_cam = screen_pos_to_ray(session, rect, vp_w, vp_h, pre_origin)
        .map(|r| -r.dir)
        .unwrap_or(Vec3::new(0.5, 0.7, 0.5).normalize());

    let pre_x_end = project_world_to_screen(
        session,
        rect,
        vp_w,
        vp_h,
        (pre_anchor + basis[0] * axis_len).to_array(),
    )
    .unwrap_or(pre_origin + Vec2::new(56.0, 0.0));
    let pre_y_end = project_world_to_screen(
        session,
        rect,
        vp_w,
        vp_h,
        (pre_anchor + basis[1] * axis_len).to_array(),
    )
    .unwrap_or(pre_origin + Vec2::new(0.0, -56.0));
    let pre_z_end = project_world_to_screen(
        session,
        rect,
        vp_w,
        vp_h,
        (pre_anchor + basis[2] * axis_len).to_array(),
    )
    .unwrap_or(pre_origin + Vec2::new(-38.0, 32.0));
    let pre_planes = if effective_tool == GizmoTool::Translate {
        build_plane_handles(session, rect, vp_w, vp_h, pre_anchor, basis, axis_len, to_cam)
    } else {
        Vec::new()
    };

    // Hit-test hover axis (center handle -> 3 plane quads -> 3 axis segments)
    let pointer_pos = response.hover_pos().or_else(|| response.interact_pointer_pos());
    let hovered = if ui_state.active_gizmo_axis.is_some() {
        ui_state.active_gizmo_axis
    } else if let Some(p) = pointer_pos {
        match effective_tool {
            GizmoTool::Translate => {
                if p.distance(pre_origin) < 13.0 {
                    Some(GizmoAxis::XZ)
                } else if let Some(ph) = pre_planes.iter().find(|ph| point_in_quad(p, ph.quad)) {
                    Some(ph.axis)
                } else if basis[0].dot(to_cam).abs() < 0.985
                    && dist_point_to_segment(p, pre_origin, pre_x_end) < 11.0
                {
                    Some(GizmoAxis::X)
                } else if basis[1].dot(to_cam).abs() < 0.985
                    && dist_point_to_segment(p, pre_origin, pre_y_end) < 11.0
                {
                    Some(GizmoAxis::Y)
                } else if basis[2].dot(to_cam).abs() < 0.985
                    && dist_point_to_segment(p, pre_origin, pre_z_end) < 11.0
                {
                    Some(GizmoAxis::Z)
                } else {
                    None
                }
            }
            GizmoTool::RotateY => {
                let d = p.distance(pre_origin);
                ((d - 46.0).abs() < 12.0 || d < 16.0).then_some(GizmoAxis::Y)
            }
            GizmoTool::Scale => (p.distance(pre_origin) < 30.0).then_some(GizmoAxis::XZ),
        }
    } else {
        None
    };
    ui_state.hovered_gizmo_axis = hovered;

    // 1. Handle input & update entity transform BEFORE drawing gizmo so the 3D scene and gizmo
    // render at the exact same world coordinates in the same frame.
    if response.drag_started_by(egui::PointerButton::Primary) {
        if let Some(axis) = hovered {
            ui_state.active_gizmo_axis = Some(axis);
            ui_state.gizmo_drag_snapshot = Some(session.world.clone());
            ui_state.gizmo_drag_start_pos = pre_world_pos;
            ui_state.gizmo_drag_start_yaw = pre_yaw;
            ui_state.gizmo_drag_start_scale = pre_scale;
            ui_state.gizmo_drag_accum_world = Vec3::ZERO;
            ui_state.gizmo_drag_accum_px = [0.0, 0.0];
            ui_state.gizmo_drag_canceled = false;
            ui_state.gizmo_drag_last_hit = response
                .interact_pointer_pos()
                .and_then(|p| screen_pos_to_ray(session, rect, vp_w, vp_h, p))
                .and_then(|ray| ray_drag_point_for_axis(ray, pre_anchor, basis, axis));
        }
    }

    // Right-click or Esc during an active drag cleanly cancels and restores original transform (Godot cancel_transform)
    if ui_state.active_gizmo_axis.is_some()
        && ctx.input(|i| i.pointer.secondary_pressed() || i.key_pressed(egui::Key::Escape))
    {
        if let Some(snapshot) = ui_state.gizmo_drag_snapshot.take() {
            session.world = snapshot;
        }
        ui_state.active_gizmo_axis = None;
        ui_state.gizmo_drag_last_hit = None;
        ui_state.gizmo_drag_canceled = true;
        ui_state.push_toast(
            ToastKind::Info,
            "已取消变换",
            format!("{target_name} 已还原到拖拽前状态"),
            None,
        );
    }

    let mut consumed = hovered.is_some() && response.clicked_by(egui::PointerButton::Primary);
    let mut show_readout = false;
    if response.dragged_by(egui::PointerButton::Primary) {
        if let Some(axis) = ui_state.active_gizmo_axis {
            consumed = true;
            show_readout = true;
            let fine = if ctx.input(|i| i.modifiers.shift) {
                0.25
            } else {
                1.0
            };
            let d = response.drag_delta() * fine;
            if effective_tool == GizmoTool::Translate {
                let start_anchor = Vec3::new(
                    ui_state.gizmo_drag_start_pos[0],
                    ui_state.gizmo_drag_start_pos[1] + anchor_y_offset,
                    ui_state.gizmo_drag_start_pos[2],
                );
                if let Some(cur_hit) = response
                    .interact_pointer_pos()
                    .and_then(|p| screen_pos_to_ray(session, rect, vp_w, vp_h, p))
                    .and_then(|ray| ray_drag_point_for_axis(ray, start_anchor, basis, axis))
                {
                    if let Some(prev_hit) = ui_state.gizmo_drag_last_hit {
                        let step_delta = cur_hit - prev_hit;
                        if step_delta.is_finite() && step_delta.length() < 80.0 {
                            ui_state.gizmo_drag_accum_world += step_delta * fine;
                        }
                    }
                    ui_state.gizmo_drag_last_hit = Some(cur_hit);
                }
            }
            ui_state.gizmo_drag_accum_px[0] += d.x;
            ui_state.gizmo_drag_accum_px[1] += d.y;
            match target {
                GizmoTarget::Entity(eid) => {
                    session.apply_gizmo_drag_from_start(
                        eid,
                        axis,
                        ui_state.gizmo_drag_start_pos,
                        ui_state.gizmo_drag_start_yaw,
                        ui_state.gizmo_drag_start_scale,
                        ui_state.gizmo_drag_accum_world,
                        ui_state.gizmo_drag_accum_px,
                    );
                }
                GizmoTarget::Light(lid) => {
                    session.apply_light_gizmo_drag_from_start(
                        lid,
                        axis,
                        ui_state.gizmo_drag_start_pos,
                        ui_state.gizmo_drag_accum_world,
                    );
                }
            }
        }
    }

    if response.drag_stopped() {
        ui_state.gizmo_drag_last_hit = None;
        if ui_state.active_gizmo_axis.take().is_some() {
            if let Some(snapshot) = ui_state.gizmo_drag_snapshot.take() {
                let label = match effective_tool {
                    GizmoTool::Translate => format!("Move {target_name}"),
                    GizmoTool::RotateY => format!("Rotate {target_name}"),
                    GizmoTool::Scale => format!("Scale {target_name}"),
                };
                session.push_undo_world(label, snapshot);
            }
        }
    }

    if hovered.is_some() {
        ctx.set_cursor_icon(if ui_state.active_gizmo_axis.is_some() {
            egui::CursorIcon::Grabbing
        } else {
            egui::CursorIcon::Grab
        });
    }

    // 2. Draw selection brackets, ground drop line, and Gizmo at the UPDATED world transform
    let (world_pos, cur_yaw, cur_scale, bracket_color, world_aabb, cur_basis) = match target {
        GizmoTarget::Entity(eid) => {
            let wp = session.entity_world_pos(eid).unwrap_or(pre_world_pos);
            let (yaw, scale) = session
                .world
                .entities
                .iter()
                .find(|e| e.id == eid)
                .map(|e| (e.yaw_deg, e.scale))
                .unwrap_or((pre_yaw, pre_scale));
            (
                wp,
                yaw,
                scale,
                Palette::ACCENT,
                session.entity_world_aabb(eid),
                session.entity_gizmo_basis(eid),
            )
        }
        GizmoTarget::Light(lid) => {
            let lp = session
                .world
                .lights
                .iter()
                .find(|l| l.id == lid)
                .map(|l| l.pos)
                .unwrap_or(pre_world_pos);
            (
                lp,
                0.0,
                1.0,
                Palette::ACCENT_AMBER,
                None,
                [Vec3::X, Vec3::Y, Vec3::Z],
            )
        }
    };
    let anchor_world = Vec3::new(world_pos[0], world_pos[1] + anchor_y_offset, world_pos[2]);

    draw_selection_brackets(
        painter,
        rect,
        session,
        [world_pos[0], world_pos[1] + anchor_y_offset, world_pos[2]],
        world_aabb,
        &target_name,
        bracket_color,
        vp_w,
        vp_h,
    );

    let Some(origin) = project_world_to_screen(session, rect, vp_w, vp_h, anchor_world.to_array())
    else {
        return consumed;
    };

    // Godot-style full-viewport reference guide line(s) while actively translating
    if let Some(active_axis) = ui_state.active_gizmo_axis {
        if effective_tool == GizmoTool::Translate {
            let guide_anchor = Vec3::new(
                ui_state.gizmo_drag_start_pos[0],
                ui_state.gizmo_drag_start_pos[1] + anchor_y_offset,
                ui_state.gizmo_drag_start_pos[2],
            );
            let draw_guide = |dir: Vec3, col: Color32| {
                let span = axis_len * 24.0;
                if let (Some(a), Some(b)) = (
                    project_world_to_screen(
                        session,
                        rect,
                        vp_w,
                        vp_h,
                        (guide_anchor - dir * span).to_array(),
                    ),
                    project_world_to_screen(
                        session,
                        rect,
                        vp_w,
                        vp_h,
                        (guide_anchor + dir * span).to_array(),
                    ),
                ) {
                    painter.line_segment(
                        [a, b],
                        Stroke::new(
                            1.25_f32,
                            Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 115),
                        ),
                    );
                }
            };
            match active_axis {
                GizmoAxis::X => draw_guide(cur_basis[0], Palette::AXIS_X),
                GizmoAxis::Y => draw_guide(cur_basis[1], Palette::AXIS_Y),
                GizmoAxis::Z => draw_guide(cur_basis[2], Palette::AXIS_Z),
                GizmoAxis::XY => {
                    draw_guide(cur_basis[0], Palette::AXIS_X);
                    draw_guide(cur_basis[1], Palette::AXIS_Y);
                }
                GizmoAxis::XZ => {
                    draw_guide(cur_basis[0], Palette::AXIS_X);
                    draw_guide(cur_basis[2], Palette::AXIS_Z);
                }
                GizmoAxis::YZ => {
                    draw_guide(cur_basis[1], Palette::AXIS_Y);
                    draw_guide(cur_basis[2], Palette::AXIS_Z);
                }
            }
        }
    }

    // Ground drop shadow line if elevated above ground
    let ground_y = session
        .world
        .tilemap
        .get_height_world(world_pos[0], world_pos[2]);
    if world_pos[1] > ground_y + 0.08 {
        if let (Some(base_p), Some(ground_p)) = (
            project_world_to_screen(session, rect, vp_w, vp_h, world_pos),
            project_world_to_screen(
                session,
                rect,
                vp_w,
                vp_h,
                [world_pos[0], ground_y, world_pos[2]],
            ),
        ) {
            draw_dashed_line(
                painter,
                base_p,
                ground_p,
                Stroke::new(1.2_f32, Palette::ACCENT_AMBER),
            );
            painter.circle_stroke(ground_p, 4.5, Stroke::new(1.2_f32, Palette::ACCENT_AMBER));
        }
    }

    let x_end = project_world_to_screen(
        session,
        rect,
        vp_w,
        vp_h,
        (anchor_world + cur_basis[0] * axis_len).to_array(),
    )
    .unwrap_or(origin + Vec2::new(56.0, 0.0));
    let y_end = project_world_to_screen(
        session,
        rect,
        vp_w,
        vp_h,
        (anchor_world + cur_basis[1] * axis_len).to_array(),
    )
    .unwrap_or(origin + Vec2::new(0.0, -56.0));
    let z_end = project_world_to_screen(
        session,
        rect,
        vp_w,
        vp_h,
        (anchor_world + cur_basis[2] * axis_len).to_array(),
    )
    .unwrap_or(origin + Vec2::new(-38.0, 32.0));

    // Draw crisp Gizmo handles
    match effective_tool {
        GizmoTool::Translate => {
            // Draw 3 camera-facing plane handles (XY, XZ, YZ) behind the arrows
            let cur_planes = build_plane_handles(
                session,
                rect,
                vp_w,
                vp_h,
                anchor_world,
                cur_basis,
                axis_len,
                to_cam,
            );
            for ph in &cur_planes {
                let hot = hovered == Some(ph.axis);
                let fill_alpha = if hot { 135 } else { 52 };
                let stroke_alpha = if hot { 245 } else { 150 };
                painter.add(egui::Shape::convex_polygon(
                    ph.quad.to_vec(),
                    Color32::from_rgba_unmultiplied(
                        ph.color.r(),
                        ph.color.g(),
                        ph.color.b(),
                        fill_alpha,
                    ),
                    Stroke::new(
                        if hot { 1.8_f32 } else { 1.0_f32 },
                        Color32::from_rgba_unmultiplied(
                            ph.color.r(),
                            ph.color.g(),
                            ph.color.b(),
                            stroke_alpha,
                        ),
                    ),
                ));
            }

            draw_gizmo_arrow(
                painter,
                origin,
                x_end,
                "X",
                Palette::AXIS_X,
                hovered == Some(GizmoAxis::X),
            );
            draw_gizmo_arrow(
                painter,
                origin,
                y_end,
                "Y",
                Palette::AXIS_Y,
                hovered == Some(GizmoAxis::Y),
            );
            draw_gizmo_arrow(
                painter,
                origin,
                z_end,
                "Z",
                Palette::AXIS_Z,
                hovered == Some(GizmoAxis::Z),
            );
            let xz_hot = hovered == Some(GizmoAxis::XZ);
            let center_rect =
                Rect::from_center_size(origin, Vec2::splat(if xz_hot { 15.0 } else { 11.0 }));
            painter.rect_filled(
                center_rect,
                CornerRadius::same(3),
                if xz_hot {
                    Color32::from_rgb(255, 224, 102)
                } else {
                    Palette::ACCENT_AMBER
                },
            );
            painter.rect_stroke(
                center_rect,
                CornerRadius::same(3),
                Stroke::new(1.5_f32, Palette::BG_CANVAS),
                egui::StrokeKind::Inside,
            );
        }
        GizmoTool::RotateY => {
            let hot = hovered.is_some();
            let col = if hot {
                Color32::from_rgb(255, 226, 112)
            } else {
                Palette::ACCENT_AMBER
            };
            painter.circle_stroke(origin, 46.0, Stroke::new(if hot { 3.5_f32 } else { 2.4_f32 }, col));
            let yaw_rad = cur_yaw.to_radians();
            let dir_pt = Pos2::new(
                origin.x + yaw_rad.cos() * 46.0,
                origin.y + yaw_rad.sin() * 46.0,
            );
            painter.line_segment([origin, dir_pt], Stroke::new(2.0_f32, col));
            painter.circle_filled(dir_pt, 5.5, col);
            painter.circle_filled(origin, 4.5, col);
        }
        GizmoTool::Scale => {
            let hot = hovered.is_some();
            let col = if hot {
                Color32::from_rgb(138, 238, 255)
            } else {
                Palette::ACCENT
            };
            let box_r = Rect::from_center_size(origin, Vec2::splat(36.0));
            painter.rect_stroke(
                box_r,
                CornerRadius::same(4),
                Stroke::new(if hot { 3.2_f32 } else { 2.2_f32 }, col),
                egui::StrokeKind::Middle,
            );
            for c in [
                box_r.left_top(),
                box_r.right_top(),
                box_r.left_bottom(),
                box_r.right_bottom(),
            ] {
                painter.rect_filled(Rect::from_center_size(c, Vec2::splat(6.0)), 1.0, col);
            }
            painter.circle_filled(origin, 4.5, col);
        }
    }

    if show_readout {
        if let Some(cursor) = response.interact_pointer_pos() {
            let readout = match effective_tool {
                GizmoTool::Translate => format!(
                    "X {:.2}  Y {:.2}  Z {:.2}{}",
                    world_pos[0],
                    world_pos[1],
                    world_pos[2],
                    if session.gizmo_local_space && matches!(target, GizmoTarget::Entity(_)) {
                        "  [局部]"
                    } else {
                        ""
                    }
                ),
                GizmoTool::RotateY => format!("Yaw {:.1}°", cur_yaw),
                GizmoTool::Scale => format!("Scale {:.2}×", cur_scale),
            };
            let galley = painter.layout_no_wrap(
                readout,
                egui::FontId::monospace(11.5),
                Palette::TEXT_PRIMARY,
            );
            let bubble_pos = cursor + Vec2::new(16.0, -24.0);
            let bubble_rect =
                Rect::from_min_size(bubble_pos, galley.size() + Vec2::new(14.0, 8.0));
            painter.rect_filled(bubble_rect, CornerRadius::same(6), Palette::BG_HUD_SOLID);
            painter.rect_stroke(
                bubble_rect,
                CornerRadius::same(6),
                Stroke::new(1.0_f32, Palette::ACCENT),
                egui::StrokeKind::Inside,
            );
            painter.galley(
                bubble_rect.min + Vec2::new(7.0, 4.0),
                galley,
                Palette::TEXT_PRIMARY,
            );
        }
    }
    consumed
}

fn draw_gizmo_arrow(
    painter: &egui::Painter,
    origin: Pos2,
    end: Pos2,
    label: &str,
    color: Color32,
    hot: bool,
) {
    let dir = (end - origin).normalized();
    let perp = Vec2::new(-dir.y, dir.x);
    let col = if hot {
        Color32::from_rgb(
            color.r().saturating_add(35),
            color.g().saturating_add(35),
            color.b().saturating_add(35),
        )
    } else {
        color
    };
    if hot {
        painter.line_segment(
            [origin, end],
            Stroke::new(7.0_f32, Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 55)),
        );
    }
    painter.line_segment([origin, end], Stroke::new(if hot { 3.6_f32 } else { 2.4_f32 }, col));
    // Arrowhead cone
    let tip = end + dir * 5.0;
    let base = end - dir * 7.0;
    let w = if hot { 5.5 } else { 4.2 };
    painter.add(egui::Shape::convex_polygon(
        vec![tip, base + perp * w, base - perp * w],
        col,
        Stroke::NONE,
    ));
    painter.text(
        tip + dir * 9.0,
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(if hot { 11.5 } else { 10.0 }),
        col,
    );
}

fn draw_dashed_line(painter: &egui::Painter, a: Pos2, b: Pos2, stroke: Stroke) {
    let delta = b - a;
    let len = delta.length();
    if len < 2.0 {
        return;
    }
    let dir = delta / len;
    let mut cursor = 0.0;
    while cursor < len {
        let seg_end = (cursor + 4.0).min(len);
        painter.line_segment([a + dir * cursor, a + dir * seg_end], stroke);
        cursor += 8.0;
    }
}

fn dist_point_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let len_sq = ab.length_sq();
    if len_sq < 1e-4 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0);
    let proj = a + ab * t;
    p.distance(proj)
}
