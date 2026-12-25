use std::f32::consts::TAU;

use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

pub const MAX_GERSTNER_WAVES: usize = 4;
pub const MAX_ACTIVE_RIPPLES: usize = 32;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GerstnerWave {
    pub dir_xy: [f32; 2],
    pub amplitude: f32,
    pub wavelength: f32,
    pub steepness: f32,
    pub speed: f32,
}

pub fn default_gerstner_waves() -> Vec<GerstnerWave> {
    vec![
        GerstnerWave {
            dir_xy: [0.85, 0.52],
            amplitude: 0.045,
            wavelength: 3.4,
            steepness: 0.35,
            speed: 0.95,
        },
        GerstnerWave {
            dir_xy: [-0.45, 0.89],
            amplitude: 0.028,
            wavelength: 2.1,
            steepness: 0.28,
            speed: 1.25,
        },
        GerstnerWave {
            dir_xy: [0.32, -0.95],
            amplitude: 0.016,
            wavelength: 1.35,
            steepness: 0.22,
            speed: 1.55,
        },
    ]
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WaterRipple {
    pub origin_xy: [f32; 2],
    pub birth_time: f32,
    pub amplitude: f32,
    pub wavelength: f32,
    pub speed: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WaterZone25D {
    pub name: String,
    pub min_xy: [f32; 2],
    pub max_xy: [f32; 2],
    pub water_z: f32,
    pub deep_color_rgb: [f32; 3],
    pub shallow_color_rgb: [f32; 3],
    pub reflection_intensity: f32,
    pub reflection_vertical_scale: f32,
    pub foam_shore_width: f32,
    pub waves: Vec<GerstnerWave>,
}

impl Default for WaterZone25D {
    fn default() -> Self {
        Self {
            name: "harbor_water".to_string(),
            min_xy: [0.0, 0.0],
            max_xy: [16.0, 16.0],
            water_z: 0.15,
            deep_color_rgb: [0.07, 0.16, 0.26],
            shallow_color_rgb: [0.16, 0.34, 0.42],
            reflection_intensity: 0.82,
            reflection_vertical_scale: 0.65,
            foam_shore_width: 0.22,
            waves: default_gerstner_waves(),
        }
    }
}

impl WaterZone25D {
    pub fn contains_xy(&self, xy: Vec2) -> bool {
        xy.x >= self.min_xy[0]
            && xy.x <= self.max_xy[0]
            && xy.y >= self.min_xy[1]
            && xy.y <= self.max_xy[1]
    }
}

/// Deterministic analytic 2.5D water elevation shared between CPU physics and WGSL SSR pass.
pub fn eval_water_height(
    zone: &WaterZone25D,
    ripples: &[WaterRipple],
    pos_xy: Vec2,
    time_sec: f32,
) -> f32 {
    let mut z = zone.water_z;
    for wave in zone.waves.iter().take(MAX_GERSTNER_WAVES) {
        let dir = Vec2::from_array(wave.dir_xy).normalize_or_zero();
        let k = TAU / wave.wavelength.max(0.25);
        let phase = k * (dir.dot(pos_xy) - wave.speed * time_sec);
        z += wave.amplitude * phase.sin();
    }
    for ripple in ripples.iter().take(MAX_ACTIVE_RIPPLES) {
        let age = time_sec - ripple.birth_time;
        if age < 0.0 || age > 4.0 {
            continue;
        }
        let dist = pos_xy.distance(Vec2::from_array(ripple.origin_xy));
        let ring_front = age * ripple.speed;
        let band = (dist - ring_front).abs();
        let envelope = (-band * 2.2).exp() * (-age * 0.85).exp();
        let k = TAU / ripple.wavelength.max(0.2);
        z += ripple.amplitude * envelope * (k * (dist - ring_front)).cos();
    }
    z
}

/// Analytic central-difference surface normal for water SSR perturbation.
pub fn eval_water_normal(
    zone: &WaterZone25D,
    ripples: &[WaterRipple],
    pos_xy: Vec2,
    time_sec: f32,
) -> Vec3 {
    const EPS: f32 = 0.08;
    let hx0 = eval_water_height(zone, ripples, pos_xy - Vec2::new(EPS, 0.0), time_sec);
    let hx1 = eval_water_height(zone, ripples, pos_xy + Vec2::new(EPS, 0.0), time_sec);
    let hy0 = eval_water_height(zone, ripples, pos_xy - Vec2::new(0.0, EPS), time_sec);
    let hy1 = eval_water_height(zone, ripples, pos_xy + Vec2::new(0.0, EPS), time_sec);
    let dh_dx = (hx1 - hx0) / (2.0 * EPS);
    let dh_dy = (hy1 - hy0) / (2.0 * EPS);
    Vec3::new(-dh_dx, -dh_dy, 1.0).normalize_or_zero()
}
