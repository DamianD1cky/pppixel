use egui::{Color32, CornerRadius, Frame, Margin, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2};
use egui_phosphor::regular as icons;
use pppixel_core::StyleDna;

use super::theme::Palette;

pub fn hud_pill_frame() -> Frame {
    Frame::new()
        .fill(Palette::BG_HUD)
        .stroke(Stroke::new(1.0_f32, Palette::BORDER_STRONG))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(8, 5))
}

pub fn section_card<R>(
    ui: &mut Ui,
    icon: &str,
    title: &str,
    badge: Option<&str>,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> R {
    Frame::new()
        .fill(Palette::BG_CARD)
        .stroke(Stroke::new(1.0_f32, Palette::BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::symmetric(11, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(icon).color(Palette::ACCENT).size(13.5));
                ui.label(
                    RichText::new(title)
                        .color(Palette::TEXT_PRIMARY)
                        .strong()
                        .size(12.5),
                );
                if let Some(badge_text) = badge {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        Frame::new()
                            .fill(Palette::BG_ELEVATED)
                            .corner_radius(CornerRadius::same(5))
                            .inner_margin(Margin::symmetric(6, 1))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(badge_text)
                                        .color(Palette::TEXT_SECONDARY)
                                        .size(10.5)
                                        .monospace(),
                                );
                            });
                    });
                }
            });
            ui.add_space(6.0);
            add_contents(ui)
        })
        .inner
}

/// Godot `EditorInspector`-style collapsible section with a 3px colored category accent bar.
#[allow(clippy::too_many_arguments)]
pub fn inspector_section(
    ui: &mut Ui,
    id_salt: &str,
    accent_color: Color32,
    icon: &str,
    title: &str,
    badge: Option<&str>,
    default_open: bool,
    force_open: bool,
    add_contents: impl FnOnce(&mut Ui),
) {
    let id = ui.make_persistent_id(id_salt);
    let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(
        ui.ctx(),
        id,
        default_open,
    );
    let is_open = force_open || state.is_open();

    Frame::new()
        .fill(Palette::BG_CARD)
        .stroke(Stroke::new(1.0_f32, Palette::BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(0, 0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let header_h = 28.0;
            let (header_rect, header_resp) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), header_h), Sense::click());

            let header_bg = if header_resp.hovered() {
                Palette::BG_HOVER
            } else {
                Palette::BG_ELEVATED
            };
            let header_corner = if is_open {
                CornerRadius {
                    nw: 7,
                    ne: 7,
                    sw: 0,
                    se: 0,
                }
            } else {
                CornerRadius::same(7)
            };
            let painter = ui.painter();
            painter.rect_filled(header_rect, header_corner, header_bg);

            // 3px Godot-style category accent bar on the left edge
            let accent_bar = Rect::from_min_size(
                Pos2::new(header_rect.left() + 1.0, header_rect.top() + 4.0),
                Vec2::new(3.0, header_h - 8.0),
            );
            painter.rect_filled(accent_bar, 1.5, accent_color);

            let caret = if is_open {
                icons::CARET_DOWN
            } else {
                icons::CARET_RIGHT
            };
            painter.text(
                Pos2::new(header_rect.left() + 11.0, header_rect.center().y),
                egui::Align2::LEFT_CENTER,
                caret,
                egui::FontId::proportional(11.0),
                Palette::TEXT_MUTED,
            );
            painter.text(
                Pos2::new(header_rect.left() + 26.0, header_rect.center().y),
                egui::Align2::LEFT_CENTER,
                icon,
                egui::FontId::proportional(13.0),
                accent_color,
            );
            painter.text(
                Pos2::new(header_rect.left() + 44.0, header_rect.center().y),
                egui::Align2::LEFT_CENTER,
                title,
                egui::FontId::proportional(12.2),
                Palette::TEXT_PRIMARY,
            );

            if let Some(badge_text) = badge {
                let galley = painter.layout_no_wrap(
                    badge_text.to_string(),
                    egui::FontId::monospace(10.0),
                    Palette::TEXT_SECONDARY,
                );
                let pill_w = galley.size().x + 10.0;
                let pill_rect = Rect::from_min_size(
                    Pos2::new(header_rect.right() - pill_w - 8.0, header_rect.center().y - 8.5),
                    Vec2::new(pill_w, 17.0),
                );
                painter.rect_filled(pill_rect, CornerRadius::same(4), Palette::BG_INPUT);
                painter.galley(
                    Pos2::new(pill_rect.left() + 5.0, pill_rect.center().y - galley.size().y * 0.5),
                    galley,
                    Palette::TEXT_SECONDARY,
                );
            }

            if header_resp.clicked() && !force_open {
                state.toggle(ui);
            }

            if is_open {
                Frame::new()
                    .inner_margin(Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        add_contents(ui);
                    });
            }
        });
    state.store(ui.ctx());
}

/// Small Godot-style `↺` revert-to-default icon button.
pub fn revert_icon_button(ui: &mut Ui, tooltip: &str) -> bool {
    ui.add_sized(
        [18.0, 18.0],
        egui::Button::new(
            RichText::new(icons::ARROW_COUNTER_CLOCKWISE)
                .color(Palette::ACCENT_AMBER)
                .size(11.5),
        )
        .fill(Color32::from_rgba_unmultiplied(245, 176, 65, 24))
        .stroke(Stroke::new(0.8_f32, Color32::from_rgba_unmultiplied(245, 176, 65, 90)))
        .corner_radius(CornerRadius::same(4)),
    )
    .on_hover_text(tooltip)
    .clicked()
}

/// Strict 2-column inspector property row with optional hover tooltip and `↺` revert button.
/// Returns `true` if the user clicked the revert button.
pub fn property_row(
    ui: &mut Ui,
    label: &str,
    tooltip: Option<&str>,
    is_modified: bool,
    revert_tooltip: &str,
    add_control: impl FnOnce(&mut Ui),
) -> bool {
    let mut reverted = false;
    let total_w = ui.available_width();
    let label_w = (total_w * 0.33).clamp(74.0, 96.0);
    let revert_slot_w = 20.0;
    let control_w = (total_w - label_w - revert_slot_w - 10.0).max(80.0);

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.allocate_ui_with_layout(
            Vec2::new(label_w, 22.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_width(label_w);
                ui.set_max_width(label_w);
                let text_col = if is_modified {
                    Palette::TEXT_PRIMARY
                } else {
                    Palette::TEXT_SECONDARY
                };
                let lbl = ui.add(
                    egui::Label::new(RichText::new(label).color(text_col).size(11.5)).truncate(),
                );
                if let Some(tip) = tooltip {
                    lbl.on_hover_text(tip);
                }
            },
        );

        ui.allocate_ui_with_layout(
            Vec2::new(control_w, 22.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_width(control_w);
                ui.set_max_width(control_w);
                ui.spacing_mut().slider_width = (control_w - 58.0).max(52.0);
                add_control(ui);
            },
        );

        ui.allocate_ui_with_layout(
            Vec2::new(revert_slot_w, 22.0),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                ui.set_min_width(revert_slot_w);
                if is_modified && revert_icon_button(ui, revert_tooltip) {
                    reverted = true;
                }
            },
        );
    });
    reverted
}

pub fn pill_toggle(
    ui: &mut Ui,
    active: bool,
    icon: &str,
    label: &str,
    tooltip: &str,
) -> egui::Response {
    let fill = if active {
        Color32::from_rgba_unmultiplied(76, 194, 255, 42)
    } else {
        Color32::TRANSPARENT
    };
    let stroke = if active {
        Stroke::new(1.0_f32, Palette::ACCENT)
    } else {
        Stroke::new(1.0_f32, Color32::TRANSPARENT)
    };
    let text_color = if active {
        Palette::ACCENT
    } else {
        Palette::TEXT_SECONDARY
    };
    let text = if label.is_empty() {
        RichText::new(icon).color(text_color).size(13.5)
    } else {
        RichText::new(format!("{icon} {label}"))
            .color(text_color)
            .size(12.0)
    };
    ui.add(
        egui::Button::new(text)
            .fill(fill)
            .stroke(stroke)
            .corner_radius(CornerRadius::same(7)),
    )
    .on_hover_text(tooltip)
}

pub fn label_with_tooltip(ui: &mut Ui, label: &str, hint: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.label(RichText::new(label).color(Palette::TEXT_SECONDARY).size(12.0));
        ui.label(RichText::new(icons::INFO).color(Palette::TEXT_MUTED).size(11.0))
            .on_hover_text(hint);
    });
}

pub fn vec3_drag_row(ui: &mut Ui, values: &mut [f32; 3], speed: f64) -> (bool, bool) {
    let mut changed = false;
    let mut drag_started = false;
    let axes = [
        ("X", Palette::AXIS_X, 0usize),
        ("Y", Palette::AXIS_Y, 1usize),
        ("Z", Palette::AXIS_Z, 2usize),
    ];
    let col_w = ((ui.available_width() - 12.0) / 3.0).max(54.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        for (tag, color, idx) in axes {
            Frame::new()
                .fill(Palette::BG_INPUT)
                .stroke(Stroke::new(1.0_f32, Palette::BORDER_SUBTLE))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(5, 3))
                .show(ui, |ui| {
                    ui.set_width((col_w - 10.0).max(46.0));
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let (bar_rect, _) =
                            ui.allocate_exact_size(Vec2::new(3.0, 14.0), Sense::hover());
                        ui.painter().rect_filled(bar_rect, 1.5, color);
                        ui.label(RichText::new(tag).color(color).strong().size(11.0));
                        let resp = ui.add(
                            egui::DragValue::new(&mut values[idx])
                                .speed(speed)
                                .fixed_decimals(2),
                        );
                        if resp.drag_started() || resp.gained_focus() {
                            drag_started = true;
                        }
                        if resp.changed() {
                            changed = true;
                        }
                    });
                });
        }
    });
    (changed, drag_started)
}

pub fn style_preset_card(
    ui: &mut Ui,
    preset_id: &str,
    display_name: &str,
    subtitle: &str,
    style_dna: &StyleDna,
    active: bool,
) -> egui::Response {
    let width = ui.available_width();
    let height = 50.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    let painter = ui.painter();

    let bg = if active {
        Color32::from_rgba_unmultiplied(76, 194, 255, 28)
    } else if response.hovered() {
        Palette::BG_HOVER
    } else {
        Palette::BG_ELEVATED
    };
    let border = if active {
        Stroke::new(1.5_f32, Palette::ACCENT)
    } else if response.hovered() {
        Stroke::new(1.0_f32, Palette::BORDER_STRONG)
    } else {
        Stroke::new(1.0_f32, Palette::BORDER_SUBTLE)
    };

    painter.rect(rect, CornerRadius::same(8), bg, border, egui::StrokeKind::Inside);

    painter.text(
        Pos2::new(rect.left() + 10.0, rect.top() + 9.0),
        egui::Align2::LEFT_TOP,
        display_name,
        egui::FontId::proportional(12.5),
        if active {
            Palette::ACCENT
        } else {
            Palette::TEXT_PRIMARY
        },
    );
    painter.text(
        Pos2::new(rect.left() + 10.0, rect.top() + 26.0),
        egui::Align2::LEFT_TOP,
        subtitle,
        egui::FontId::proportional(10.5),
        Palette::TEXT_MUTED,
    );

    // Draw 6 real color swatches from StyleDna palette ramps on the right
    let swatch_count = style_dna.palette.ramps.len().min(6);
    let sw = 12.0;
    let sh = 24.0;
    let total_w = swatch_count as f32 * sw;
    let start_x = rect.right() - total_w - 10.0;
    let start_y = rect.center().y - sh * 0.5;

    for (idx, ramp) in style_dna.palette.ramps.iter().take(swatch_count).enumerate() {
        let rgb = ramp.base_rgb().unwrap_or([128, 128, 128]);
        let color = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
        let srect = Rect::from_min_size(
            Pos2::new(start_x + idx as f32 * sw, start_y),
            Vec2::new(sw, sh),
        );
        let corner = if idx == 0 {
            CornerRadius {
                nw: 4,
                sw: 4,
                ne: 0,
                se: 0,
            }
        } else if idx + 1 == swatch_count {
            CornerRadius {
                nw: 0,
                sw: 0,
                ne: 4,
                se: 4,
            }
        } else {
            CornerRadius::ZERO
        };
        painter.rect_filled(srect, corner, color);
    }
    let swatch_box = Rect::from_min_size(Pos2::new(start_x, start_y), Vec2::new(total_w, sh));
    painter.rect_stroke(
        swatch_box,
        CornerRadius::same(4),
        Stroke::new(1.0_f32, Color32::from_black_alpha(110)),
        egui::StrokeKind::Inside,
    );

    response.on_hover_text(format!(
        "切换为 '{preset_id}' 世界观风格（1 帧重编译 OKLab 色板与 Voxel GI）"
    ))
}

pub fn draw_palette_ramp_matrix(ui: &mut Ui, style: &StyleDna) {
    let ramps = &style.palette.ramps;
    if ramps.is_empty() {
        return;
    }
    let steps = style.palette.ramp_steps.clamp(2, 6) as usize;
    let warm = style.palette.warm_highlight_shift;
    let cool = style.palette.cool_shadow_shift;
    let cols = ramps.len().min(8);
    let avail_w = ui.available_width();
    let cell_w = (avail_w / cols as f32).floor().max(12.0);
    let cell_h = 9.0;
    let total_h = cell_h * steps as f32 + 4.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(avail_w, total_h), Sense::hover());
    let painter = ui.painter();

    for (col, ramp) in ramps.iter().take(cols).enumerate() {
        let base = ramp.base_rgb().unwrap_or([128, 128, 128]);
        for row in 0..steps {
            // row 0 = warm highlight, last row = deep cool shadow
            let t = if steps > 1 {
                1.0 - row as f32 / (steps - 1) as f32
            } else {
                0.5
            };
            let lum = 0.42 + t * 0.78;
            let shift = [
                cool[0] * (1.0 - t) + warm[0] * t,
                cool[1] * (1.0 - t) + warm[1] * t,
                cool[2] * (1.0 - t) + warm[2] * t,
            ];
            let r = ((base[0] as f32 * lum * shift[0]).clamp(0.0, 255.0)) as u8;
            let g = ((base[1] as f32 * lum * shift[1]).clamp(0.0, 255.0)) as u8;
            let b = ((base[2] as f32 * lum * shift[2]).clamp(0.0, 255.0)) as u8;
            let cell = Rect::from_min_size(
                Pos2::new(rect.left() + col as f32 * cell_w, rect.top() + row as f32 * cell_h),
                Vec2::new(cell_w - 1.0, cell_h - 1.0),
            );
            painter.rect_filled(cell, 1.5, Color32::from_rgb(r, g, b));
        }
    }
    resp.on_hover_text(format!(
        "当前世界观 '{}' 展开后的 {} 条语义色带 × {} 阶亮暗查找表 (OKLab Palette LUT)",
        style.name,
        ramps.len(),
        steps
    ));
}

pub fn day_night_slider(ui: &mut Ui, night: &mut f32) -> (bool, bool) {
    let period_label = if *night < 0.22 {
        format!("{} 正午", icons::SUN)
    } else if *night < 0.55 {
        format!("{} 午后暖阳", icons::SUN_HORIZON)
    } else if *night < 0.80 {
        format!("{} 黄昏暮色", icons::CLOUD_SUN)
    } else {
        format!("{} 深夜氛围", icons::MOON_STARS)
    };

    ui.horizontal(|ui| {
        ui.label(
            RichText::new("昼夜时刻")
                .color(Palette::TEXT_SECONDARY)
                .size(12.0),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                RichText::new(format!("{period_label}  {:.0}%", *night * 100.0))
                    .color(Palette::ACCENT_AMBER)
                    .size(11.5),
            );
        });
    });

    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 22.0), Sense::click_and_drag());
    let track = Rect::from_min_max(
        Pos2::new(rect.left() + 6.0, rect.center().y - 5.0),
        Pos2::new(rect.right() - 6.0, rect.center().y + 5.0),
    );

    let painter = ui.painter();
    let stops = [
        Color32::from_rgb(92, 195, 255),
        Color32::from_rgb(252, 206, 108),
        Color32::from_rgb(225, 114, 92),
        Color32::from_rgb(78, 72, 152),
        Color32::from_rgb(22, 30, 62),
    ];
    let segs = 24usize;
    for i in 0..segs {
        let t0 = i as f32 / segs as f32;
        let t1 = (i + 1) as f32 / segs as f32;
        let color = sample_gradient(&stops, (t0 + t1) * 0.5);
        let seg_rect = Rect::from_min_max(
            Pos2::new(track.left() + track.width() * t0, track.top()),
            Pos2::new(track.left() + track.width() * t1 + 0.5, track.bottom()),
        );
        let cr = if i == 0 {
            CornerRadius {
                nw: 5,
                sw: 5,
                ne: 0,
                se: 0,
            }
        } else if i + 1 == segs {
            CornerRadius {
                nw: 0,
                sw: 0,
                ne: 5,
                se: 5,
            }
        } else {
            CornerRadius::ZERO
        };
        painter.rect_filled(seg_rect, cr, color);
    }
    painter.rect_stroke(
        track,
        CornerRadius::same(5),
        Stroke::new(1.0_f32, Palette::BORDER_STRONG),
        egui::StrokeKind::Inside,
    );

    let mut changed = false;
    let drag_started = response.drag_started();
    if response.dragged() || response.clicked() {
        if let Some(pos) = response.interact_pointer_pos() {
            let next = ((pos.x - track.left()) / track.width().max(1.0)).clamp(0.0, 1.0);
            if (next - *night).abs() > 1e-4 {
                *night = next;
                changed = true;
            }
        }
    }

    let knob_x = track.left() + track.width() * night.clamp(0.0, 1.0);
    let knob_center = Pos2::new(knob_x, track.center().y);
    painter.circle_filled(knob_center, 8.0, Palette::TEXT_PRIMARY);
    painter.circle_stroke(knob_center, 8.0, Stroke::new(2.0_f32, Palette::BG_CANVAS));
    painter.circle_filled(
        knob_center,
        3.5,
        sample_gradient(&stops, night.clamp(0.0, 1.0)),
    );

    (changed, drag_started)
}

pub fn sun_compass_widget(
    ui: &mut Ui,
    azimuth_deg: &mut f32,
    elevation_deg: &mut f32,
) -> (bool, bool) {
    let mut changed = false;
    let mut drag_started = false;

    ui.horizontal(|ui| {
        let size = 78.0;
        let (rect, response) =
            ui.allocate_exact_size(Vec2::splat(size), Sense::click_and_drag());
        let center = rect.center();
        let radius = size * 0.44;
        let painter = ui.painter();

        painter.circle_filled(center, radius, Palette::BG_INPUT);
        painter.circle_stroke(center, radius, Stroke::new(1.0_f32, Palette::BORDER_STRONG));
        painter.circle_stroke(
            center,
            radius * 0.52,
            Stroke::new(0.8_f32, Palette::BORDER_SUBTLE),
        );
        painter.line_segment(
            [
                Pos2::new(center.x - radius, center.y),
                Pos2::new(center.x + radius, center.y),
            ],
            Stroke::new(0.7_f32, Palette::BORDER_SUBTLE),
        );
        painter.line_segment(
            [
                Pos2::new(center.x, center.y - radius),
                Pos2::new(center.x, center.y + radius),
            ],
            Stroke::new(0.7_f32, Palette::BORDER_SUBTLE),
        );
        painter.text(
            Pos2::new(center.x, center.y - radius + 7.0),
            egui::Align2::CENTER_CENTER,
            "N",
            egui::FontId::proportional(9.5),
            Palette::TEXT_MUTED,
        );

        if response.drag_started() {
            drag_started = true;
        }
        if response.dragged() || response.clicked() {
            if let Some(pos) = response.interact_pointer_pos() {
                let delta = pos - center;
                let dist = (delta.length() / radius).clamp(0.0, 1.0);
                let angle = delta.y.atan2(delta.x).to_degrees().rem_euclid(360.0);
                let elev = (88.0 - dist * 78.0).clamp(10.0, 88.0);
                if (angle - *azimuth_deg).abs() > 0.05 || (elev - *elevation_deg).abs() > 0.05 {
                    *azimuth_deg = angle;
                    *elevation_deg = elev;
                    changed = true;
                }
            }
        }

        let rad = azimuth_deg.to_radians();
        let norm_r = ((88.0 - elevation_deg.clamp(10.0, 88.0)) / 78.0).clamp(0.0, 1.0);
        let sun_pos = Pos2::new(
            center.x + rad.cos() * radius * norm_r,
            center.y + rad.sin() * radius * norm_r,
        );
        painter.line_segment(
            [sun_pos, center],
            Stroke::new(1.4_f32, Color32::from_rgba_unmultiplied(245, 176, 65, 150)),
        );
        painter.circle_filled(
            sun_pos,
            8.5,
            Color32::from_rgba_unmultiplied(245, 176, 65, 45),
        );
        painter.circle_filled(sun_pos, 4.8, Palette::ACCENT_AMBER);
        painter.circle_filled(center, 2.5, Palette::TEXT_MUTED);

        response.on_hover_text("拖动太阳光点：圆周调节方位角，越靠近中心太阳越高");

        ui.vertical(|ui| {
            ui.add_space(4.0);
            ui.label(
                RichText::new("太阳方向罗盘")
                    .color(Palette::TEXT_PRIMARY)
                    .size(12.0),
            );
            ui.label(
                RichText::new("拖光点直调方位与仰角")
                    .color(Palette::TEXT_MUTED)
                    .size(10.5),
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("方位").color(Palette::TEXT_SECONDARY).size(11.0));
                let r1 = ui.add(
                    egui::DragValue::new(azimuth_deg)
                        .range(0.0..=360.0)
                        .speed(1.0)
                        .suffix("°")
                        .fixed_decimals(0),
                );
                if r1.drag_started() {
                    drag_started = true;
                }
                if r1.changed() {
                    changed = true;
                }
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("仰角").color(Palette::TEXT_SECONDARY).size(11.0));
                let r2 = ui.add(
                    egui::DragValue::new(elevation_deg)
                        .range(10.0..=88.0)
                        .speed(0.5)
                        .suffix("°")
                        .fixed_decimals(0),
                );
                if r2.drag_started() {
                    drag_started = true;
                }
                if r2.changed() {
                    changed = true;
                }
            });
        });
    });

    (changed, drag_started)
}

fn sample_gradient(stops: &[Color32], t: f32) -> Color32 {
    if stops.is_empty() {
        return Color32::WHITE;
    }
    if stops.len() == 1 {
        return stops[0];
    }
    let scaled = t.clamp(0.0, 1.0) * (stops.len() - 1) as f32;
    let idx = (scaled.floor() as usize).min(stops.len() - 2);
    let frac = scaled - idx as f32;
    let a = stops[idx];
    let b = stops[idx + 1];
    Color32::from_rgb(
        (a.r() as f32 + (b.r() as f32 - a.r() as f32) * frac) as u8,
        (a.g() as f32 + (b.g() as f32 - a.g() as f32) * frac) as u8,
        (a.b() as f32 + (b.b() as f32 - a.b() as f32) * frac) as u8,
    )
}
