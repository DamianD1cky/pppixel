use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::{EngineError, EngineResult, ErrorStage};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimeOfDay {
    #[default]
    Day,
    Dusk,
    Night,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MaterialResponse {
    pub name: String,
    pub roughness: f32,
    pub specular_strength: f32,
    /// 0 = smooth continuous lighting (Feed-the-Kraken style), 3..=6 = posterized pixel shading steps.
    pub posterize_steps: u8,
    pub rim_strength: f32,
    /// Linear RGB outer silhouette ink color for this material in HD-2D post-process.
    #[serde(default = "default_outline_color")]
    pub outline_color: [f32; 3],
    /// Sun-facing convex bevel highlight strength (`0.0..=0.5`) for crisp pixel-art edges.
    #[serde(default = "default_edge_highlight")]
    pub edge_highlight: f32,
}

fn default_outline_color() -> [f32; 3] {
    [0.022, 0.012, 0.020]
}

fn default_edge_highlight() -> f32 {
    0.14
}

fn default_semantic_outline_color() -> [f32; 3] {
    [0.96, 0.74, 0.20]
}

impl Default for MaterialResponse {
    fn default() -> Self {
        Self {
            name: "matte".to_string(),
            roughness: 0.85,
            specular_strength: 0.12,
            posterize_steps: 0,
            rim_strength: 0.15,
            outline_color: default_outline_color(),
            edge_highlight: default_edge_highlight(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LightingGrade {
    pub sun_dir: [f32; 3],
    pub sun_color: [f32; 3],
    pub sun_intensity: f32,
    pub ambient_color: [f32; 3],
    pub ambient_intensity: f32,
    pub shadow_tint: [f32; 3],
}

impl LightingGrade {
    pub fn day_default() -> Self {
        Self {
            sun_dir: [-0.45, -0.52, 0.72],
            sun_color: [1.0, 0.95, 0.86],
            sun_intensity: 1.05,
            ambient_color: [0.46, 0.56, 0.72],
            ambient_intensity: 0.42,
            shadow_tint: [0.22, 0.28, 0.42],
        }
    }

    pub fn dusk_default() -> Self {
        Self {
            sun_dir: [-0.72, -0.35, 0.58],
            sun_color: [1.0, 0.62, 0.38],
            sun_intensity: 0.95,
            ambient_color: [0.34, 0.30, 0.52],
            ambient_intensity: 0.38,
            shadow_tint: [0.18, 0.16, 0.34],
        }
    }

    pub fn night_default() -> Self {
        Self {
            sun_dir: [0.35, -0.45, 0.82],
            sun_color: [0.54, 0.68, 0.96],
            sun_intensity: 0.42,
            ambient_color: [0.12, 0.18, 0.30],
            ambient_intensity: 0.34,
            shadow_tint: [0.06, 0.09, 0.18],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StyleDnaV5 {
    pub name: String,
    pub time_of_day: TimeOfDay,
    pub day: LightingGrade,
    pub dusk: LightingGrade,
    pub night: LightingGrade,
    pub materials: BTreeMap<u8, MaterialResponse>,
    pub vram_budget_mib: u32,
    /// Linear RGB outline color used for entities carrying `ENTITY_FLAG_SEMANTIC_OUTLINE`.
    #[serde(default = "default_semantic_outline_color")]
    pub semantic_outline_color: [f32; 3],
    /// Optional scene-wide tonal ramp quantization (`0` = per-material default, `>= 2` = stepped Hi-Bit ramp).
    #[serde(default)]
    pub global_posterize_steps: u8,
}

impl Default for StyleDnaV5 {
    fn default() -> Self {
        let mut materials = BTreeMap::new();
        materials.insert(0, MaterialResponse::default());
        materials.insert(
            1,
            MaterialResponse {
                name: "wood".to_string(),
                roughness: 0.78,
                specular_strength: 0.18,
                posterize_steps: 0,
                rim_strength: 0.12,
                outline_color: [0.042, 0.016, 0.009],
                edge_highlight: 0.16,
            },
        );
        materials.insert(
            2,
            MaterialResponse {
                name: "stone".to_string(),
                roughness: 0.88,
                specular_strength: 0.10,
                posterize_steps: 0,
                rim_strength: 0.10,
                outline_color: [0.016, 0.018, 0.028],
                edge_highlight: 0.18,
            },
        );
        materials.insert(
            3,
            MaterialResponse {
                name: "metal".to_string(),
                roughness: 0.30,
                specular_strength: 0.75,
                posterize_steps: 0,
                rim_strength: 0.38,
                outline_color: [0.014, 0.014, 0.032],
                edge_highlight: 0.26,
            },
        );
        materials.insert(
            4,
            MaterialResponse {
                name: "foliage".to_string(),
                roughness: 0.72,
                specular_strength: 0.16,
                posterize_steps: 4,
                rim_strength: 0.25,
                outline_color: [0.008, 0.024, 0.014],
                edge_highlight: 0.10,
            },
        );
        Self {
            name: "harbor-lantern-v5".to_string(),
            time_of_day: TimeOfDay::Dusk,
            day: LightingGrade::day_default(),
            dusk: LightingGrade::dusk_default(),
            night: LightingGrade::night_default(),
            materials,
            vram_budget_mib: 512,
            semantic_outline_color: default_semantic_outline_color(),
            global_posterize_steps: 0,
        }
    }
}

impl StyleDnaV5 {
    pub fn active_grade(&self) -> &LightingGrade {
        match self.time_of_day {
            TimeOfDay::Day => &self.day,
            TimeOfDay::Dusk => &self.dusk,
            TimeOfDay::Night => &self.night,
        }
    }
}

pub fn parse_hex_rgb(hex: &str) -> EngineResult<[u8; 3]> {
    let trimmed = hex.trim().strip_prefix('#').unwrap_or(hex.trim());
    if trimmed.len() != 6 || !trimmed.is_ascii() {
        return Err(EngineError::Validation {
            stage: ErrorStage::Asset,
            message: format!("expected 6-digit #RRGGBB hex color, got '{hex}'"),
        });
    }
    let parse = |slice: &str| {
        u8::from_str_radix(slice, 16).map_err(|_| EngineError::Validation {
            stage: ErrorStage::Asset,
            message: format!("invalid hex byte '{slice}' in '{hex}'"),
        })
    };
    Ok([
        parse(&trimmed[0..2])?,
        parse(&trimmed[2..4])?,
        parse(&trimmed[4..6])?,
    ])
}

#[inline]
pub fn srgb_u8_to_linear(channel: u8) -> f32 {
    let v = (channel as f32) / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

#[inline]
pub fn linear_to_srgb_u8(linear: f32) -> u8 {
    let clamped = linear.clamp(0.0, 1.0);
    let srgb = if clamped <= 0.003_130_8 {
        clamped * 12.92
    } else {
        1.055 * clamped.powf(1.0 / 2.4) - 0.055
    };
    (srgb.clamp(0.0, 1.0) * 255.0).round() as u8
}

pub fn linear_rgb_to_oklab(rgb: [f32; 3]) -> [f32; 3] {
    let r = rgb[0].max(0.0);
    let g = rgb[1].max(0.0);
    let b = rgb[2].max(0.0);

    let l = 0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b;
    let m = 0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b;
    let s = 0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b;

    let l_ = l.cbrt();
    let m_ = m.cbrt();
    let s_ = s.cbrt();

    [
        0.210_454_26 * l_ + 0.793_617_8 * m_ - 0.004_072_047 * s_,
        1.977_998_5 * l_ - 2.428_592_2 * m_ + 0.450_593_7 * s_,
        0.025_904_037 * l_ + 0.782_771_77 * m_ - 0.808_675_77 * s_,
    ]
}

pub fn srgb_to_oklab(rgb: [u8; 3]) -> [f32; 3] {
    linear_rgb_to_oklab([
        srgb_u8_to_linear(rgb[0]),
        srgb_u8_to_linear(rgb[1]),
        srgb_u8_to_linear(rgb[2]),
    ])
}

#[inline]
pub fn oklab_distance_sq(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dl = a[0] - b[0];
    let da = a[1] - b[1];
    let db = a[2] - b[2];
    dl * dl + da * da + db * db
}
