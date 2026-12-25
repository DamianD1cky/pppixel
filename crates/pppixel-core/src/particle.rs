use serde::{Deserialize, Serialize};

use crate::spatial::WorldPos25D;

/// Visual-only decorative 2.5D GPU particle emitter descriptor.
/// Strictly forbidden from writing back into `SimWorld`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParticleEmitter25D {
    pub name: String,
    pub pos: WorldPos25D,
    pub rate_per_sec: f32,
    pub lifetime_sec: f32,
    pub initial_vel: [f32; 3],
    pub spread_vel: [f32; 3],
    pub gravity_z: f32,
    pub wind_response: f32,
    pub collide_height_mask: bool,
    pub color_start_rgba: [u8; 4],
    pub color_end_rgba: [u8; 4],
    pub size_px: u8,
    pub emissive: bool,
}

impl Default for ParticleEmitter25D {
    fn default() -> Self {
        Self {
            name: "ember_sparks".to_string(),
            pos: WorldPos25D::ZERO,
            rate_per_sec: 24.0,
            lifetime_sec: 1.2,
            initial_vel: [0.0, 0.0, 1.4],
            spread_vel: [0.6, 0.4, 0.5],
            gravity_z: -2.2,
            wind_response: 0.75,
            collide_height_mask: true,
            color_start_rgba: [255, 198, 92, 255],
            color_end_rgba: [180, 56, 24, 0],
            size_px: 2,
            emissive: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParticleBurst25D {
    pub pos: WorldPos25D,
    pub count: u16,
    pub speed: f32,
    pub color_rgba: [u8; 4],
    pub emissive: bool,
}
