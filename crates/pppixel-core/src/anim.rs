use std::collections::BTreeMap;

use glam::Vec2;
use serde::{Deserialize, Serialize};

use crate::asset::{AtlasRect, Collider2D};

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Facing8 {
    #[default]
    South,
    SouthEast,
    East,
    NorthEast,
    North,
    NorthWest,
    West,
    SouthWest,
}

impl Facing8 {
    pub fn from_vec2(dir: Vec2, eight_way: bool) -> Self {
        if dir.length_squared() < 1e-6 {
            return Self::South;
        }
        // Screen/world ground coordinates: +X is East, +Y is South.
        let angle = dir.y.atan2(dir.x); // [-pi, pi], 0 = East, pi/2 = South
        if eight_way {
            let octant = ((angle + std::f32::consts::FRAC_PI_8).rem_euclid(std::f32::consts::TAU)
                / std::f32::consts::FRAC_PI_4)
                .floor() as i32
                % 8;
            match octant {
                0 => Self::East,
                1 => Self::SouthEast,
                2 => Self::South,
                3 => Self::SouthWest,
                4 => Self::West,
                5 => Self::NorthWest,
                6 => Self::North,
                _ => Self::NorthEast,
            }
        } else if dir.x.abs() >= dir.y.abs() {
            if dir.x >= 0.0 {
                Self::East
            } else {
                Self::West
            }
        } else if dir.y >= 0.0 {
            Self::South
        } else {
            Self::North
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FacingMode {
    Single,
    #[default]
    FourWay,
    EightWay,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AnimFrameEvent {
    EnableHitbox {
        shape: Collider2D,
        offset: [f32; 2],
        damage_tag: String,
    },
    DisableHitbox,
    SetInvuln {
        active: bool,
    },
    SpawnVfx {
        vfx_id: String,
        socket: String,
    },
    EmitSignal {
        signal: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SocketPose {
    pub offset_px: [f32; 2],
    pub z_order: i16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnimFrame {
    pub atlas_rect: AtlasRect,
    pub duration_ms: u32,
    pub pivot_px: [f32; 2],
    pub flip_x: bool,
    pub events: Vec<AnimFrameEvent>,
    pub sockets: BTreeMap<String, SocketPose>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnimClip {
    pub name: String,
    pub looping: bool,
    pub facing_mode: FacingMode,
    pub tracks: BTreeMap<Facing8, Vec<AnimFrame>>,
}

impl AnimClip {
    pub fn track_for(&self, facing: Facing8) -> Option<&[AnimFrame]> {
        if let Some(frames) = self.tracks.get(&facing) {
            return Some(frames.as_slice());
        }
        // Fallback to cardinal direction then South, then any first track deterministically.
        let cardinal = match facing {
            Facing8::SouthEast | Facing8::SouthWest => Facing8::South,
            Facing8::NorthEast | Facing8::NorthWest => Facing8::North,
            other => other,
        };
        if let Some(frames) = self.tracks.get(&cardinal) {
            return Some(frames.as_slice());
        }
        self.tracks
            .get(&Facing8::South)
            .or_else(|| self.tracks.values().next())
            .map(|v| v.as_slice())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AnimAssetSet {
    pub key: String,
    pub clips: BTreeMap<String, AnimClip>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnimFsmState {
    #[serde(default)]
    pub anim_set_key: Option<String>,
    pub clip: String,
    pub facing: Facing8,
    pub frame_index: usize,
    pub elapsed_ms: u32,
    pub finished: bool,
    pub hit_flash_frames: u8,
    pub speed_percent: u16,
    /// True until the events of `frame_index` have been emitted.
    pub entry_events_pending: bool,
}

impl Default for AnimFsmState {
    fn default() -> Self {
        Self {
            anim_set_key: None,
            clip: "idle".to_string(),
            facing: Facing8::South,
            frame_index: 0,
            elapsed_ms: 0,
            finished: false,
            hit_flash_frames: 0,
            speed_percent: 100,
            entry_events_pending: true,
        }
    }
}

impl AnimFsmState {
    pub fn play(&mut self, clip: impl Into<String>, facing: Facing8, restart: bool) {
        let next = clip.into();
        let changed = self.clip != next;
        self.facing = facing;
        if changed || restart {
            self.clip = next;
            self.frame_index = 0;
            self.elapsed_ms = 0;
            self.finished = false;
            self.entry_events_pending = true;
        }
    }

    /// Deterministically advances animation by `dt_ms` and collects all triggered frame events.
    pub fn step(&mut self, dt_ms: u32, set: &AnimAssetSet) -> Vec<AnimFrameEvent> {
        if self.hit_flash_frames > 0 {
            self.hit_flash_frames -= 1;
        }
        let Some(clip) = set.clips.get(&self.clip) else {
            return Vec::new();
        };
        let Some(track) = clip.track_for(self.facing) else {
            return Vec::new();
        };
        if track.is_empty() {
            return Vec::new();
        }

        if self.frame_index >= track.len() {
            self.frame_index = track.len() - 1;
        }

        let mut emitted = Vec::new();
        if self.entry_events_pending {
            emitted.extend(track[self.frame_index].events.iter().cloned());
            self.entry_events_pending = false;
        }

        if self.finished {
            return emitted;
        }

        let scaled_dt = ((dt_ms as u64)
            .saturating_mul(self.speed_percent.max(1) as u64)
            / 100)
            .min(u32::MAX as u64) as u32;
        let mut remaining = self.elapsed_ms.saturating_add(scaled_dt);

        // Bounded loop prevents infinite spin on malformed 0ms frames.
        for _ in 0..64 {
            let dur = track[self.frame_index].duration_ms.max(1);
            if remaining < dur {
                self.elapsed_ms = remaining;
                return emitted;
            }
            remaining -= dur;
            if self.frame_index + 1 < track.len() {
                self.frame_index += 1;
                emitted.extend(track[self.frame_index].events.iter().cloned());
            } else if clip.looping {
                self.frame_index = 0;
                emitted.extend(track[0].events.iter().cloned());
            } else {
                self.finished = true;
                self.elapsed_ms = dur;
                return emitted;
            }
        }
        self.elapsed_ms = remaining;
        emitted
    }
}
