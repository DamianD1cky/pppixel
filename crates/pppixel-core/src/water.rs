use std::f32::consts::TAU;

use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

pub const MAX_GERSTNER_WAVES: usize = 4;
pub const MAX_ACTIVE_RIPPLES: usize = 32;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OceanSurfaceConfig {
    /// World-space texel size (meters) for voxel-matched pixel-art ocean sampling (`0.0` = continuous).
    pub pixel_grid_size: f32,
    /// 4x4 Bayer ordered dithering strength (`0.0` = flat bands, `1.0` = default pixel-art dither).
    pub dither_strength: f32,
    /// Final ocean palette quantization step count (`0.0` = continuous, default `28.0`).
    pub palette_steps: f32,
    /// Shallow-to-deep bathymetry band count (`0.0` = continuous, default `18.0`).
    pub bathy_steps: f32,
    /// Distance in world meters between rolling open-ocean breaker fronts (default `6.1`).
    pub wave_period: f32,
    /// Duration in seconds of one rolling wave cycle for seamless looping (default `4.5`).
    pub wave_cycle_sec: f32,
    /// Shore-crashing surf tongue, recoil lace foam & splash spray multiplier (`0.0` = calm, default `1.0`).
    pub shore_crash_strength: f32,
    /// Max vertical wave splash climb height (meters) on stone seawalls, pilings & hulls (default `0.36`).
    pub wall_splash_height: f32,
}

impl Default for OceanSurfaceConfig {
    fn default() -> Self {
        Self {
            pixel_grid_size: 0.048,
            dither_strength: 1.0,
            palette_steps: 28.0,
            bathy_steps: 18.0,
            wave_period: 6.1,
            wave_cycle_sec: 4.5,
            shore_crash_strength: 1.0,
            wall_splash_height: 0.36,
        }
    }
}

impl OceanSurfaceConfig {
    /// Returns finite, GPU-safe clamped values preventing division-by-zero in WGSL.
    pub fn sanitized(&self) -> Self {
        let sanitize = |val: f32, fallback: f32, lo: f32, hi: f32| {
            if val.is_finite() {
                val.clamp(lo, hi)
            } else {
                fallback
            }
        };
        let def = Self::default();
        Self {
            pixel_grid_size: sanitize(self.pixel_grid_size, def.pixel_grid_size, 0.0, 0.5),
            dither_strength: sanitize(self.dither_strength, def.dither_strength, 0.0, 1.5),
            palette_steps: sanitize(self.palette_steps, def.palette_steps, 0.0, 128.0),
            bathy_steps: sanitize(self.bathy_steps, def.bathy_steps, 0.0, 64.0),
            wave_period: sanitize(self.wave_period, def.wave_period, 1.0, 40.0),
            wave_cycle_sec: sanitize(self.wave_cycle_sec, def.wave_cycle_sec, 0.5, 30.0),
            shore_crash_strength: sanitize(
                self.shore_crash_strength,
                def.shore_crash_strength,
                0.0,
                2.5,
            ),
            wall_splash_height: sanitize(self.wall_splash_height, def.wall_splash_height, 0.0, 1.2),
        }
    }
}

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
    #[serde(default)]
    pub ocean: OceanSurfaceConfig,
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
            ocean: OceanSurfaceConfig::default(),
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
