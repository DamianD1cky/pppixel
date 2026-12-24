use serde::{Deserialize, Serialize};

pub const MAX_GPU_PARTICLES: usize = 32_768;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParticleSimMode {
    #[default]
    LegacyAnalytic,
    GpuStateful,
}

#[inline]
fn default_max_particles() -> u32 {
    1024
}
#[inline]
fn default_drag() -> f32 {
    0.85
}
#[inline]
fn default_wind_sensitivity() -> f32 {
    1.0
}
#[inline]
fn default_restitution() -> f32 {
    0.25
}
#[inline]
fn default_max_bounces() -> u8 {
    2
}
#[inline]
fn default_lift_threshold() -> f32 {
    0.6
}
#[inline]
fn default_tumble_speed() -> f32 {
    3.2
}
#[inline]
fn default_backface_shade_delta() -> f32 {
    -0.18
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParticleShape {
    Cube,
    Streak,
    Ring,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParticleEmitter {
    pub id: u32,
    pub name: String,
    pub preset: String,
    pub pos: [f32; 3],
    pub area: [f32; 3],
    pub count: u32,
    pub lifetime: f32,
    pub velocity: [f32; 3],
    pub spread: f32,
    pub gravity: f32,
    pub size_start: f32,
    pub size_end: f32,
    pub color_start: [f32; 3],
    pub color_end: [f32; 3],
    pub emissive: bool,
    pub shape: ParticleShape,
    pub enabled: bool,
    #[serde(default)]
    pub sim_mode: ParticleSimMode,
    #[serde(default = "default_max_particles")]
    pub max_particles: u32,
    #[serde(default = "default_drag")]
    pub drag: f32,
    #[serde(default = "default_wind_sensitivity")]
    pub wind_sensitivity: f32,
    #[serde(default = "default_restitution")]
    pub restitution: f32,
    #[serde(default = "default_max_bounces")]
    pub max_bounces: u8,
    #[serde(default = "default_lift_threshold")]
    pub lift_threshold: f32,
    #[serde(default = "default_tumble_speed")]
    pub tumble_speed: f32,
    #[serde(default = "default_backface_shade_delta")]
    pub backface_shade_delta: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub palette_ramps: Vec<u8>,
}

impl ParticleEmitter {
    pub fn effective_gpu_quota(&self) -> u32 {
        self.max_particles.clamp(1, MAX_GPU_PARTICLES as u32)
    }

    fn default_v4_fields(sim_mode: ParticleSimMode) -> Self {
        Self {
            id: 0,
            name: String::new(),
            preset: String::new(),
            pos: [0.0, 0.0, 0.0],
            area: [0.5, 0.2, 0.5],
            count: 32,
            lifetime: 1.5,
            velocity: [0.0, 1.0, 0.0],
            spread: 0.4,
            gravity: -2.0,
            size_start: 0.06,
            size_end: 0.02,
            color_start: [1.0, 1.0, 1.0],
            color_end: [0.5, 0.5, 0.5],
            emissive: false,
            shape: ParticleShape::Cube,
            enabled: true,
            sim_mode,
            max_particles: default_max_particles(),
            drag: default_drag(),
            wind_sensitivity: default_wind_sensitivity(),
            restitution: default_restitution(),
            max_bounces: default_max_bounces(),
            lift_threshold: default_lift_threshold(),
            tumble_speed: default_tumble_speed(),
            backface_shade_delta: default_backface_shade_delta(),
            palette_ramps: Vec::new(),
        }
    }

    pub fn from_preset(id: u32, preset: &str, pos: [f32; 3]) -> Self {
        let base = Self::default_v4_fields(ParticleSimMode::LegacyAnalytic);
        match preset {
            "magic" => Self {
                id,
                name: "✨ 魔力星尘".to_string(),
                preset: "magic".to_string(),
                pos,
                area: [0.55, 0.25, 0.55],
                count: 42,
                lifetime: 1.9,
                velocity: [0.0, 0.95, 0.0],
                spread: 0.45,
                gravity: 0.12,
                size_start: 0.075,
                size_end: 0.018,
                color_start: [0.38, 0.94, 1.0],
                color_end: [0.76, 0.42, 1.0],
                emissive: true,
                shape: ParticleShape::Cube,
                enabled: true,
                ..base
            },
            "rain" => Self {
                id,
                name: "🌧 像素细雨".to_string(),
                preset: "rain".to_string(),
                pos: [pos[0], pos[1].max(5.5), pos[2]],
                area: [7.5, 1.2, 7.5],
                count: 110,
                lifetime: 0.95,
                velocity: [-0.9, -7.2, 0.2],
                spread: 0.35,
                gravity: -2.0,
                size_start: 0.032,
                size_end: 0.028,
                color_start: [0.68, 0.86, 1.0],
                color_end: [0.42, 0.66, 0.92],
                emissive: true,
                shape: ParticleShape::Streak,
                enabled: true,
                ..base
            },
            "snow" => Self {
                id,
                name: "❄️ 像素飘雪".to_string(),
                preset: "snow".to_string(),
                pos: [pos[0], pos[1].max(5.2), pos[2]],
                area: [8.0, 1.0, 8.0],
                count: 96,
                lifetime: 3.4,
                velocity: [0.35, -1.35, 0.18],
                spread: 0.55,
                gravity: 0.0,
                size_start: 0.062,
                size_end: 0.035,
                color_start: [0.95, 0.98, 1.0],
                color_end: [0.72, 0.86, 0.98],
                emissive: false,
                shape: ParticleShape::Cube,
                enabled: true,
                ..base
            },
            "ripple" => Self {
                id,
                name: "💧 水面涟漪".to_string(),
                preset: "ripple".to_string(),
                pos: [pos[0], pos[1].max(0.22), pos[2]],
                area: [0.85, 0.02, 2.2],
                count: 14,
                lifetime: 2.1,
                velocity: [0.0, 0.0, 0.0],
                spread: 0.0,
                gravity: 0.0,
                size_start: 0.09,
                size_end: 0.62,
                color_start: [0.72, 0.96, 1.0],
                color_end: [0.22, 0.58, 0.78],
                emissive: true,
                shape: ParticleShape::Ring,
                enabled: true,
                ..base
            },
            "sparks" => Self {
                id,
                name: "⚡ 锻造火星".to_string(),
                preset: "sparks".to_string(),
                pos,
                area: [0.28, 0.12, 0.28],
                count: 48,
                lifetime: 1.05,
                velocity: [0.0, 3.2, 0.0],
                spread: 1.9,
                gravity: -6.4,
                size_start: 0.06,
                size_end: 0.018,
                color_start: [1.0, 0.92, 0.42],
                color_end: [1.0, 0.34, 0.12],
                emissive: true,
                shape: ParticleShape::Streak,
                enabled: true,
                ..base
            },
            "leaves" | "petals" => Self {
                id,
                name: if preset == "petals" {
                    "🌸 像素花瓣".to_string()
                } else {
                    "🍃 像素落叶".to_string()
                },
                preset: preset.to_string(),
                pos: [pos[0], pos[1].max(2.4), pos[2]],
                area: [6.0, 1.5, 6.0],
                count: 64,
                lifetime: 6.5,
                velocity: [0.25, -0.55, 0.1],
                spread: 0.45,
                gravity: -1.1,
                size_start: 0.08,
                size_end: 0.07,
                color_start: if preset == "petals" { [0.98, 0.72, 0.82] } else { [0.85, 0.48, 0.22] },
                color_end: if preset == "petals" { [0.90, 0.50, 0.65] } else { [0.62, 0.28, 0.14] },
                emissive: false,
                shape: ParticleShape::Cube,
                enabled: true,
                sim_mode: ParticleSimMode::GpuStateful,
                max_particles: 2048,
                drag: 1.4,
                wind_sensitivity: 1.4,
                palette_ramps: vec![3, 6, 7],
                ..base
            },
            _ => Self {
                id,
                name: "🔥 像素火焰".to_string(),
                preset: "fire".to_string(),
                pos,
                area: [0.26, 0.08, 0.26],
                count: 46,
                lifetime: 1.15,
                velocity: [0.0, 1.75, 0.0],
                spread: 0.48,
                gravity: 0.55,
                size_start: 0.105,
                size_end: 0.022,
                color_start: [1.0, 0.88, 0.34],
                color_end: [0.92, 0.24, 0.10],
                emissive: true,
                shape: ParticleShape::Cube,
                enabled: true,
                ..base
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v3_emitter_json_defaults_to_legacy_and_quota_clamps() {
        let v3_json = r#"{
            "id": 7,
            "name": "legacy fire",
            "preset": "fire",
            "pos": [1.0, 0.5, 2.0],
            "area": [0.3, 0.1, 0.3],
            "count": 40,
            "lifetime": 1.2,
            "velocity": [0.0, 1.5, 0.0],
            "spread": 0.4,
            "gravity": 0.5,
            "size_start": 0.1,
            "size_end": 0.02,
            "color_start": [1.0, 0.8, 0.3],
            "color_end": [0.9, 0.2, 0.1],
            "emissive": true,
            "shape": "cube",
            "enabled": true
        }"#;
        let em: ParticleEmitter = serde_json::from_str(v3_json).unwrap();
        assert_eq!(em.sim_mode, ParticleSimMode::LegacyAnalytic);
        assert_eq!(em.effective_gpu_quota(), 1024);

        let mut huge = ParticleEmitter::from_preset(8, "leaves", [0.0, 2.0, 0.0]);
        huge.max_particles = 500_000;
        assert_eq!(huge.effective_gpu_quota(), MAX_GPU_PARTICLES as u32);
    }
}
