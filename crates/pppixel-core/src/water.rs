use std::f32::consts::TAU;

use glam::Vec2;
use serde::{Deserialize, Serialize};

use crate::World;

pub const MAX_GERSTNER_WAVES: usize = 4;
pub const MAX_ACTIVE_RIPPLES: usize = 16;
pub const MAX_BUOYANCY_BODIES: usize = 64;
pub const MAX_BUOYANCY_TILT_DEG: f32 = 25.0;

#[inline]
fn default_true() -> bool {
    true
}

#[inline]
fn default_water_level() -> f32 {
    0.16
}

#[inline]
fn default_caustic_intensity() -> f32 {
    0.42
}

#[inline]
fn default_reflection_vertical_scale() -> f32 {
    0.62
}

#[inline]
fn default_reflection_intensity() -> f32 {
    0.85
}

#[inline]
fn default_foam_shore_width() -> f32 {
    0.22
}

#[inline]
fn default_gerstner_waves() -> Vec<GerstnerWave> {
    vec![
        GerstnerWave {
            dir_xz: [0.85, 0.52],
            amplitude: 0.045,
            wavelength: 3.4,
            steepness: 0.35,
            speed: 0.95,
        },
        GerstnerWave {
            dir_xz: [-0.45, 0.89],
            amplitude: 0.028,
            wavelength: 2.1,
            steepness: 0.28,
            speed: 1.25,
        },
        GerstnerWave {
            dir_xz: [0.32, -0.94],
            amplitude: 0.016,
            wavelength: 1.35,
            steepness: 0.22,
            speed: 1.55,
        },
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GerstnerWave {
    pub dir_xz: [f32; 2],
    pub amplitude: f32,
    pub wavelength: f32,
    pub steepness: f32,
    pub speed: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReactiveSurfaceConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_water_level")]
    pub water_level_y: f32,
    #[serde(default = "default_caustic_intensity")]
    pub caustic_intensity: f32,
    #[serde(default = "default_reflection_vertical_scale")]
    pub reflection_vertical_scale: f32,
    #[serde(default = "default_reflection_intensity")]
    pub reflection_intensity: f32,
    #[serde(default = "default_foam_shore_width")]
    pub foam_shore_width: f32,
    #[serde(default = "default_gerstner_waves")]
    pub waves: Vec<GerstnerWave>,
}

impl Default for ReactiveSurfaceConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            water_level_y: default_water_level(),
            caustic_intensity: default_caustic_intensity(),
            reflection_vertical_scale: default_reflection_vertical_scale(),
            reflection_intensity: default_reflection_intensity(),
            foam_shore_width: default_foam_shore_width(),
            waves: default_gerstner_waves(),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct RippleImpulse {
    pub pos_xz: [f32; 2],
    #[serde(default)]
    pub age: f32,
    pub amplitude: f32,
    pub radius: f32,
    #[serde(default = "default_ripple_speed")]
    pub speed: f32,
    #[serde(default = "default_ripple_decay")]
    pub decay: f32,
}

#[inline]
fn default_ripple_speed() -> f32 {
    1.8
}

#[inline]
fn default_ripple_decay() -> f32 {
    1.1
}

#[inline]
fn default_sample_offsets() -> [[f32; 2]; 4] {
    // [bow, stern, port, starboard]
    [[0.0, 0.55], [0.0, -0.55], [-0.35, 0.0], [0.35, 0.0]]
}

#[inline]
fn default_heave_stiffness() -> f32 {
    18.0
}

#[inline]
fn default_tilt_stiffness() -> f32 {
    16.0
}

#[inline]
fn default_buoyancy_damping() -> f32 {
    4.2
}

#[inline]
fn default_max_tilt() -> f32 {
    18.0
}

#[inline]
fn default_splash_vel() -> f32 {
    0.35
}

#[inline]
fn default_ripple_amp() -> f32 {
    0.03
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuoyancyBody {
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Sample points in local entity XZ space: `[0]=bow, [1]=stern, [2]=port, [3]=starboard`.
    #[serde(default = "default_sample_offsets")]
    pub sample_offsets_xz: [[f32; 2]; 4],
    #[serde(default)]
    pub buoyancy_offset_y: f32,
    #[serde(default = "default_heave_stiffness")]
    pub heave_stiffness: f32,
    #[serde(default = "default_tilt_stiffness")]
    pub tilt_stiffness: f32,
    #[serde(default = "default_buoyancy_damping")]
    pub damping: f32,
    #[serde(default = "default_max_tilt")]
    pub max_tilt_deg: f32,
    #[serde(default = "default_splash_vel")]
    pub splash_vel_threshold: f32,
    #[serde(default = "default_ripple_amp")]
    pub ripple_amplitude: f32,
}

impl Default for BuoyancyBody {
    fn default() -> Self {
        Self {
            enabled: true,
            sample_offsets_xz: default_sample_offsets(),
            buoyancy_offset_y: 0.0,
            heave_stiffness: default_heave_stiffness(),
            tilt_stiffness: default_tilt_stiffness(),
            damping: default_buoyancy_damping(),
            max_tilt_deg: default_max_tilt(),
            splash_vel_threshold: default_splash_vel(),
            ripple_amplitude: default_ripple_amp(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct BuoyancyState {
    pub vy: f32,
    pub vpitch: f32,
    pub vroll: f32,
}

pub fn push_ripple(ripples: &mut Vec<RippleImpulse>, impulse: RippleImpulse) {
    let clamped = RippleImpulse {
        pos_xz: impulse.pos_xz,
        age: impulse.age.max(0.0),
        amplitude: impulse.amplitude.clamp(-0.25, 0.25),
        radius: impulse.radius.clamp(0.15, 6.0),
        speed: impulse.speed.clamp(0.2, 8.0),
        decay: impulse.decay.clamp(0.25, 8.0),
    };
    if ripples.len() >= MAX_ACTIVE_RIPPLES {
        ripples.remove(0);
    }
    ripples.push(clamped);
}

/// Exact analytic water surface height shared between CPU buoyancy and Pass 2 WGSL.
pub fn eval_water_height(
    cfg: &ReactiveSurfaceConfig,
    ripples: &[RippleImpulse],
    x: f32,
    z: f32,
    time: f32,
) -> f32 {
    let mut h = cfg.water_level_y;
    for w in cfg.waves.iter().take(MAX_GERSTNER_WAVES) {
        let d = Vec2::new(w.dir_xz[0], w.dir_xz[1]);
        let dir = if d.length_squared() > 1e-6 {
            d.normalize()
        } else {
            Vec2::X
        };
        let k = TAU / w.wavelength.max(0.25);
        let theta = k * (dir.x * x + dir.y * z) - w.speed * k * time;
        h += w.amplitude * theta.sin();
    }
    for r in ripples.iter().take(MAX_ACTIVE_RIPPLES) {
        let dx = x - r.pos_xz[0];
        let dz = z - r.pos_xz[1];
        let dist = (dx * dx + dz * dz).sqrt();
        let front = r.age * r.speed;
        let rad = r.radius.max(0.15);
        let delta = dist - front;
        let env = (-r.age * r.decay.max(0.25)).exp() * (-(delta / rad) * (delta / rad)).exp();
        h += r.amplitude * env * (delta * TAU / rad).cos();
    }
    h
}

pub fn step_water_and_buoyancy(world: &mut World, dt: f32) {
    if dt <= 0.0 {
        return;
    }
    for r in &mut world.ripples {
        r.age += dt;
    }
    world
        .ripples
        .retain(|r| r.age <= 4.0 / r.decay.max(0.25));
    if world.ripples.len() > MAX_ACTIVE_RIPPLES {
        let excess = world.ripples.len() - MAX_ACTIVE_RIPPLES;
        world.ripples.drain(0..excess);
    }
    if !world.water_surface.enabled {
        return;
    }

    let mut body_indices: Vec<(u32, usize)> = world
        .entities
        .iter()
        .enumerate()
        .filter_map(|(idx, ent)| {
            if !ent.active {
                return None;
            }
            let b = ent.buoyancy.as_ref()?;
            if b.enabled {
                Some((ent.id, idx))
            } else {
                None
            }
        })
        .collect();
    body_indices.sort_by_key(|(id, _)| *id);
    body_indices.truncate(MAX_BUOYANCY_BODIES);

    let time = world.time;
    let mut new_ripples = Vec::new();

    for (_, idx) in body_indices {
        let Some(body) = world.entities[idx].buoyancy.clone() else {
            continue;
        };
        let ent = &mut world.entities[idx];
        let yaw = ent.yaw_deg.to_radians();
        let cy = yaw.cos();
        let sy = yaw.sin();
        let scale = ent.scale.max(0.05);

        let mut heights = [0.0f32; 4];
        for (s_idx, off) in body.sample_offsets_xz.iter().enumerate() {
            let lx = off[0] * scale;
            let lz = off[1] * scale;
            let wx = ent.pos[0] + lx * cy + lz * sy;
            let wz = ent.pos[2] - lx * sy + lz * cy;
            heights[s_idx] = eval_water_height(&world.water_surface, &world.ripples, wx, wz, time);
        }

        let avg_h = 0.25 * (heights[0] + heights[1] + heights[2] + heights[3]) + body.buoyancy_offset_y;
        let bow_stern_span = ((body.sample_offsets_xz[0][0] - body.sample_offsets_xz[1][0]).hypot(
            body.sample_offsets_xz[0][1] - body.sample_offsets_xz[1][1],
        ) * scale)
            .max(0.2);
        let port_stbd_span = ((body.sample_offsets_xz[3][0] - body.sample_offsets_xz[2][0]).hypot(
            body.sample_offsets_xz[3][1] - body.sample_offsets_xz[2][1],
        ) * scale)
            .max(0.2);

        let tilt_cap = body.max_tilt_deg.clamp(0.0, MAX_BUOYANCY_TILT_DEG);
        let target_pitch = ((heights[1] - heights[0]) / bow_stern_span)
            .atan()
            .to_degrees()
            .clamp(-tilt_cap, tilt_cap);
        let target_roll = ((heights[2] - heights[3]) / port_stbd_span)
            .atan()
            .to_degrees()
            .clamp(-tilt_cap, tilt_cap);

        let damp = body.damping.clamp(0.5, 25.0);
        let k_heave = body.heave_stiffness.clamp(1.0, 80.0);
        let k_tilt = body.tilt_stiffness.clamp(1.0, 80.0);

        let ay = (avg_h - ent.pos[1]) * k_heave - ent.buoyancy_state.vy * damp;
        ent.buoyancy_state.vy = (ent.buoyancy_state.vy + ay * dt).clamp(-6.0, 6.0);
        ent.pos[1] += ent.buoyancy_state.vy * dt;

        let ap = (target_pitch - ent.pitch_deg) * k_tilt - ent.buoyancy_state.vpitch * damp;
        ent.buoyancy_state.vpitch = (ent.buoyancy_state.vpitch + ap * dt).clamp(-180.0, 180.0);
        ent.pitch_deg = (ent.pitch_deg + ent.buoyancy_state.vpitch * dt).clamp(-tilt_cap, tilt_cap);

        let ar = (target_roll - ent.roll_deg) * k_tilt - ent.buoyancy_state.vroll * damp;
        ent.buoyancy_state.vroll = (ent.buoyancy_state.vroll + ar * dt).clamp(-180.0, 180.0);
        ent.roll_deg = (ent.roll_deg + ent.buoyancy_state.vroll * dt).clamp(-tilt_cap, tilt_cap);

        if body.splash_vel_threshold > 0.0
            && ent.buoyancy_state.vy.abs() > body.splash_vel_threshold
            && body.ripple_amplitude.abs() > 1e-4
        {
            new_ripples.push(RippleImpulse {
                pos_xz: [ent.pos[0], ent.pos[2]],
                age: 0.0,
                amplitude: body.ripple_amplitude,
                radius: 0.55 * scale.clamp(0.5, 2.5),
                speed: 1.8,
                decay: 1.25,
            });
        }
    }

    for r in new_ripples {
        push_ripple(&mut world.ripples, r);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{VoxelPrefab, FIXED_PHYSICS_DT};

    #[test]
    fn buoyancy_4_point_deterministic_and_tilt_clamped_25_deg() {
        let make_world = || {
            let mut w = World::template_arpg();
            w.water_surface.enabled = true;
            w.water_surface.waves[0].amplitude = 0.25;
            let id = w.add_entity(
                "boat",
                VoxelPrefab::Crate,
                8.0,
                8.0,
                0.0,
                1.0,
                "boat",
            );
            if let Some(ent) = w.entities.iter_mut().find(|e| e.id == id) {
                ent.body_type = "kinematic".to_string();
                ent.buoyancy = Some(BuoyancyBody {
                    max_tilt_deg: 60.0, // must clamp to 25.0
                    ..BuoyancyBody::default()
                });
            }
            (w, id)
        };

        let (mut w1, id1) = make_world();
        let (mut w2, id2) = make_world();
        for _ in 0..300 {
            w1.time += FIXED_PHYSICS_DT;
            w1.step_fixed(FIXED_PHYSICS_DT);
            w2.time += FIXED_PHYSICS_DT;
            w2.step_fixed(FIXED_PHYSICS_DT);
        }
        let e1 = w1.entities.iter().find(|e| e.id == id1).unwrap();
        let e2 = w2.entities.iter().find(|e| e.id == id2).unwrap();
        assert_eq!(e1.pos[1].to_bits(), e2.pos[1].to_bits());
        assert_eq!(e1.pitch_deg.to_bits(), e2.pitch_deg.to_bits());
        assert_eq!(e1.roll_deg.to_bits(), e2.roll_deg.to_bits());
        assert!(e1.pitch_deg.abs() <= MAX_BUOYANCY_TILT_DEG + 1e-4);
        assert!(e1.roll_deg.abs() <= MAX_BUOYANCY_TILT_DEG + 1e-4);

        let mut w_many = World::template_arpg();
        w_many.water_surface.enabled = true;
        w_many.water_surface.waves[0].amplitude = 0.22;
        let mut ids = Vec::new();
        for i in 0..72 {
            let eid = w_many.add_entity(format!("b_{i}"), VoxelPrefab::Crate, 8.0, 8.0, 0.0, 1.0, "boat");
            if let Some(ent) = w_many.entities.iter_mut().find(|e| e.id == eid) {
                ent.body_type = "kinematic".to_string();
                ent.pos[1] = 2.0;
                ent.buoyancy = Some(BuoyancyBody::default());
            }
            ids.push(eid);
        }
        w_many.time += FIXED_PHYSICS_DT;
        w_many.step_fixed(FIXED_PHYSICS_DT);
        let first = w_many.entities.iter().find(|e| e.id == ids[0]).unwrap();
        let overflow = w_many.entities.iter().find(|e| e.id == ids[71]).unwrap();
        assert!(first.pos[1] < 2.0);
        assert!((overflow.pos[1] - 2.0).abs() < 1e-6);
    }

    #[test]
    fn gerstner_4_wave_and_16_ripple_ring_quotas() {
        let mut cfg = ReactiveSurfaceConfig::default();
        for _ in 0..10 {
            cfg.waves.push(GerstnerWave {
                dir_xz: [1.0, 0.0],
                amplitude: 0.05,
                wavelength: 2.0,
                steepness: 0.2,
                speed: 1.0,
            });
        }
        let mut cfg4 = cfg.clone();
        cfg4.waves.truncate(MAX_GERSTNER_WAVES);
        let h_many = eval_water_height(&cfg, &[], 3.0, 4.0, 1.5);
        let h_four = eval_water_height(&cfg4, &[], 3.0, 4.0, 1.5);
        assert!((h_many - h_four).abs() < 1e-6);

        let mut ripples = Vec::new();
        for i in 0..32 {
            push_ripple(
                &mut ripples,
                RippleImpulse {
                    pos_xz: [i as f32, 0.0],
                    age: 0.0,
                    amplitude: 0.05,
                    radius: 0.6,
                    speed: 1.8,
                    decay: 1.0,
                },
            );
        }
        assert_eq!(ripples.len(), MAX_ACTIVE_RIPPLES);
        assert!((ripples[0].pos_xz[0] - 16.0).abs() < 1e-5);
    }
}
