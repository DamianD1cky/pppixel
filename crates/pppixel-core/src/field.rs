use glam::Vec2;
use serde::{Deserialize, Serialize};

pub const MAX_FIELD_KERNELS: usize = 32;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindFieldConfig {
    pub enabled: bool,
    pub origin_xy: [f32; 2],
    pub direction_xy: [f32; 2],
    pub base_strength: f32,
    pub wave_speed: f32,
    pub gust_amp: f32,
    pub gust_freq: f32,
}

impl Default for WindFieldConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            origin_xy: [0.0, 0.0],
            direction_xy: [0.92, 0.39],
            base_strength: 0.65,
            wave_speed: 5.5,
            gust_amp: 0.28,
            gust_freq: 1.35,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldKernelKind {
    DirectionalPush,
    WakeVortex,
    RadialImpulse,
    TurbulenceZone,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldKernel25D {
    pub kind: FieldKernelKind,
    pub pos_xy: [f32; 2],
    pub dir_xy: [f32; 2],
    pub radius: f32,
    pub strength: f32,
    pub birth_time: f32,
    pub lifetime: f32,
}

impl FieldKernel25D {
    pub fn is_alive(&self, time_sec: f32) -> bool {
        if self.lifetime <= 0.0 {
            return true;
        }
        let age = time_sec - self.birth_time;
        age >= 0.0 && age < self.lifetime
    }

    pub fn eval(&self, sample_xy: Vec2, time_sec: f32) -> Vec2 {
        if !self.is_alive(time_sec) || self.radius <= 1e-4 {
            return Vec2::ZERO;
        }
        let center = Vec2::from_array(self.pos_xy);
        let delta = sample_xy - center;
        let dist = delta.length();
        if dist >= self.radius {
            return Vec2::ZERO;
        }
        let falloff = (1.0 - dist / self.radius).powi(2);
        let age_fade = if self.lifetime > 0.0 {
            (1.0 - ((time_sec - self.birth_time) / self.lifetime).clamp(0.0, 1.0)).max(0.0)
        } else {
            1.0
        };
        let weight = self.strength * falloff * age_fade;
        match self.kind {
            FieldKernelKind::DirectionalPush => {
                Vec2::from_array(self.dir_xy).normalize_or_zero() * weight
            }
            FieldKernelKind::WakeVortex => {
                if dist < 1e-4 {
                    Vec2::ZERO
                } else {
                    Vec2::new(-delta.y / dist, delta.x / dist) * weight
                }
            }
            FieldKernelKind::RadialImpulse => {
                if dist < 1e-4 {
                    Vec2::ZERO
                } else {
                    (delta / dist) * weight
                }
            }
            FieldKernelKind::TurbulenceZone => {
                let phase = sample_xy.x * 2.1 + sample_xy.y * 1.7 + time_sec * 4.5;
                Vec2::new(phase.sin(), (phase * 1.37).cos()) * weight
            }
        }
    }
}

/// Deterministic traveling wind wave shared identically by CPU gameplay and WGSL shaders.
pub fn eval_wind_2d(
    cfg: &WindFieldConfig,
    kernels: &[FieldKernel25D],
    pos_xy: Vec2,
    time_sec: f32,
) -> Vec2 {
    let mut force = Vec2::ZERO;
    if cfg.enabled {
        let dir = Vec2::from_array(cfg.direction_xy).normalize_or_zero();
        let origin = Vec2::from_array(cfg.origin_xy);
        let along = (pos_xy - origin).dot(dir);
        let phase = (along - time_sec * cfg.wave_speed) * cfg.gust_freq;
        let mag = cfg.base_strength + cfg.gust_amp * phase.sin();
        force += dir * mag;
    }
    for kernel in kernels.iter().take(MAX_FIELD_KERNELS) {
        force += kernel.eval(pos_xy, time_sec);
    }
    force
}
