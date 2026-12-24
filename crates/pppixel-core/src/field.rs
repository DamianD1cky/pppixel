use glam::{EulerRot, Quat, Vec2, Vec3};
use serde::{Deserialize, Serialize};

use crate::World;

pub const MAX_FIELD_KERNELS: usize = 16;

#[inline]
fn default_dir_xz() -> [f32; 2] {
    [1.0, 0.35]
}

#[inline]
fn default_one() -> f32 {
    1.0
}

#[inline]
fn default_wave_speed() -> f32 {
    6.0
}

#[inline]
fn default_gust_freq() -> f32 {
    1.4
}

#[inline]
fn default_true() -> bool {
    true
}

#[inline]
fn default_radius() -> f32 {
    2.5
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpatialFieldConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub origin_xz: [f32; 2],
    #[serde(default = "default_dir_xz")]
    pub direction_xz: [f32; 2],
    #[serde(default = "default_one")]
    pub base_strength: f32,
    #[serde(default = "default_one")]
    pub strength_scale: f32,
    #[serde(default = "default_wave_speed")]
    pub wave_speed: f32,
    #[serde(default)]
    pub gust_amp: f32,
    #[serde(default = "default_gust_freq")]
    pub gust_freq: f32,
}

impl Default for SpatialFieldConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            origin_xz: [0.0, 0.0],
            direction_xz: default_dir_xz(),
            base_strength: 1.0,
            strength_scale: 1.0,
            wave_speed: 6.0,
            gust_amp: 0.45,
            gust_freq: 1.4,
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

impl FieldKernelKind {
    pub fn as_u32(self) -> u32 {
        match self {
            Self::DirectionalPush => 0,
            Self::WakeVortex => 1,
            Self::RadialImpulse => 2,
            Self::TurbulenceZone => 3,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FieldEmitter {
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub kind: FieldKernelKind,
    #[serde(default)]
    pub local_offset: [f32; 3],
    #[serde(default = "default_radius")]
    pub radius: f32,
    #[serde(default = "default_one")]
    pub strength: f32,
    #[serde(default)]
    pub lift: f32,
    #[serde(default)]
    pub swirl: f32,
    #[serde(default = "default_one")]
    pub velocity_scale: f32,
}

impl Default for FieldEmitter {
    fn default() -> Self {
        Self {
            enabled: true,
            kind: FieldKernelKind::WakeVortex,
            local_offset: [0.0, 0.3, -1.0],
            radius: 2.5,
            strength: 2.0,
            lift: 1.8,
            swirl: 2.4,
            velocity_scale: 1.0,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ResolvedFieldKernel {
    pub entity_id: u32,
    pub kind: FieldKernelKind,
    pub pos: [f32; 3],
    pub fwd: [f32; 3],
    pub radius: f32,
    pub strength: f32,
    pub lift: f32,
    pub swirl: f32,
    pub speed_factor: f32,
}

pub fn normalize_dir_xz(dir_xz: [f32; 2]) -> Vec2 {
    let raw = Vec2::new(dir_xz[0], dir_xz[1]);
    let len = raw.length();
    if len > 1e-4 {
        raw / len
    } else {
        Vec2::X
    }
}

/// Deterministic traveling-wave wind matching `vs_gbuffer_vox` and `particles_sim.wgsl`.
pub fn eval_wind(cfg: &SpatialFieldConfig, pos_xz: [f32; 2], time: f32) -> [f32; 3] {
    if !cfg.enabled {
        return [0.0, 0.0, 0.0];
    }
    let dir = normalize_dir_xz(cfg.direction_xz);
    let ws = cfg.wave_speed.max(0.25);
    let rel = Vec2::new(pos_xz[0] - cfg.origin_xz[0], pos_xz[1] - cfg.origin_xz[1]);
    let phase = time - rel.dot(dir) / ws;
    let gust = cfg.gust_amp
        * (0.65 * (phase * cfg.gust_freq).sin() + 0.35 * (phase * cfg.gust_freq * 1.73 + 1.7).sin());
    let mag = (cfg.base_strength + gust) * cfg.strength_scale;
    [dir.x * mag, 0.0, dir.y * mag]
}

pub fn collect_active_field_kernels(world: &World) -> Vec<ResolvedFieldKernel> {
    let xforms = world.resolve_all_world_transforms();
    let mut ids: Vec<(u32, usize)> = world
        .entities
        .iter()
        .enumerate()
        .filter_map(|(idx, ent)| {
            if !ent.active {
                return None;
            }
            let fe = ent.field_emitter.as_ref()?;
            if fe.enabled && fe.radius > 0.05 {
                Some((ent.id, idx))
            } else {
                None
            }
        })
        .collect();
    ids.sort_by_key(|(id, _)| *id);
    ids.truncate(MAX_FIELD_KERNELS);

    let mut out = Vec::with_capacity(ids.len());
    for (eid, idx) in ids {
        let ent = &world.entities[idx];
        let Some(fe) = ent.field_emitter.as_ref() else {
            continue;
        };
        let wt = xforms
            .get(&eid)
            .copied()
            .unwrap_or_else(|| crate::WorldTransform::from_entity(ent));
        let rot = Quat::from_euler(
            EulerRot::YXZ,
            wt.yaw_deg.to_radians(),
            wt.pitch_deg.to_radians(),
            wt.roll_deg.to_radians(),
        );
        let world_pos = Vec3::from_array(wt.pos) + rot * (Vec3::from_array(fe.local_offset) * wt.scale);
        let fwd = (rot * Vec3::Z).normalize_or_zero();
        let vel_mag = Vec3::from_array(ent.vel).length();
        let speed_factor = match fe.kind {
            FieldKernelKind::DirectionalPush | FieldKernelKind::WakeVortex => {
                (0.25 + vel_mag * fe.velocity_scale.max(0.0)).clamp(0.0, 8.0)
            }
            FieldKernelKind::RadialImpulse | FieldKernelKind::TurbulenceZone => 1.0,
        };
        out.push(ResolvedFieldKernel {
            entity_id: eid,
            kind: fe.kind,
            pos: world_pos.to_array(),
            fwd: if fwd.length_squared() > 1e-4 {
                fwd.to_array()
            } else {
                [0.0, 0.0, 1.0]
            },
            radius: fe.radius.clamp(0.1, 32.0),
            strength: fe.strength,
            lift: fe.lift,
            swirl: fe.swirl,
            speed_factor,
        });
    }
    out
}

pub fn eval_field_kernel(kernel: &ResolvedFieldKernel, pos: [f32; 3], time: f32) -> [f32; 3] {
    let d = Vec3::from_array(pos) - Vec3::from_array(kernel.pos);
    let dist = d.length();
    if dist >= kernel.radius {
        return [0.0, 0.0, 0.0];
    }
    let u = 1.0 - dist / kernel.radius;
    let falloff = u * u;
    let fwd = Vec3::from_array(kernel.fwd).normalize_or_zero();
    let force = match kernel.kind {
        FieldKernelKind::DirectionalPush => {
            let push = fwd * (kernel.strength * kernel.speed_factor);
            Vec3::new(push.x, kernel.lift * kernel.speed_factor, push.z) * falloff
        }
        FieldKernelKind::WakeVortex => {
            let fwd_xz = normalize_dir_xz([fwd.x, fwd.z]);
            let right_xz = Vec2::new(-fwd_xz.y, fwd_xz.x);
            let d_xz = Vec2::new(d.x, d.z);
            let side = if d_xz.dot(right_xz) < 0.0 { -1.0 } else { 1.0 };
            let tang_raw = Vec2::new(-d.z * side, d.x * side);
            let tang = if tang_raw.length_squared() > 1e-6 {
                tang_raw.normalize()
            } else {
                right_xz * side
            };
            let swirl_xz = tang * (kernel.swirl * kernel.speed_factor);
            let suction_xz = if d_xz.length_squared() > 1e-6 {
                -d_xz.normalize() * (kernel.strength * 0.35 * kernel.speed_factor)
            } else {
                Vec2::ZERO
            };
            Vec3::new(
                swirl_xz.x + suction_xz.x,
                kernel.lift * kernel.speed_factor,
                swirl_xz.y + suction_xz.y,
            ) * falloff
        }
        FieldKernelKind::RadialImpulse => {
            let out_dir = if dist > 1e-4 { d / dist } else { Vec3::Y };
            (out_dir * kernel.strength + Vec3::Y * kernel.lift) * falloff
        }
        FieldKernelKind::TurbulenceZone => {
            let sx = (pos[0] * 1.9 + time * 3.1).sin();
            let sy = (pos[1] * 2.3 - time * 2.7).cos();
            let sz = (pos[2] * 1.7 + time * 2.9).sin();
            Vec3::new(sx * kernel.strength, sy * kernel.lift, sz * kernel.strength) * falloff
        }
    };
    force.to_array()
}

pub fn sample_spatial_field(
    cfg: &SpatialFieldConfig,
    kernels: &[ResolvedFieldKernel],
    pos: [f32; 3],
    time: f32,
) -> [f32; 3] {
    let mut acc = Vec3::from_array(eval_wind(cfg, [pos[0], pos[2]], time));
    for k in kernels.iter().take(MAX_FIELD_KERNELS) {
        acc += Vec3::from_array(eval_field_kernel(k, pos, time));
    }
    acc.to_array()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::VoxelPrefab;

    #[test]
    fn analytic_wind_phase_delay_and_wake_vortex_symmetry() {
        let cfg = SpatialFieldConfig {
            enabled: true,
            origin_xz: [0.0, 0.0],
            direction_xz: [1.0, 0.0],
            base_strength: 1.0,
            strength_scale: 1.0,
            wave_speed: 5.0,
            gust_amp: 0.8,
            gust_freq: 2.0,
        };
        // Point at x=10 receives the exact same wind as x=0 delayed by 10/5 = 2.0 seconds.
        let w_upwind = eval_wind(&cfg, [0.0, 0.0], 3.0);
        let w_downwind = eval_wind(&cfg, [10.0, 0.0], 5.0);
        assert!((w_upwind[0] - w_downwind[0]).abs() < 1e-5);
        assert!(w_upwind[2].abs() < 1e-5);

        let kernel = ResolvedFieldKernel {
            entity_id: 1,
            kind: FieldKernelKind::WakeVortex,
            pos: [0.0, 0.0, 0.0],
            fwd: [0.0, 0.0, 1.0],
            radius: 4.0,
            strength: 0.0,
            lift: 2.0,
            swirl: 3.0,
            speed_factor: 1.0,
        };
        let left = eval_field_kernel(&kernel, [1.0, 0.0, 0.0], 0.0);
        let right = eval_field_kernel(&kernel, [-1.0, 0.0, 0.0], 0.0);
        // Symmetric positive lift and identical forward/backward counter-rotating z-swirl at +/-x
        assert!(left[1] > 0.5 && (left[1] - right[1]).abs() < 1e-5);
        assert!((left[2] - right[2]).abs() < 1e-5);
        assert!(left[2].abs() > 0.5);

        // Verify MAX_FIELD_KERNELS = 16 truncation
        let mut world = World::template_arpg();
        for i in 0..24 {
            let id = world.add_entity(
                format!("emitter_{i}"),
                VoxelPrefab::Crate,
                i as f32,
                1.0,
                0.0,
                1.0,
                "wind",
            );
            if let Some(ent) = world.entities.iter_mut().find(|e| e.id == id) {
                ent.field_emitter = Some(FieldEmitter::default());
            }
        }
        let collected = collect_active_field_kernels(&world);
        assert_eq!(collected.len(), MAX_FIELD_KERNELS);
    }
}
