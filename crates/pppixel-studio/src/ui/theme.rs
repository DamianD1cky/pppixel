use std::fs;
use std::sync::Arc;

use egui::{
    Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Stroke,
    TextStyle, Visuals,
};

pub struct Palette;

impl Palette {
    pub const BG_CANVAS: Color32 = Color32::from_rgb(10, 12, 16);
    pub const BG_PANEL: Color32 = Color32::from_rgb(17, 20, 27);
    pub const BG_TOPBAR: Color32 = Color32::from_rgb(14, 17, 23);
    pub const BG_CARD: Color32 = Color32::from_rgb(24, 28, 38);
    pub const BG_ELEVATED: Color32 = Color32::from_rgb(32, 38, 51);
    pub const BG_HOVER: Color32 = Color32::from_rgb(42, 50, 66);
    pub const BG_INPUT: Color32 = Color32::from_rgb(13, 16, 22);
    pub const BG_HUD: Color32 = Color32::from_rgba_premultiplied(13, 16, 22, 224);
    pub const BG_HUD_SOLID: Color32 = Color32::from_rgb(18, 22, 31);

    pub const BORDER_SUBTLE: Color32 = Color32::from_rgb(36, 43, 56);
    pub const BORDER_STRONG: Color32 = Color32::from_rgb(56, 67, 88);

    pub const ACCENT: Color32 = Color32::from_rgb(76, 194, 255);
    pub const ACCENT_SOFT: Color32 = Color32::from_rgba_premultiplied(11, 29, 38, 38);
    pub const ACCENT_AMBER: Color32 = Color32::from_rgb(245, 176, 65);
    pub const ACCENT_AMBER_SOFT: Color32 = Color32::from_rgba_premultiplied(35, 25, 9, 36);
    pub const PLAY_GREEN: Color32 = Color32::from_rgb(52, 211, 153);
    pub const PLAY_GREEN_BG: Color32 = Color32::from_rgb(20, 62, 48);
    pub const DANGER_RED: Color32 = Color32::from_rgb(248, 113, 113);
    pub const DANGER_RED_BG: Color32 = Color32::from_rgb(70, 26, 32);
    pub const AI_PURPLE: Color32 = Color32::from_rgb(167, 139, 250);

    pub const AXIS_X: Color32 = Color32::from_rgb(242, 92, 102);
    pub const AXIS_Y: Color32 = Color32::from_rgb(74, 222, 128);
    pub const AXIS_Z: Color32 = Color32::from_rgb(96, 165, 250);

    pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(236, 241, 249);
    pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(154, 166, 188);
    pub const TEXT_MUTED: Color32 = Color32::from_rgb(104, 116, 138);
}

fn system_cjk_font_candidates() -> &'static [&'static str] {
    #[cfg(target_os = "macos")]
    {
        &[
            "/System/Library/Fonts/PingFang.ttc",
            "/System/Library/Fonts/STHeiti Medium.ttc",
            "/System/Library/Fonts/Hiragino Sans GB.ttc",
            "/Library/Fonts/Arial Unicode.ttf",
        ]
    }
    #[cfg(target_os = "windows")]
    {
        &[
            "C:\\Windows\\Fonts\\msyh.ttc",
            "C:\\Windows\\Fonts\\msyh.ttf",
            "C:\\Windows\\Fonts\\simhei.ttf",
        ]
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        &[
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
            "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
            "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
        ]
    }
}

pub fn install_fonts_and_theme(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    if fonts.font_data.contains_key("phosphor") {
        if let Some(mono) = fonts.families.get_mut(&FontFamily::Monospace) {
            mono.push("phosphor".to_owned());
        }
    }

    for candidate in system_cjk_font_candidates() {
        if let Ok(bytes) = fs::read(candidate) {
            if bytes.len() > 16_384 {
                let mut data = FontData::from_owned(bytes);
                data.index = 0;
                fonts
                    .font_data
                    .insert("system_cjk".to_owned(), Arc::new(data));
                if let Some(prop) = fonts.families.get_mut(&FontFamily::Proportional) {
                    prop.push("system_cjk".to_owned());
                }
                if let Some(mono) = fonts.families.get_mut(&FontFamily::Monospace) {
                    mono.push("system_cjk".to_owned());
                }
                break;
            }
        }
    }
    ctx.set_fonts(fonts);

    let mut visuals = Visuals::dark();
    visuals.dark_mode = true;
    visuals.override_text_color = Some(Palette::TEXT_PRIMARY);
    visuals.panel_fill = Palette::BG_PANEL;
    visuals.window_fill = Palette::BG_CARD;
    visuals.extreme_bg_color = Palette::BG_INPUT;
    visuals.faint_bg_color = Palette::BG_ELEVATED;
    visuals.code_bg_color = Palette::BG_INPUT;
    visuals.hyperlink_color = Palette::ACCENT;
    visuals.warn_fg_color = Palette::ACCENT_AMBER;
    visuals.error_fg_color = Palette::DANGER_RED;
    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.menu_corner_radius = CornerRadius::same(8);
    visuals.window_stroke = Stroke::new(1.0_f32, Palette::BORDER_STRONG);
    visuals.popup_shadow = egui::epaint::Shadow {
        offset: [0, 8],
        blur: 22,
        spread: 0,
        color: Color32::from_black_alpha(130),
    };
    visuals.window_shadow = egui::epaint::Shadow {
        offset: [0, 12],
        blur: 28,
        spread: 0,
        color: Color32::from_black_alpha(150),
    };

    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(76, 194, 255, 44);
    visuals.selection.stroke = Stroke::new(1.0_f32, Palette::ACCENT);

    visuals.widgets.noninteractive.bg_fill = Palette::BG_PANEL;
    visuals.widgets.noninteractive.weak_bg_fill = Palette::BG_CARD;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, Palette::BORDER_SUBTLE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, Palette::TEXT_SECONDARY);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(6);

    visuals.widgets.inactive.bg_fill = Palette::BG_ELEVATED;
    visuals.widgets.inactive.weak_bg_fill = Palette::BG_CARD;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, Palette::BORDER_SUBTLE);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, Palette::TEXT_PRIMARY);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(6);

    visuals.widgets.hovered.bg_fill = Palette::BG_HOVER;
    visuals.widgets.hovered.weak_bg_fill = Palette::BG_ELEVATED;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Palette::BORDER_STRONG);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Palette::TEXT_PRIMARY);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(6);
    visuals.widgets.hovered.expansion = 0.0;

    visuals.widgets.active.bg_fill = Color32::from_rgba_unmultiplied(76, 194, 255, 52);
    visuals.widgets.active.weak_bg_fill = Palette::BG_HOVER;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, Palette::ACCENT);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.active.corner_radius = CornerRadius::same(6);
    visuals.widgets.active.expansion = 0.0;

    visuals.widgets.open.bg_fill = Palette::BG_HOVER;
    visuals.widgets.open.weak_bg_fill = Palette::BG_ELEVATED;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, Palette::ACCENT);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, Palette::TEXT_PRIMARY);
    visuals.widgets.open.corner_radius = CornerRadius::same(6);

    let mut style = (*ctx.style()).clone();
    style.visuals = visuals;
    style.spacing.item_spacing = egui::vec2(7.0, 6.0);
    style.spacing.button_padding = egui::vec2(9.0, 5.0);
    style.spacing.window_margin = Margin::same(12);
    style.spacing.menu_margin = Margin::same(6);
    style.spacing.indent = 14.0;
    style.spacing.slider_width = 136.0;
    style.spacing.interact_size.y = 26.0;
    style.spacing.scroll = egui::style::ScrollStyle::floating();

    style.text_styles = [
        (TextStyle::Small, FontId::new(11.0, FontFamily::Proportional)),
        (TextStyle::Body, FontId::new(13.0, FontFamily::Proportional)),
        (TextStyle::Button, FontId::new(12.5, FontFamily::Proportional)),
        (TextStyle::Heading, FontId::new(15.5, FontFamily::Proportional)),
        (TextStyle::Monospace, FontId::new(12.0, FontFamily::Monospace)),
    ]
    .into();

    ctx.set_style(style);
}

pub fn mod_key_prefix() -> &'static str {
    if cfg!(target_os = "macos") {
        "⌘"
    } else {
        "Ctrl+"
    }
}
