use std::collections::{BTreeMap, HashMap, VecDeque};
use glam::{EulerRot, Mat4, Quat, Vec2, Vec3, Vec4};
use serde::{Deserialize, Serialize};

pub const CURRENT_SCHEMA_VERSION: u32 = 3;
pub const FIXED_PHYSICS_DT: f32 = 1.0 / 60.0;

pub mod audio_story;
pub mod field;
pub mod nav;
pub mod particle;
pub mod physics;
pub mod project;
pub mod sprite;
pub mod style;
pub mod vox;
pub mod water;

pub use audio_story::{DialogueChoice, DialogueNode, SfxAsset, SfxWaveform};
pub use field::{
    collect_active_field_kernels, eval_field_kernel, eval_wind, sample_spatial_field,
    FieldEmitter, FieldKernelKind, ResolvedFieldKernel, SpatialFieldConfig, MAX_FIELD_KERNELS,
};
pub use nav::find_path_25d;
pub use particle::{ParticleEmitter, ParticleShape, ParticleSimMode, MAX_GPU_PARTICLES};
pub use physics::{
    has_line_of_sight, move_with_collision, raycast_world, resolve_all_entity_world_transforms,
    resolve_entity_overlaps, resolve_entity_world_transform, step_physics, CollisionContact,
    DataTable, EventAction, EventRule, NoisePulse, OcclusionHideVolume, PhysicsSettings,
    RaycastHit, Zone,
};
pub use project::{
    compute_palette_binding_version, sha256_hex, ColliderLayer, ProjectManifest,
    ProjectSceneEntry, VoxColliderMeta, VoxColliderShape, VoxMeta, VoxSourceMeta,
    PROJECT_FORMAT_ID, PROJECT_SCHEMA_VERSION, VOX_META_SCHEMA_VERSION,
};
pub use sprite::PixelSpriteAsset;
pub use style::{
    CameraStyleConfig, MaterialRamp, MaterialType, PaletteConfig, PaletteShadingLut,
    PixelCompressionConfig, PresentScaleMode, QuantizeSpace, ScaleConfig, SilhouetteMode,
    StyleDna, VoxelGiConfig, STYLE_DNA_SCHEMA_VERSION,
};
pub use vox::{
    VoxAssetRegistry, VoxelCell, VoxelModel, DEFAULT_VRAM_BUDGET_BYTES, MAX_SCENE_TREE_DEPTH,
    MAX_VOX_DIM, MAX_VOX_NON_EMPTY,
};
pub use water::{
    eval_water_height, push_ripple, step_water_and_buoyancy, BuoyancyBody, BuoyancyState,
    GerstnerWave, ReactiveSurfaceConfig, RippleImpulse, MAX_ACTIVE_RIPPLES, MAX_BUOYANCY_BODIES,
    MAX_BUOYANCY_TILT_DEG, MAX_GERSTNER_WAVES,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraMode {
    TopDown,
    Oblique25D,
    Isometric,
    SideHd2d,
    Ortho3D,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DebugView {
    Lit,
    Normals,
    Depth,
    Albedo,
    Wetness,
}

impl DebugView {
    pub fn as_u32(self) -> u32 {
        match self {
            DebugView::Lit => 0,
            DebugView::Normals => 1,
            DebugView::Depth => 2,
            DebugView::Albedo => 3,
            DebugView::Wetness => 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoxelPrefab {
    House,
    Tower,
    Tree,
    Crate,
    Crystal,
    Hero,
    Mech,
    Pillar,
}

impl VoxelPrefab {
    pub fn from_str_name(name: &str) -> Self {
        match name {
            "house" => Self::House,
            "tower" => Self::Tower,
            "tree" => Self::Tree,
            "crate" => Self::Crate,
            "crystal" => Self::Crystal,
            "hero" => Self::Hero,
            "mech" => Self::Mech,
            "pillar" => Self::Pillar,
            _ => Self::Crate,
        }
    }

    pub fn default_color(self) -> [f32; 3] {
        match self {
            Self::House => [0.76, 0.36, 0.27],
            Self::Tower => [0.58, 0.62, 0.69],
            Self::Tree => [0.24, 0.56, 0.34],
            Self::Crate => [0.68, 0.46, 0.25],
            Self::Crystal => [0.38, 0.88, 0.96],
            Self::Hero => [0.31, 0.65, 0.92],
            Self::Mech => [0.95, 0.78, 0.36],
            Self::Pillar => [0.62, 0.65, 0.72],
        }
    }

    pub fn default_emissive(self) -> f32 {
        match self {
            Self::Crystal => 0.85,
            _ => 0.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Camera25D {
    pub mode: CameraMode,
    pub target: [f32; 2],
    pub zoom: f32,
    pub yaw_deg: f32,
    pub elevation_deg: f32,
    pub texel_snap: bool,
}

impl Default for Camera25D {
    fn default() -> Self {
        Self {
            mode: CameraMode::Oblique25D,
            target: [10.0, 10.0],
            zoom: 1.0,
            yaw_deg: 0.0,
            elevation_deg: 46.0,
            texel_snap: true,
        }
    }
}

impl Camera25D {
    pub fn apply_mode_preset(&mut self, mode: CameraMode) {
        self.mode = mode;
        match mode {
            CameraMode::TopDown => {
                self.yaw_deg = 0.0;
                self.elevation_deg = 84.0;
            }
            CameraMode::Oblique25D => {
                self.yaw_deg = 0.0;
                self.elevation_deg = 46.0;
            }
            CameraMode::Isometric => {
                self.yaw_deg = 45.0;
                self.elevation_deg = 35.264;
            }
            CameraMode::SideHd2d => {
                self.yaw_deg = 0.0;
                self.elevation_deg = 16.0;
            }
            CameraMode::Ortho3D => {
                self.yaw_deg = 28.0;
                self.elevation_deg = 38.0;
            }
        }
    }

    pub fn view_proj(&self, virtual_w: u32, virtual_h: u32) -> (Mat4, Vec3) {
        self.view_proj_offset(virtual_w, virtual_h, [0.0, 0.0])
    }

    pub fn view_proj_offset(
        &self,
        virtual_w: u32,
        virtual_h: u32,
        offset_xz: [f32; 2],
    ) -> (Mat4, Vec3) {
        let aspect = (virtual_w.max(1) as f32) / (virtual_h.max(1) as f32);
        let half_h = (6.8 / self.zoom.clamp(0.35, 3.5)).max(1.5);
        let half_w = half_h * aspect;

        let yaw = self.yaw_deg.to_radians();
        let pitch = self.elevation_deg.clamp(10.0, 88.0).to_radians();
        let dist = 40.0;

        let offset = Vec3::new(
            dist * pitch.cos() * yaw.sin(),
            dist * pitch.sin(),
            dist * pitch.cos() * yaw.cos(),
        );
        let raw_target = Vec3::new(
            self.target[0] + offset_xz[0],
            0.6,
            self.target[1] + offset_xz[1],
        );
        let raw_eye = raw_target + offset;
        let mut view = Mat4::look_at_rh(raw_eye, raw_target, Vec3::Y);

        if self.texel_snap {
            let units_per_px_x = (2.0 * half_w) / (virtual_w.max(1) as f32);
            let units_per_px_y = (2.0 * half_h) / (virtual_h.max(1) as f32);
            let origin_vs = view.transform_point3(Vec3::ZERO);
            let snapped_x = (origin_vs.x / units_per_px_x).round() * units_per_px_x;
            let snapped_y = (origin_vs.y / units_per_px_y).round() * units_per_px_y;
            let dx = snapped_x - origin_vs.x;
            let dy = snapped_y - origin_vs.y;
            view = Mat4::from_translation(Vec3::new(dx, dy, 0.0)) * view;
        }

        let proj = Mat4::orthographic_rh(-half_w, half_w, -half_h, half_h, 0.5, 140.0);
        (proj * view, raw_eye)
    }

    pub fn ndc_to_ground(
        &self,
        ndc_x: f32,
        ndc_y: f32,
        virtual_w: u32,
        virtual_h: u32,
    ) -> [f32; 2] {
        let (vp, _) = self.view_proj(virtual_w, virtual_h);
        let inv = vp.inverse();
        let near = inv * Vec4::new(ndc_x, ndc_y, 0.0, 1.0);
        let far = inv * Vec4::new(ndc_x, ndc_y, 1.0, 1.0);
        let p0 = near.truncate() / near.w.max(1e-5);
        let p1 = far.truncate() / far.w.max(1e-5);
        let dir = p1 - p0;
        if dir.y.abs() < 1e-5 {
            return self.target;
        }
        let t = (0.35 - p0.y) / dir.y;
        let hit = p0 + dir * t;
        [hit.x, hit.z]
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TileMap {
    pub width: u32,
    pub height: u32,
    /// 0=empty, 1=stone, 2=grass, 3=wood, 4=water, 5=wall, 6=lava, 7=sand
    pub tiles: Vec<u8>,
    /// Elevation step per tile (0..6)
    pub heights: Vec<u8>,
    /// Per-tile surface wetness (`0..=255`), lazily allocated on write.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wetness: Vec<u8>,
    #[serde(skip)]
    pub revision: u64,
}

impl TileMap {
    pub fn new(width: u32, height: u32, fill_tile: u8) -> Self {
        let len = (width * height) as usize;
        Self {
            width,
            height,
            tiles: vec![fill_tile; len],
            heights: vec![1; len],
            wetness: Vec::new(),
            revision: 1,
        }
    }

    pub fn index(&self, gx: i32, gy: i32) -> Option<usize> {
        if gx < 0 || gy < 0 || gx >= self.width as i32 || gy >= self.height as i32 {
            return None;
        }
        Some((gy as u32 * self.width + gx as u32) as usize)
    }

    pub fn set(&mut self, gx: i32, gy: i32, tile: u8, height: u8) {
        if let Some(idx) = self.index(gx, gy) {
            let h = height.min(6);
            if self.tiles[idx] != tile || self.heights[idx] != h {
                self.tiles[idx] = tile;
                self.heights[idx] = h;
                self.revision = self.revision.wrapping_add(1);
            }
        }
    }

    pub fn get_height_world(&self, wx: f32, wz: f32) -> f32 {
        let gx = wx.floor() as i32;
        let gy = wz.floor() as i32;
        if let Some(idx) = self.index(gx, gy) {
            let tile = self.tiles[idx];
            if tile == 4 || tile == 6 {
                return 0.16;
            }
            return (self.heights[idx] as f32) * 0.35;
        }
        0.35
    }

    pub fn wetness_at(&self, gx: i32, gy: i32) -> f32 {
        let Some(idx) = self.index(gx, gy) else {
            return 0.0;
        };
        if idx < self.wetness.len() {
            (self.wetness[idx] as f32) / 255.0
        } else {
            0.0
        }
    }

    pub fn set_wetness(&mut self, gx: i32, gy: i32, w: u8) {
        let Some(idx) = self.index(gx, gy) else {
            return;
        };
        let len = (self.width * self.height) as usize;
        if self.wetness.len() != len {
            self.wetness.resize(len, 0);
        }
        if self.wetness[idx] != w {
            self.wetness[idx] = w;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Builds an `Rgba8Unorm` surface field (`width × height`):
    /// `R = top_y / 8.0`, `G = wetness`, `B = BFS shore_dist / 8.0`, `A = tile_flags`.
    pub fn build_surface_field_rgba8(&self) -> Vec<u8> {
        let w = self.width as usize;
        let h = self.height as usize;
        let len = w * h;
        let mut dist = vec![u16::MAX; len];
        let mut queue = VecDeque::with_capacity(len);
        for gy in 0..h {
            for gx in 0..w {
                let idx = gy * w + gx;
                let t = self.tiles.get(idx).copied().unwrap_or(0);
                if t != 4 && t != 6 {
                    dist[idx] = 0;
                    queue.push_back((gx, gy));
                }
            }
        }
        while let Some((cx, cy)) = queue.pop_front() {
            let cur_d = dist[cy * w + cx];
            let next_d = cur_d.saturating_add(1);
            let neighbors = [
                (cx.wrapping_sub(1), cy),
                (cx + 1, cy),
                (cx, cy.wrapping_sub(1)),
                (cx, cy + 1),
            ];
            for (nx, ny) in neighbors {
                if nx < w && ny < h {
                    let nidx = ny * w + nx;
                    if dist[nidx] > next_d {
                        dist[nidx] = next_d;
                        queue.push_back((nx, ny));
                    }
                }
            }
        }
        let mut out = vec![0u8; len * 4];
        for (idx, &dist_val) in dist.iter().enumerate().take(len) {
            let t = self.tiles.get(idx).copied().unwrap_or(0);
            let top_y = if t == 0 {
                0.0
            } else if t == 4 || t == 6 {
                0.16
            } else {
                (self.heights.get(idx).copied().unwrap_or(1) as f32) * 0.35
            };
            let r = ((top_y / 8.0).clamp(0.0, 1.0) * 255.0).round() as u8;
            let g = self.wetness.get(idx).copied().unwrap_or(0);
            let d = dist_val.min(8) as f32;
            let b = ((d / 8.0).clamp(0.0, 1.0) * 255.0).round() as u8;
            let mut flags = 0u8;
            if t != 0 {
                flags |= 0x01;
            }
            if t == 4 {
                flags |= 0x02;
            }
            if t == 6 {
                flags |= 0x04;
            }
            if t == 5 {
                flags |= 0x08;
            }
            let off = idx * 4;
            out[off] = r;
            out[off + 1] = g;
            out[off + 2] = b;
            out[off + 3] = flags;
        }
        out
    }
}

#[inline]
fn default_radius() -> f32 {
    0.34
}
#[inline]
fn default_true() -> bool {
    true
}
#[inline]
fn default_body_type() -> String {
    "dynamic".to_string()
}
#[inline]
fn default_collider_shape() -> String {
    "circle".to_string()
}
#[inline]
fn default_half_extents() -> [f32; 2] {
    [0.42, 0.42]
}
#[inline]
fn default_mass() -> f32 {
    1.0
}
#[inline]
fn default_friction() -> f32 {
    8.0
}
#[inline]
fn default_restitution() -> f32 {
    0.15
}
#[inline]
fn default_gravity_scale() -> f32 {
    1.0
}
#[inline]
fn default_layer() -> u32 {
    1
}
#[inline]
fn default_mask() -> u32 {
    0xFFFF
}
#[inline]
fn default_light_dir() -> [f32; 3] {
    [0.0, -1.0, 0.0]
}
#[inline]
fn default_cone_180() -> f32 {
    180.0
}
#[inline]
fn default_one() -> f32 {
    1.0
}
#[inline]
fn default_fog_color() -> [f32; 3] {
    [0.14, 0.18, 0.28]
}

fn default_schema_version() -> u32 {
    CURRENT_SCHEMA_VERSION
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entity {
    pub id: u32,
    pub name: String,
    pub prefab: VoxelPrefab,
    /// External relative `.vox` asset path (e.g. `"assets/vox/chest.vox"` or `"embedded://101"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vox_asset: Option<String>,
    /// Legacy numeric vox asset id kept for Schema v2 migration compatibility.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_vox_id: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sprite_id: Option<u32>,
    pub pos: [f32; 3],
    pub yaw_deg: f32,
    #[serde(default)]
    pub pitch_deg: f32,
    #[serde(default)]
    pub roll_deg: f32,
    #[serde(default)]
    pub sway_strength: f32,
    pub scale: f32,
    pub color: [f32; 3],
    pub emissive: f32,
    pub tag: String,
    #[serde(default = "default_true")]
    pub active: bool,
    #[serde(default = "default_radius")]
    pub radius: f32,
    #[serde(default)]
    pub hit_flash: f32,
    #[serde(default = "default_true")]
    pub solid: bool,
    #[serde(default)]
    pub props_json: String,
    #[serde(default = "default_body_type")]
    pub body_type: String,
    #[serde(default = "default_collider_shape")]
    pub collider_shape: String,
    #[serde(default = "default_half_extents")]
    pub half_extents: [f32; 2],
    #[serde(default)]
    pub vel: [f32; 3],
    #[serde(default = "default_mass")]
    pub mass: f32,
    #[serde(default = "default_friction")]
    pub friction: f32,
    #[serde(default = "default_restitution")]
    pub restitution: f32,
    #[serde(default = "default_gravity_scale")]
    pub gravity_scale: f32,
    #[serde(default = "default_true")]
    pub grounded: bool,
    #[serde(default = "default_layer")]
    pub layer: u32,
    #[serde(default = "default_mask")]
    pub mask: u32,
    #[serde(default)]
    pub is_trigger: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_emitter: Option<FieldEmitter>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub buoyancy: Option<BuoyancyBody>,
    #[serde(skip)]
    pub buoyancy_state: BuoyancyState,
}

#[derive(Debug, Clone, Copy)]
pub struct WorldTransform {
    pub pos: [f32; 3],
    pub yaw_deg: f32,
    pub pitch_deg: f32,
    pub roll_deg: f32,
    pub scale: f32,
}

impl WorldTransform {
    pub fn from_entity(ent: &Entity) -> Self {
        Self {
            pos: ent.pos,
            yaw_deg: ent.yaw_deg,
            pitch_deg: ent.pitch_deg,
            roll_deg: ent.roll_deg,
            scale: ent.scale,
        }
    }

    pub fn quat(&self) -> Quat {
        Quat::from_euler(
            EulerRot::YXZ,
            self.yaw_deg.to_radians(),
            self.pitch_deg.to_radians(),
            self.roll_deg.to_radians(),
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PointLight {
    pub id: u32,
    pub name: String,
    pub pos: [f32; 3],
    pub color: [f32; 3],
    pub radius: f32,
    pub intensity: f32,
    pub flicker: f32,
    #[serde(default = "default_light_dir")]
    pub dir: [f32; 3],
    #[serde(default = "default_cone_180")]
    pub inner_cone_deg: f32,
    #[serde(default = "default_cone_180")]
    pub outer_cone_deg: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attach_entity_id: Option<u32>,
    #[serde(default)]
    pub local_offset: [f32; 3],
    #[serde(default = "default_light_dir")]
    pub local_dir: [f32; 3],
    #[serde(default = "default_one")]
    pub wet_specular_boost: f32,
}

impl PointLight {
    pub fn new_omni(
        id: u32,
        name: impl Into<String>,
        pos: [f32; 3],
        color: [f32; 3],
        radius: f32,
        intensity: f32,
        flicker: f32,
    ) -> Self {
        Self {
            id,
            name: name.into(),
            pos,
            color,
            radius,
            intensity,
            flicker,
            dir: default_light_dir(),
            inner_cone_deg: 180.0,
            outer_cone_deg: 180.0,
            attach_entity_id: None,
            local_offset: [0.0, 0.0, 0.0],
            local_dir: default_light_dir(),
            wet_specular_boost: 1.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderSettings {
    pub virtual_width: u32,
    pub virtual_height: u32,
    pub night: f32,
    pub sun_azimuth_deg: f32,
    pub sun_elevation_deg: f32,
    pub dither_strength: f32,
    pub palette_steps: f32,
    pub show_grid: bool,
    pub show_light_radii: bool,
    pub debug_view: DebugView,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_of_day: Option<f32>,
    #[serde(default)]
    pub fog_density: f32,
    #[serde(default = "default_fog_color")]
    pub fog_color: [f32; 3],
    #[serde(default)]
    pub global_wetness: f32,
}

impl Default for RenderSettings {
    fn default() -> Self {
        Self {
            virtual_width: 480,
            virtual_height: 270,
            night: 0.38,
            sun_azimuth_deg: 36.0,
            sun_elevation_deg: 52.0,
            dither_strength: 0.45,
            palette_steps: 20.0,
            show_grid: true,
            show_light_radii: true,
            debug_view: DebugView::Lit,
            time_of_day: None,
            fog_density: 0.0,
            fog_color: default_fog_color(),
            global_wetness: 0.0,
        }
    }
}

impl RenderSettings {
    pub fn effective_time_of_day(&self) -> f32 {
        self.time_of_day
            .unwrap_or(self.night)
            .clamp(0.0, 1.0)
    }
}

/// In-game Pixel UI render commands consumed by `pppixel-gfx` Pass 4 (bound to `style.dna.json` ramps).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum UiRenderCommand {
    Panel {
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        ramp_id: u8,
        #[serde(default)]
        border_ramp_id: Option<u8>,
        #[serde(default = "default_true")]
        nine_slice: bool,
    },
    Text {
        x: i32,
        y: i32,
        text: String,
        ramp_id: u8,
        #[serde(default = "default_ui_scale")]
        scale: u8,
    },
    Bar {
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        fill_ratio: f32,
        fill_ramp_id: u8,
        bg_ramp_id: u8,
    },
    Icon {
        x: i32,
        y: i32,
        sprite_id: u32,
        #[serde(default)]
        frame: usize,
        #[serde(default = "default_ui_scale")]
        scale: u8,
    },
}

fn default_ui_scale() -> u8 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ScriptCommand {
    MoveEntity { id: u32, dx: f32, dy: f32, dz: f32 },
    SetEntityPos { id: u32, x: f32, y: f32, z: f32 },
    SetEntityYaw { id: u32, yaw_deg: f32 },
    SetEntityColor { id: u32, color: [f32; 3] },
    SetEntityVoxAsset { id: u32, vox_asset: Option<String> },
    SetLight {
        id: u32,
        intensity: Option<f32>,
        radius: Option<f32>,
        pos: Option<[f32; 3]>,
    },
    SetCameraTarget { x: f32, y: f32 },
    SetTile { gx: i32, gy: i32, tile: u8, height: u8 },
    SetNight { night: f32 },
    SetEmitter {
        id: u32,
        enabled: Option<bool>,
        pos: Option<[f32; 3]>,
        count: Option<u32>,
    },
    MoveCollide { id: u32, dx: f32, dz: f32 },
    SpawnNoise { pos: [f32; 3], radius: f32, color: [f32; 3] },
    CameraShake { amount: f32 },
    CameraLookOffset { x: f32, z: f32 },
    RemoveEntity { id: u32 },
    SetZoneActive { id: String, active: bool },
    SetOcclusionVolumeActive { id: String, active: bool },
    ApplyImpulse { id: u32, ix: f32, iy: f32, iz: f32 },
    SetVelocity { id: u32, vx: f32, vy: f32, vz: f32 },
    SpawnEntity {
        name: String,
        prefab: String,
        x: f32,
        z: f32,
        scale: f32,
        color: [f32; 3],
        tag: String,
        #[serde(default)]
        vox_asset: Option<String>,
    },
    SetEntityRotation {
        id: u32,
        yaw_deg: f32,
        pitch_deg: f32,
        roll_deg: f32,
    },
    SetSpatialField {
        enabled: Option<bool>,
        strength_scale: Option<f32>,
        direction_xz: Option<[f32; 2]>,
        wave_speed: Option<f32>,
    },
    SetTileWetness {
        gx: i32,
        gy: i32,
        wetness: u8,
    },
    SetTimeOfDay {
        time_of_day: Option<f32>,
    },
    SpawnWaterRipple {
        x: f32,
        z: f32,
        amplitude: f32,
        radius: f32,
    },
    SpawnParticleBurst {
        emitter_id: u32,
        count: u32,
        pos: Option<[f32; 3]>,
    },
}

#[derive(Debug, Clone, Copy)]
pub struct ParticleBurstRequest {
    pub seq: u64,
    pub emitter_id: u32,
    pub count: u32,
    pub pos: Option<[f32; 3]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct World {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub template_name: String,
    pub time: f32,
    pub next_id: u32,
    #[serde(default)]
    pub style: StyleDna,
    pub tilemap: TileMap,
    pub entities: Vec<Entity>,
    pub lights: Vec<PointLight>,
    /// Legacy inline voxel models; stripped in persistent v3 scenes and migrated into `vox_registry`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub voxel_assets: Vec<VoxelModel>,
    #[serde(default)]
    pub sprite_assets: Vec<PixelSpriteAsset>,
    #[serde(default)]
    pub emitters: Vec<ParticleEmitter>,
    #[serde(default)]
    pub sfx_assets: Vec<SfxAsset>,
    #[serde(default)]
    pub dialogue_nodes: Vec<DialogueNode>,
    #[serde(default)]
    pub nav_path: Vec<[f32; 3]>,
    #[serde(default)]
    pub noise_rings: Vec<NoisePulse>,
    #[serde(default)]
    pub zones: Vec<Zone>,
    #[serde(default)]
    pub occlusion_volumes: Vec<OcclusionHideVolume>,
    #[serde(default)]
    pub data_tables: Vec<DataTable>,
    #[serde(default)]
    pub event_rules: Vec<EventRule>,
    #[serde(default)]
    pub physics: PhysicsSettings,
    #[serde(default)]
    pub collisions: Vec<CollisionContact>,
    #[serde(default)]
    pub selected_zone: Option<String>,
    #[serde(skip)]
    pub zone_preview: Option<[f32; 4]>,
    #[serde(default)]
    pub camera_shake: f32,
    #[serde(default)]
    pub camera_look_offset: [f32; 2],
    #[serde(default)]
    pub camera_focus_entity: Option<u32>,
    pub camera: Camera25D,
    pub settings: RenderSettings,
    pub selected_entity: Option<u32>,
    pub selected_light: Option<u32>,
    #[serde(default)]
    pub selected_emitter: Option<u32>,
    #[serde(default)]
    pub spatial_field: SpatialFieldConfig,
    #[serde(default)]
    pub water_surface: ReactiveSurfaceConfig,
    #[serde(default)]
    pub ripples: Vec<RippleImpulse>,
    #[serde(skip)]
    pub sim_epoch: u64,
    #[serde(skip)]
    pub burst_seq_counter: u64,
    #[serde(skip)]
    pub pending_particle_bursts: Vec<ParticleBurstRequest>,
    #[serde(skip)]
    pub vox_registry: VoxAssetRegistry,
    #[serde(skip)]
    pub ui_commands: Vec<UiRenderCommand>,
    #[serde(skip)]
    pub physics_accumulator: f32,
    #[serde(skip)]
    pub asset_revision: u64,
}

impl World {
    pub fn from_template(name: &str) -> Self {
        match name {
            "tactics" => Self::template_tactics(),
            "platformer" => Self::template_platformer(),
            "night_raid" => Self::template_night_raid(),
            _ => Self::template_arpg(),
        }
    }

    fn alloc_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn focus_position_xz(&self) -> [f32; 2] {
        if let Some(focus_id) = self.camera_focus_entity {
            if let Some(wt) = self.resolve_world_transform(focus_id) {
                return [wt.pos[0], wt.pos[2]];
            }
        }
        self.camera.target
    }

    pub fn resolve_entity_vox(&self, ent: &Entity) -> Option<&VoxelModel> {
        if let Some(ref path) = ent.vox_asset {
            if let Some(model) = self.vox_registry.get(path) {
                return Some(model);
            }
        }
        if let Some(vid) = ent.custom_vox_id {
            let embedded_key = format!("embedded://{vid}");
            if let Some(model) = self.vox_registry.get(&embedded_key) {
                return Some(model);
            }
            if let Some(model) = self.voxel_assets.iter().find(|v| v.id == vid) {
                return Some(model);
            }
        }
        None
    }

    pub fn register_default_vox_samples(&mut self) {
        self.vox_registry.register_embedded(VoxelModel::sample_chest(101));
        self.vox_registry.register_embedded(VoxelModel::sample_cutter(102));
    }

    pub fn add_entity(
        &mut self,
        name: impl Into<String>,
        prefab: VoxelPrefab,
        x: f32,
        z: f32,
        yaw_deg: f32,
        scale: f32,
        tag: impl Into<String>,
    ) -> u32 {
        let id = self.alloc_id();
        let y = self.tilemap.get_height_world(x, z);
        let tag_str = tag.into();
        let (body_type, collider_shape, half_extents, radius) = match prefab {
            VoxelPrefab::House => ("static", "box", [0.88, 0.72], 0.75),
            VoxelPrefab::Tower => ("static", "box", [0.66, 0.66], 0.65),
            VoxelPrefab::Pillar => ("static", "box", [0.42, 0.42], 0.42),
            VoxelPrefab::Crate => ("static", "box", [0.40, 0.40], 0.40),
            VoxelPrefab::Tree => ("static", "circle", [0.36, 0.36], 0.36),
            VoxelPrefab::Crystal => ("static", "circle", [0.38, 0.38], 0.38),
            VoxelPrefab::Hero | VoxelPrefab::Mech => ("dynamic", "circle", [0.36, 0.36], 0.34),
        };
        let layer = if body_type == "static" { 8 } else { 1 };
        self.entities.push(Entity {
            id,
            name: name.into(),
            prefab,
            vox_asset: None,
            custom_vox_id: None,
            sprite_id: None,
            pos: [x, y, z],
            yaw_deg,
            pitch_deg: 0.0,
            roll_deg: 0.0,
            sway_strength: 0.0,
            scale,
            color: prefab.default_color(),
            emissive: prefab.default_emissive(),
            tag: tag_str,
            active: true,
            radius,
            hit_flash: 0.0,
            solid: true,
            props_json: String::new(),
            body_type: body_type.to_string(),
            collider_shape: collider_shape.to_string(),
            half_extents,
            vel: [0.0, 0.0, 0.0],
            mass: if body_type == "static" { 0.0 } else { 1.0 },
            friction: 8.0,
            restitution: 0.15,
            gravity_scale: 1.0,
            grounded: true,
            layer,
            mask: 0xFFFF,
            is_trigger: false,
            parent_id: None,
            field_emitter: None,
            buoyancy: None,
            buoyancy_state: BuoyancyState::default(),
        });
        id
    }

    pub fn add_vox_asset_entity(
        &mut self,
        asset_path: impl Into<String>,
        x: f32,
        z: f32,
        yaw_deg: f32,
        scale: f32,
    ) -> u32 {
        let path = asset_path.into();
        let label = self
            .vox_registry
            .get(&path)
            .map(|v| v.name.clone())
            .unwrap_or_else(|| path.clone());
        let id = self.alloc_id();
        let y = self.tilemap.get_height_world(x, z);
        self.entities.push(Entity {
            id,
            name: label,
            prefab: VoxelPrefab::Crate,
            vox_asset: Some(path),
            custom_vox_id: None,
            sprite_id: None,
            pos: [x, y, z],
            yaw_deg,
            pitch_deg: 0.0,
            roll_deg: 0.0,
            sway_strength: 0.0,
            scale,
            color: [1.0, 1.0, 1.0],
            emissive: 0.0,
            tag: "vox".to_string(),
            active: true,
            radius: 0.38,
            hit_flash: 0.0,
            solid: true,
            props_json: String::new(),
            body_type: "static".to_string(),
            collider_shape: "box".to_string(),
            half_extents: [0.45, 0.45],
            vel: [0.0, 0.0, 0.0],
            mass: 0.0,
            friction: 8.0,
            restitution: 0.15,
            gravity_scale: 1.0,
            grounded: true,
            layer: 8,
            mask: 0xFFFF,
            is_trigger: false,
            parent_id: None,
            field_emitter: None,
            buoyancy: None,
            buoyancy_state: BuoyancyState::default(),
        });
        id
    }

    pub fn add_custom_vox_entity(
        &mut self,
        asset_id: u32,
        x: f32,
        z: f32,
        yaw_deg: f32,
        scale: f32,
    ) -> u32 {
        let path = format!("embedded://{asset_id}");
        let id = self.add_vox_asset_entity(path, x, z, yaw_deg, scale);
        if let Some(ent) = self.entities.last_mut() {
            ent.custom_vox_id = Some(asset_id);
        }
        id
    }

    pub fn add_sprite_entity(&mut self, sprite_id: u32, x: f32, z: f32, scale: f32) -> u32 {
        let label = self
            .sprite_assets
            .iter()
            .find(|s| s.id == sprite_id)
            .map(|s| s.name.clone())
            .unwrap_or_else(|| format!("Sprite #{sprite_id}"));
        let id = self.alloc_id();
        let y = self.tilemap.get_height_world(x, z);
        self.entities.push(Entity {
            id,
            name: label,
            prefab: VoxelPrefab::Hero,
            vox_asset: None,
            custom_vox_id: None,
            sprite_id: Some(sprite_id),
            pos: [x, y, z],
            yaw_deg: 0.0,
            pitch_deg: 0.0,
            roll_deg: 0.0,
            sway_strength: 0.0,
            scale,
            color: [1.0, 1.0, 1.0],
            emissive: 0.0,
            tag: "sprite2d".to_string(),
            active: true,
            radius: 0.32,
            hit_flash: 0.0,
            solid: true,
            props_json: String::new(),
            body_type: "dynamic".to_string(),
            collider_shape: "circle".to_string(),
            half_extents: [0.32, 0.32],
            vel: [0.0, 0.0, 0.0],
            mass: 1.0,
            friction: 8.0,
            restitution: 0.2,
            gravity_scale: 1.0,
            grounded: true,
            layer: 1,
            mask: 0xFFFF,
            is_trigger: false,
            parent_id: None,
            field_emitter: None,
            buoyancy: None,
            buoyancy_state: BuoyancyState::default(),
        });
        id
    }

    pub fn alloc_asset_id(&mut self) -> u32 {
        self.alloc_id()
    }

    pub fn default_assets() -> (Vec<VoxelModel>, Vec<PixelSpriteAsset>) {
        (
            vec![VoxelModel::sample_chest(101), VoxelModel::sample_cutter(102)],
            vec![
                PixelSpriteAsset::sample_slime(201),
                PixelSpriteAsset::sample_flame(202),
            ],
        )
    }

    pub fn add_light(
        &mut self,
        name: impl Into<String>,
        pos: [f32; 3],
        color: [f32; 3],
        radius: f32,
        intensity: f32,
        flicker: f32,
    ) -> u32 {
        let id = self.alloc_id();
        self.lights.push(PointLight::new_omni(
            id, name, pos, color, radius, intensity, flicker,
        ));
        id
    }

    pub fn add_emitter(&mut self, preset: &str, pos: [f32; 3]) -> u32 {
        let id = self.alloc_id();
        self.emitters.push(ParticleEmitter::from_preset(id, preset, pos));
        id
    }

    fn new_empty_world(template_name: &str, tilemap: TileMap, style: StyleDna) -> Self {
        let mut world = Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            template_name: template_name.to_string(),
            time: 0.0,
            next_id: 500,
            style,
            tilemap,
            entities: Vec::new(),
            lights: Vec::new(),
            voxel_assets: Vec::new(),
            sprite_assets: vec![
                PixelSpriteAsset::sample_slime(201),
                PixelSpriteAsset::sample_flame(202),
            ],
            emitters: Vec::new(),
            sfx_assets: SfxAsset::default_bank(),
            dialogue_nodes: DialogueNode::default_story(template_name),
            nav_path: Vec::new(),
            noise_rings: Vec::new(),
            zones: Vec::new(),
            occlusion_volumes: Vec::new(),
            data_tables: DataTable::default_tables(),
            event_rules: EventRule::default_rules(template_name),
            physics: PhysicsSettings::default(),
            collisions: Vec::new(),
            selected_zone: None,
            zone_preview: None,
            camera_shake: 0.0,
            camera_look_offset: [0.0, 0.0],
            camera_focus_entity: None,
            camera: Camera25D::default(),
            settings: RenderSettings::default(),
            selected_entity: None,
            selected_light: None,
            selected_emitter: None,
            spatial_field: SpatialFieldConfig::default(),
            water_surface: ReactiveSurfaceConfig::default(),
            ripples: Vec::new(),
            sim_epoch: 0,
            burst_seq_counter: 0,
            pending_particle_bursts: Vec::new(),
            vox_registry: VoxAssetRegistry::new(),
            ui_commands: Vec::new(),
            physics_accumulator: 0.0,
            asset_revision: 1,
        };
        world.register_default_vox_samples();
        world
    }

    pub fn template_arpg() -> Self {
        let mut tilemap = TileMap::new(20, 20, 2);
        for gy in 0..20 {
            for gx in 0..20 {
                if (gx >= 8 && gx <= 11) || (gy >= 8 && gy <= 11) {
                    tilemap.set(gx, gy, 1, 1);
                }
                if gx >= 15 && gx <= 17 {
                    tilemap.set(gx, gy, 4, 0);
                }
                if gx >= 15 && gx <= 17 && (gy == 9 || gy == 10) {
                    tilemap.set(gx, gy, 3, 1);
                }
                if gy <= 1 && gx <= 13 {
                    tilemap.set(gx, gy, 5, 3);
                }
            }
        }
        let mut world = Self::new_empty_world("arpg", tilemap, StyleDna::preset_coastal_clockwork());
        world.camera = Camera25D {
            mode: CameraMode::Oblique25D,
            target: [10.0, 9.8],
            zoom: 1.05,
            yaw_deg: 0.0,
            elevation_deg: 46.0,
            texel_snap: true,
        };
        world.settings.night = 0.42;

        let hero = world.add_entity("Traveler", VoxelPrefab::Hero, 9.8, 10.2, 18.0, 1.0, "actor");
        world.add_entity("Smithy", VoxelPrefab::House, 5.2, 5.4, 0.0, 1.2, "building");
        world.add_entity("Harbor Inn", VoxelPrefab::House, 13.0, 5.5, 90.0, 1.15, "building");
        if let Some(inn) = world.entities.last_mut() {
            inn.color = [0.27, 0.50, 0.72];
        }
        world.add_entity("Bell Tower", VoxelPrefab::Tower, 5.2, 13.5, 0.0, 1.1, "building");
        world.add_entity("Crystal Obelisk", VoxelPrefab::Crystal, 10.0, 6.2, 0.0, 1.0, "prop");
        world.add_entity("Pine A", VoxelPrefab::Tree, 3.0, 9.5, 15.0, 1.05, "foliage");
        world.add_entity("Pine B", VoxelPrefab::Tree, 13.2, 13.8, 40.0, 1.15, "foliage");
        world.add_entity("Pine C", VoxelPrefab::Tree, 18.6, 6.5, 10.0, 1.0, "foliage");
        world.add_entity("Crate Stack", VoxelPrefab::Crate, 7.6, 7.6, 12.0, 0.9, "prop");
        world.add_entity("Dock Crate", VoxelPrefab::Crate, 13.6, 9.2, -18.0, 0.85, "prop");
        world.add_custom_vox_entity(101, 11.4, 8.2, -15.0, 1.0);
        world.add_custom_vox_entity(102, 16.5, 13.4, 85.0, 1.25);
        world.add_sprite_entity(201, 8.4, 12.2, 1.0);
        world.add_sprite_entity(202, 12.4, 10.6, 0.95);

        world.add_light("Plaza Lantern", [8.0, 1.8, 8.0], [1.0, 0.78, 0.42], 6.4, 1.65, 0.14);
        world.add_light("Bridge Lantern", [14.6, 1.7, 9.5], [1.0, 0.68, 0.34], 5.8, 1.5, 0.18);
        world.add_light("Crystal Glow", [10.0, 1.9, 6.2], [0.36, 0.88, 1.0], 5.2, 1.45, 0.22);
        world.add_light("Tower Brazier", [5.2, 3.5, 13.5], [1.0, 0.56, 0.28], 6.0, 1.55, 0.25);
        world.add_emitter("fire", [5.2, 3.35, 13.5]);
        world.add_emitter("magic", [10.0, 1.1, 6.2]);
        world.add_emitter("ripple", [16.4, 0.22, 11.8]);
        world.camera_focus_entity = Some(hero);
        world.selected_entity = Some(hero);
        world
    }

    pub fn template_tactics() -> Self {
        let mut tilemap = TileMap::new(14, 14, 0);
        for gy in 2..12 {
            for gx in 2..12 {
                let hill = if (gx >= 5 && gx <= 8) && (gy >= 4 && gy <= 7) {
                    3
                } else if (gx >= 4 && gx <= 9) && (gy >= 3 && gy <= 8) {
                    2
                } else {
                    1
                };
                let tile = if gx == 9 && gy >= 5 && gy <= 9 {
                    4
                } else if gx == 4 && gy == 9 {
                    6
                } else if hill >= 3 {
                    1
                } else {
                    2
                };
                tilemap.set(gx, gy, tile, if tile == 4 || tile == 6 { 0 } else { hill });
            }
        }
        let mut world = Self::new_empty_world("tactics", tilemap, StyleDna::preset_coastal_clockwork());
        world.camera = Camera25D {
            mode: CameraMode::Isometric,
            target: [6.8, 6.8],
            zoom: 1.15,
            yaw_deg: 45.0,
            elevation_deg: 35.264,
            texel_snap: true,
        };
        world.settings.night = 0.28;
        world.settings.show_grid = true;

        let mech = world.add_entity("Vanguard Mech A1", VoxelPrefab::Mech, 5.5, 6.5, 45.0, 1.0, "unit");
        world.add_entity("Heavy Mech B2", VoxelPrefab::Mech, 7.5, 5.5, -45.0, 1.0, "unit");
        if let Some(m2) = world.entities.last_mut() {
            m2.color = [0.42, 0.84, 0.72];
        }
        world.add_entity("Core Crystal", VoxelPrefab::Crystal, 10.5, 7.5, 0.0, 1.15, "objective");
        if let Some(ec) = world.entities.last_mut() {
            ec.color = [0.96, 0.36, 0.42];
        }
        world.add_entity("Highland Pillar", VoxelPrefab::Pillar, 6.5, 4.5, 0.0, 1.0, "cover");
        world.add_entity("Cover Crate", VoxelPrefab::Crate, 4.5, 7.5, 0.0, 0.9, "cover");
        world.add_entity("Border Pine", VoxelPrefab::Tree, 3.5, 4.5, 20.0, 0.95, "foliage");
        world.add_custom_vox_entity(101, 6.5, 7.5, 45.0, 0.9);
        world.add_sprite_entity(201, 8.5, 6.5, 0.95);

        world.add_light("Lava Fissure", [4.5, 1.1, 9.5], [1.0, 0.42, 0.16], 5.6, 1.8, 0.3);
        world.add_light("Core Beacon", [10.5, 2.2, 7.5], [1.0, 0.28, 0.36], 5.8, 1.6, 0.24);
        world.add_light("Searchlight", [6.5, 3.4, 5.5], [0.85, 0.92, 1.0], 7.0, 1.2, 0.04);
        world.add_emitter("sparks", [4.5, 0.35, 9.5]);
        world.add_emitter("magic", [10.5, 1.4, 7.5]);
        world.camera_focus_entity = Some(mech);
        world.selected_entity = Some(mech);
        world
    }

    pub fn template_platformer() -> Self {
        let mut tilemap = TileMap::new(22, 10, 0);
        for gx in 1..21 {
            for gy in 3..8 {
                let is_back_wall = gy == 3;
                let is_pit = (gx == 11 || gx == 12) && gy >= 5;
                let is_step = (gx >= 6 && gx <= 8 && gy == 5) || (gx >= 14 && gx <= 17 && gy == 5);
                if is_back_wall {
                    tilemap.set(gx, gy, 5, 4);
                } else if is_pit {
                    tilemap.set(gx, gy, 6, 0);
                } else if is_step {
                    tilemap.set(gx, gy, 1, 2);
                } else {
                    tilemap.set(gx, gy, 1, 1);
                }
            }
        }
        let mut world = Self::new_empty_world("platformer", tilemap, StyleDna::preset_dungeon_ember());
        world.camera = Camera25D {
            mode: CameraMode::SideHd2d,
            target: [10.8, 5.4],
            zoom: 1.15,
            yaw_deg: 0.0,
            elevation_deg: 18.0,
            texel_snap: true,
        };
        world.settings.night = 0.72;
        world.settings.dither_strength = 0.55;
        world.settings.palette_steps = 18.0;
        world.settings.show_grid = false;

        let hero = world.add_entity("Dungeon Blade", VoxelPrefab::Hero, 7.2, 5.6, 90.0, 1.05, "actor");
        world.add_entity("Pillar A", VoxelPrefab::Pillar, 4.5, 4.6, 0.0, 1.25, "prop");
        world.add_entity("Pillar B", VoxelPrefab::Pillar, 15.5, 4.6, 0.0, 1.25, "prop");
        world.add_entity("Relic Crystal", VoxelPrefab::Crystal, 16.4, 5.6, 0.0, 1.0, "pickup");
        world.add_entity("Guardian Mech", VoxelPrefab::Mech, 18.4, 6.2, -90.0, 1.0, "actor");
        if let Some(en) = world.entities.last_mut() {
            en.color = [0.76, 0.36, 0.88];
        }
        world.add_sprite_entity(202, 9.6, 5.6, 1.0);

        world.add_light("Wall Torch 1", [4.5, 2.5, 4.4], [1.0, 0.62, 0.25], 6.5, 1.9, 0.32);
        world.add_light("Lava Pit", [11.8, 1.2, 6.2], [1.0, 0.35, 0.12], 6.2, 2.0, 0.28);
        world.add_light("Wall Torch 2", [15.5, 2.5, 4.4], [1.0, 0.62, 0.25], 6.5, 1.9, 0.32);
        world.add_light("Crystal Flame", [16.4, 2.1, 5.6], [0.35, 0.85, 1.0], 4.8, 1.5, 0.15);
        world.add_emitter("fire", [4.5, 2.3, 4.4]);
        world.add_emitter("fire", [15.5, 2.3, 4.4]);
        world.add_emitter("sparks", [11.8, 0.45, 6.2]);
        world.camera_focus_entity = Some(hero);
        world.selected_entity = Some(hero);
        world
    }

    pub fn template_night_raid() -> Self {
        let mut tilemap = TileMap::new(32, 32, 1);
        for gy in 0..32 {
            for gx in 0..32 {
                if gx == 0 || gy == 0 || gx == 31 || gy == 31 {
                    tilemap.set(gx, gy, 5, 3);
                } else if (gx >= 13 && gx <= 17) || (gy >= 14 && gy <= 17) {
                    tilemap.set(gx, gy, 1, 1);
                } else if gx < 5 && gy > 24 {
                    tilemap.set(gx, gy, 2, 1);
                } else if gx >= 27 && gy <= 6 {
                    tilemap.set(gx, gy, 4, 0);
                }
            }
        }

        let mut build_room = |x0: i32, z0: i32, x1: i32, z1: i32, floor_tile: u8, doors: &[(i32, i32)]| {
            for gz in z0..=z1 {
                for gx in x0..=x1 {
                    let border = gx == x0 || gx == x1 || gz == z0 || gz == z1;
                    let is_door = doors.iter().any(|&(dx, dz)| dx == gx && dz == gz);
                    if border && !is_door {
                        tilemap.set(gx, gz, 5, 3);
                    } else {
                        tilemap.set(gx, gz, floor_tile, 1);
                    }
                }
            }
        };

        build_room(5, 5, 12, 12, 3, &[(8, 12), (9, 12), (12, 8)]);
        build_room(19, 4, 26, 12, 7, &[(19, 8), (22, 12), (23, 12)]);
        build_room(19, 19, 27, 27, 3, &[(22, 19), (23, 19), (19, 23)]);
        for &(cx, cz) in &[(15, 9), (15, 22), (9, 16), (22, 16), (11, 21)] {
            tilemap.set(cx, cz, 5, 2);
        }

        let mut world = Self::new_empty_world("night_raid", tilemap, StyleDna::preset_neon_noir());
        world.next_id = 600;
        world.occlusion_volumes = vec![
            OcclusionHideVolume {
                id: "occ_clinic".to_string(),
                name: "Clinic Roof".to_string(),
                min: [5.0, 1.12, 5.0],
                max: [13.0, 1.42, 13.0],
                color: [0.24, 0.30, 0.38],
                target_tags: vec!["roof".to_string()],
                active: true,
            },
            OcclusionHideVolume {
                id: "occ_depot".to_string(),
                name: "Depot Roof".to_string(),
                min: [19.0, 1.12, 4.0],
                max: [27.0, 1.42, 13.0],
                color: [0.32, 0.25, 0.22],
                target_tags: vec!["roof".to_string()],
                active: true,
            },
            OcclusionHideVolume {
                id: "occ_station".to_string(),
                name: "Station Roof".to_string(),
                min: [19.0, 1.12, 19.0],
                max: [28.0, 1.42, 28.0],
                color: [0.20, 0.26, 0.36],
                target_tags: vec!["roof".to_string()],
                active: true,
            },
        ];
        world.zones = vec![Zone {
            id: "trig_beacon".to_string(),
            name: "Extraction Beacon".to_string(),
            kind: "trigger".to_string(),
            min_x: 1.8,
            min_z: 26.1,
            max_x: 4.6,
            max_z: 28.9,
            y: 0.35,
            color: [0.22, 0.98, 0.56],
            event_name: "beacon".to_string(),
            active: true,
            meta_json: String::new(),
        }];
        world.camera = Camera25D {
            mode: CameraMode::Oblique25D,
            target: [8.5, 21.5],
            zoom: 1.12,
            yaw_deg: 0.0,
            elevation_deg: 54.0,
            texel_snap: true,
        };
        world.settings.night = 0.88;
        world.settings.show_grid = false;
        world.settings.show_light_radii = false;

        let scout = world.add_entity("Scout", VoxelPrefab::Hero, 6.5, 23.5, 45.0, 0.95, "actor");
        if let Some(p) = world.entities.last_mut() {
            p.radius = 0.32;
        }
        world.add_entity("Patrol A", VoxelPrefab::Hero, 12.5, 19.5, 180.0, 0.92, "npc");
        world.add_entity("Patrol B", VoxelPrefab::Hero, 22.5, 8.2, 180.0, 1.05, "npc");

        world.add_light("Beacon Flare", [3.2, 1.35, 27.5], [0.22, 1.0, 0.58], 6.0, 1.65, 0.20);
        world.add_light("Street Lamp", [14.2, 2.3, 15.2], [1.0, 0.66, 0.30], 5.6, 1.25, 0.38);
        world.add_light("Clinic Lamp", [8.5, 1.6, 7.5], [0.38, 0.85, 1.0], 4.2, 0.95, 0.12);
        world.add_light("Depot Beacon", [23.5, 1.6, 6.5], [1.0, 0.24, 0.22], 4.8, 1.2, 0.28);
        world.add_emitter("rain", [14.0, 6.2, 16.0]);
        if let Some(rain) = world.emitters.last_mut() {
            rain.area = [14.0, 1.0, 14.0];
            rain.count = 90;
        }
        world.camera_focus_entity = Some(scout);
        world.selected_entity = Some(scout);
        world
    }

    /// Migrates v0/v1/v2/v3 scene JSON forward to `CURRENT_SCHEMA_VERSION` (v3).
    /// Registers any legacy inline `voxel_assets` into `vox_registry` as `embedded://<id>`
    /// and upgrades legacy `roof_reveal` zones into generic `OcclusionHideVolume`s.
    pub fn migrate_from_json(raw: &str) -> Result<Self, String> {
        let mut val: serde_json::Value =
            serde_json::from_str(raw).map_err(|e| format!("invalid scene json: {e}"))?;
        let version = val.get("schema_version").and_then(|v| v.as_u64()).unwrap_or(1) as u32;
        if version > CURRENT_SCHEMA_VERSION {
            return Err(format!(
                "scene schema_version {version} is newer than engine v{CURRENT_SCHEMA_VERSION}"
            ));
        }
        if version < CURRENT_SCHEMA_VERSION {
            if let Some(obj) = val.as_object_mut() {
                obj.insert(
                    "schema_version".to_string(),
                    serde_json::json!(CURRENT_SCHEMA_VERSION),
                );
                if !obj.contains_key("physics") {
                    obj.insert(
                        "physics".to_string(),
                        serde_json::to_value(PhysicsSettings::default()).unwrap_or_default(),
                    );
                }
            }
        }

        let mut world: World = serde_json::from_value(val)
            .map_err(|e| format!("scene migration parse failed: {e}"))?;
        world.schema_version = CURRENT_SCHEMA_VERSION;
        world.tilemap.revision = world.tilemap.revision.max(1);
        world.asset_revision = world.asset_revision.max(1);
        world.physics_accumulator = 0.0;

        // Migrate inline legacy `voxel_assets` into in-memory `vox_registry` (`embedded://<id>`).
        if !world.voxel_assets.is_empty() {
            let legacy_models = std::mem::take(&mut world.voxel_assets);
            for model in legacy_models {
                world.vox_registry.register_embedded(model);
            }
        }
        for ent in &mut world.entities {
            if ent.vox_asset.is_none() {
                if let Some(vid) = ent.custom_vox_id {
                    ent.vox_asset = Some(format!("embedded://{vid}"));
                }
            }
        }

        // Migrate legacy `roof_reveal` zones into generic `OcclusionHideVolume`.
        let mut remaining_zones = Vec::with_capacity(world.zones.len());
        for zone in world.zones.drain(..) {
            if zone.kind == "roof_reveal" {
                world.occlusion_volumes.push(OcclusionHideVolume {
                    id: zone.id,
                    name: zone.name,
                    min: [zone.min_x, zone.y, zone.min_z],
                    max: [zone.max_x, zone.y + 0.3, zone.max_z],
                    color: zone.color,
                    target_tags: vec!["roof".to_string()],
                    active: zone.active,
                });
            } else {
                remaining_zones.push(zone);
            }
        }
        world.zones = remaining_zones;

        if world.camera_focus_entity.is_none() {
            world.camera_focus_entity = world
                .selected_entity
                .or_else(|| world.entities.iter().find(|e| e.body_type == "dynamic").map(|e| e.id));
        }

        Ok(world)
    }

    /// Serializes a clean Schema v3 persistent scene JSON without inline voxel arrays or transient state.
    pub fn to_persistent_json(&self) -> Result<String, serde_json::Error> {
        let mut clean = self.clone();
        clean.schema_version = CURRENT_SCHEMA_VERSION;
        clean.voxel_assets.clear();
        clean.collisions.clear();
        clean.noise_rings.clear();
        clean.nav_path.clear();
        clean.selected_entity = None;
        clean.selected_light = None;
        clean.selected_emitter = None;
        clean.selected_zone = None;
        clean.zone_preview = None;
        serde_json::to_string_pretty(&clean)
    }

    pub fn sync_attached_lights(&mut self) {
        let has_attached = self.lights.iter().any(|l| l.attach_entity_id.is_some());
        if !has_attached {
            return;
        }
        let xforms = self.resolve_all_world_transforms();
        for light in &mut self.lights {
            let Some(eid) = light.attach_entity_id else {
                continue;
            };
            let Some(wt) = xforms.get(&eid) else {
                continue;
            };
            let q = wt.quat();
            light.pos = (Vec3::from_array(wt.pos)
                + q * (Vec3::from_array(light.local_offset) * wt.scale))
                .to_array();
            let dir = (q * Vec3::from_array(light.local_dir)).normalize_or_zero();
            if dir.length_squared() > 1e-4 {
                light.dir = dir.to_array();
            }
        }
    }

    pub fn step_fixed(&mut self, fixed_dt: f32) {
        self.collisions = step_physics(&self.tilemap, &self.physics, &mut self.entities, fixed_dt);
        step_water_and_buoyancy(self, fixed_dt);
        self.sync_attached_lights();
    }

    pub fn step(&mut self, dt: f32) {
        let d = dt.clamp(0.0, 0.1);
        self.time += d;
        self.camera_shake = (self.camera_shake - d * 3.8).max(0.0);
        for ent in &mut self.entities {
            if ent.hit_flash > 0.0 {
                ent.hit_flash = (ent.hit_flash - d * 5.5).max(0.0);
            }
        }
        self.noise_rings.retain_mut(|np| {
            np.age += d;
            np.age < np.duration
        });

        self.physics_accumulator = (self.physics_accumulator + d).min(FIXED_PHYSICS_DT * 5.0);
        let mut stepped = false;
        let mut all_contacts = Vec::new();
        while self.physics_accumulator + 1e-5 >= FIXED_PHYSICS_DT {
            self.physics_accumulator = (self.physics_accumulator - FIXED_PHYSICS_DT).max(0.0);
            let tick_contacts =
                step_physics(&self.tilemap, &self.physics, &mut self.entities, FIXED_PHYSICS_DT);
            step_water_and_buoyancy(self, FIXED_PHYSICS_DT);
            self.sync_attached_lights();
            all_contacts.extend(tick_contacts);
            stepped = true;
        }
        if stepped {
            self.collisions = all_contacts;
        }
    }

    pub fn resolve_world_transform(&self, entity_id: u32) -> Option<WorldTransform> {
        resolve_entity_world_transform(&self.entities, entity_id)
    }

    pub fn resolve_all_world_transforms(&self) -> BTreeMap<u32, WorldTransform> {
        resolve_all_entity_world_transforms(&self.entities)
    }

    pub fn set_entity_parent(&mut self, id: u32, parent_id: Option<u32>) -> bool {
        if let Some(pid) = parent_id {
            if pid == id {
                return false;
            }
            if !self.entities.iter().any(|e| e.id == pid) {
                return false;
            }
            let mut cursor = Some(pid);
            let mut steps = 0usize;
            while let Some(anc) = cursor {
                if anc == id || steps >= 32 {
                    return false;
                }
                steps += 1;
                cursor = self
                    .entities
                    .iter()
                    .find(|e| e.id == anc)
                    .and_then(|e| e.parent_id);
            }
        }
        let Some(cur_world) = self.resolve_world_transform(id) else {
            return false;
        };
        let new_parent_world = parent_id.and_then(|pid| self.resolve_world_transform(pid));
        if let Some(ent) = self.entities.iter_mut().find(|e| e.id == id) {
            ent.parent_id = parent_id;
            if let Some(pw) = new_parent_world {
                let inv_s = 1.0 / pw.scale.max(0.05);
                let pw_inv_q = pw.quat().inverse();
                let delta = Vec3::from_array(cur_world.pos) - Vec3::from_array(pw.pos);
                ent.pos = (pw_inv_q * delta * inv_s).to_array();
                let local_q = (pw_inv_q * cur_world.quat()).normalize();
                let (ly, lp, lr) = local_q.to_euler(EulerRot::YXZ);
                ent.yaw_deg = ly.to_degrees();
                ent.pitch_deg = lp.to_degrees();
                ent.roll_deg = lr.to_degrees();
                ent.scale = (cur_world.scale * inv_s).clamp(0.1, 10.0);
            } else {
                ent.pos = cur_world.pos;
                ent.yaw_deg = cur_world.yaw_deg;
                ent.pitch_deg = cur_world.pitch_deg;
                ent.roll_deg = cur_world.roll_deg;
                ent.scale = cur_world.scale;
            }
            return true;
        }
        false
    }

    pub fn remove_entity_preserving_children(&mut self, id: u32) -> bool {
        let child_ids: Vec<u32> = self
            .entities
            .iter()
            .filter(|e| e.parent_id == Some(id))
            .map(|e| e.id)
            .collect();
        for cid in child_ids {
            self.set_entity_parent(cid, None);
        }
        let before = self.entities.len();
        self.entities.retain(|e| e.id != id);
        if self.selected_entity == Some(id) {
            self.selected_entity = None;
        }
        if self.camera_focus_entity == Some(id) {
            self.camera_focus_entity = None;
        }
        self.entities.len() != before
    }

    pub fn apply_commands(&mut self, commands: &[ScriptCommand]) {
        let mut idx_map: HashMap<u32, usize> =
            self.entities.iter().enumerate().map(|(i, e)| (e.id, i)).collect();
        let mut any_moved = false;
        for cmd in commands {
            match cmd {
                ScriptCommand::MoveEntity { id, dx, dy, dz } => {
                    if let Some(&idx) = idx_map.get(id) {
                        let ent = &mut self.entities[idx];
                        ent.pos[0] += *dx;
                        ent.pos[2] += *dz;
                        let ground = self.tilemap.get_height_world(ent.pos[0], ent.pos[2]);
                        ent.pos[1] = (ent.pos[1] + *dy).max(ground);
                        any_moved = true;
                    }
                }
                ScriptCommand::SetEntityPos { id, x, y, z } => {
                    if let Some(&idx) = idx_map.get(id) {
                        self.entities[idx].pos = [*x, *y, *z];
                        any_moved = true;
                    }
                }
                ScriptCommand::SetEntityYaw { id, yaw_deg } => {
                    if let Some(&idx) = idx_map.get(id) {
                        self.entities[idx].yaw_deg = *yaw_deg;
                    }
                }
                ScriptCommand::SetEntityColor { id, color } => {
                    if let Some(&idx) = idx_map.get(id) {
                        self.entities[idx].color = *color;
                    }
                }
                ScriptCommand::SetEntityVoxAsset { id, vox_asset } => {
                    if let Some(&idx) = idx_map.get(id) {
                        self.entities[idx].vox_asset = vox_asset.clone();
                    }
                }
                ScriptCommand::SetLight {
                    id,
                    intensity,
                    radius,
                    pos,
                } => {
                    if let Some(light) = self.lights.iter_mut().find(|l| l.id == *id) {
                        if let Some(v) = intensity {
                            light.intensity = v.clamp(0.0, 5.0);
                        }
                        if let Some(r) = radius {
                            light.radius = r.clamp(0.5, 20.0);
                        }
                        if let Some(p) = pos {
                            light.pos = *p;
                        }
                    }
                }
                ScriptCommand::SetCameraTarget { x, y } => {
                    self.camera.target = [*x, *y];
                }
                ScriptCommand::SetTile {
                    gx,
                    gy,
                    tile,
                    height,
                } => {
                    self.tilemap.set(*gx, *gy, *tile, *height);
                }
                ScriptCommand::SetNight { night } => {
                    self.settings.night = night.clamp(0.0, 1.0);
                }
                ScriptCommand::SetEmitter {
                    id,
                    enabled,
                    pos,
                    count,
                } => {
                    if let Some(em) = self.emitters.iter_mut().find(|item| item.id == *id) {
                        if let Some(en) = enabled {
                            em.enabled = *en;
                        }
                        if let Some(p) = pos {
                            em.pos = *p;
                        }
                        if let Some(c) = count {
                            if em.sim_mode == ParticleSimMode::GpuStateful {
                                em.max_particles = (*c).clamp(1, MAX_GPU_PARTICLES as u32);
                            } else {
                                em.count = (*c).clamp(1, 200);
                            }
                        }
                    }
                }
                ScriptCommand::MoveCollide { id, dx, dz } => {
                    if let Some(&idx) = idx_map.get(id) {
                        let ent = &mut self.entities[idx];
                        let [nx, nz] = move_with_collision(
                            &self.tilemap,
                            ent.pos[0],
                            ent.pos[2],
                            *dx,
                            *dz,
                            ent.radius,
                        );
                        ent.pos[0] = nx;
                        ent.pos[2] = nz;
                        let ground = self.tilemap.get_height_world(nx, nz);
                        if ent.grounded || ent.pos[1] < ground {
                            ent.pos[1] = ground;
                        }
                        any_moved = true;
                    }
                }
                ScriptCommand::ApplyImpulse { id, ix, iy, iz } => {
                    if let Some(&idx) = idx_map.get(id) {
                        let ent = &mut self.entities[idx];
                        if ent.body_type == "dynamic" {
                            let inv_m = 1.0 / ent.mass.max(0.1);
                            ent.vel[0] += *ix * inv_m;
                            ent.vel[1] += *iy * inv_m;
                            ent.vel[2] += *iz * inv_m;
                            if *iy > 0.1 {
                                ent.grounded = false;
                            }
                        }
                    }
                }
                ScriptCommand::SetVelocity { id, vx, vy, vz } => {
                    if let Some(&idx) = idx_map.get(id) {
                        let ent = &mut self.entities[idx];
                        ent.vel = [*vx, *vy, *vz];
                        if *vy > 0.1 {
                            ent.grounded = false;
                        }
                    }
                }
                ScriptCommand::SpawnNoise { pos, radius, color } => {
                    if self.noise_rings.len() >= 16 {
                        self.noise_rings.remove(0);
                    }
                    self.noise_rings.push(NoisePulse {
                        pos: *pos,
                        max_radius: radius.clamp(1.0, 18.0),
                        age: 0.0,
                        duration: 0.55,
                        color: *color,
                    });
                }
                ScriptCommand::CameraShake { amount } => {
                    self.camera_shake = (self.camera_shake + *amount).min(1.5);
                }
                ScriptCommand::CameraLookOffset { x, z } => {
                    self.camera_look_offset = [x.clamp(-3.5, 3.5), z.clamp(-3.5, 3.5)];
                }
                ScriptCommand::RemoveEntity { id } => {
                    self.remove_entity_preserving_children(*id);
                    idx_map = self.entities.iter().enumerate().map(|(i, e)| (e.id, i)).collect();
                }
                ScriptCommand::SetZoneActive { id, active } => {
                    if let Some(z) = self.zones.iter_mut().find(|z| z.id == *id) {
                        z.active = *active;
                    }
                }
                ScriptCommand::SetOcclusionVolumeActive { id, active } => {
                    if let Some(v) = self.occlusion_volumes.iter_mut().find(|v| v.id == *id) {
                        v.active = *active;
                    }
                }
                ScriptCommand::SpawnEntity {
                    name,
                    prefab,
                    x,
                    z,
                    scale,
                    color,
                    tag,
                    vox_asset,
                } => {
                    let pf = VoxelPrefab::from_str_name(prefab);
                    let eid = self.add_entity(name.clone(), pf, *x, *z, 0.0, *scale, tag.clone());
                    let new_idx = self.entities.len() - 1;
                    idx_map.insert(eid, new_idx);
                    if let Some(ent) = self.entities.get_mut(new_idx) {
                        ent.color = *color;
                        ent.vox_asset = vox_asset.clone();
                    }
                }
                ScriptCommand::SetEntityRotation {
                    id,
                    yaw_deg,
                    pitch_deg,
                    roll_deg,
                } => {
                    if let Some(&idx) = idx_map.get(id) {
                        let ent = &mut self.entities[idx];
                        ent.yaw_deg = *yaw_deg;
                        ent.pitch_deg = *pitch_deg;
                        ent.roll_deg = *roll_deg;
                    }
                }
                ScriptCommand::SetSpatialField {
                    enabled,
                    strength_scale,
                    direction_xz,
                    wave_speed,
                } => {
                    if let Some(en) = enabled {
                        self.spatial_field.enabled = *en;
                    }
                    if let Some(s) = strength_scale {
                        self.spatial_field.strength_scale = s.clamp(0.0, 20.0);
                    }
                    if let Some(d) = direction_xz {
                        self.spatial_field.direction_xz = *d;
                    }
                    if let Some(ws) = wave_speed {
                        self.spatial_field.wave_speed = ws.clamp(0.25, 60.0);
                    }
                }
                ScriptCommand::SetTileWetness { gx, gy, wetness } => {
                    self.tilemap.set_wetness(*gx, *gy, *wetness);
                }
                ScriptCommand::SetTimeOfDay { time_of_day } => {
                    self.settings.time_of_day = time_of_day.map(|v| v.clamp(0.0, 1.0));
                }
                ScriptCommand::SpawnWaterRipple {
                    x,
                    z,
                    amplitude,
                    radius,
                } => {
                    push_ripple(
                        &mut self.ripples,
                        RippleImpulse {
                            pos_xz: [*x, *z],
                            age: 0.0,
                            amplitude: *amplitude,
                            radius: *radius,
                            speed: 1.8,
                            decay: 1.1,
                        },
                    );
                }
                ScriptCommand::SpawnParticleBurst {
                    emitter_id,
                    count,
                    pos,
                } => {
                    self.burst_seq_counter = self.burst_seq_counter.wrapping_add(1);
                    if self.pending_particle_bursts.len() >= 32 {
                        self.pending_particle_bursts.remove(0);
                    }
                    self.pending_particle_bursts.push(ParticleBurstRequest {
                        seq: self.burst_seq_counter,
                        emitter_id: *emitter_id,
                        count: (*count).clamp(1, MAX_GPU_PARTICLES as u32),
                        pos: *pos,
                    });
                }
            }
        }
        if any_moved && self.physics.enabled {
            resolve_entity_overlaps(&self.tilemap, &mut self.entities, &mut self.collisions);
        }
    }

    pub fn pick_at_world(&mut self, wx: f32, wz: f32) -> (Option<u32>, Option<u32>) {
        let p = Vec2::new(wx, wz);
        let mut best_ent: Option<(u32, f32)> = None;
        let world_xforms = self.resolve_all_world_transforms();
        for ent in &self.entities {
            let wt = world_xforms
                .get(&ent.id)
                .copied()
                .unwrap_or_else(|| WorldTransform::from_entity(ent));
            let d = Vec2::new(wt.pos[0], wt.pos[2]).distance(p);
            if d < 1.35 * wt.scale && best_ent.map_or(true, |(_, bd)| d < bd) {
                best_ent = Some((ent.id, d));
            }
        }
        if let Some((eid, _)) = best_ent {
            self.selected_entity = Some(eid);
            self.selected_light = None;
            self.selected_emitter = None;
            return (Some(eid), None);
        }
        let mut best_light: Option<(u32, f32)> = None;
        for l in &self.lights {
            let d = Vec2::new(l.pos[0], l.pos[2]).distance(p);
            if d < 1.2 && best_light.map_or(true, |(_, bd)| d < bd) {
                best_light = Some((l.id, d));
            }
        }
        if let Some((lid, _)) = best_light {
            self.selected_entity = None;
            self.selected_light = Some(lid);
            self.selected_emitter = None;
            return (None, Some(lid));
        }
        let mut best_em: Option<(u32, f32)> = None;
        for em in &self.emitters {
            let d = Vec2::new(em.pos[0], em.pos[2]).distance(p);
            if d < 1.2 && best_em.map_or(true, |(_, bd)| d < bd) {
                best_em = Some((em.id, d));
            }
        }
        if let Some((em_id, _)) = best_em {
            self.selected_entity = None;
            self.selected_light = None;
            self.selected_emitter = Some(em_id);
            return (None, None);
        }
        self.selected_entity = None;
        self.selected_light = None;
        self.selected_emitter = None;
        (None, None)
    }

    /// Erases the nearest entity (using resolved `parent_id` world transforms), light, emitter, or tile.
    pub fn erase_at_world(&mut self, wx: f32, wz: f32) {
        let p = Vec2::new(wx, wz);
        let world_xforms = self.resolve_all_world_transforms();
        let mut best_ent: Option<(u32, f32)> = None;
        for ent in &self.entities {
            let wt = world_xforms
                .get(&ent.id)
                .copied()
                .unwrap_or_else(|| WorldTransform::from_entity(ent));
            let d = Vec2::new(wt.pos[0], wt.pos[2]).distance(p);
            if d < 1.2 * wt.scale.max(0.5) && best_ent.map_or(true, |(_, bd)| d < bd) {
                best_ent = Some((ent.id, d));
            }
        }
        if let Some((eid, _)) = best_ent {
            self.remove_entity_preserving_children(eid);
            return;
        }
        if let Some(pos) = self
            .lights
            .iter()
            .position(|l| Vec2::new(l.pos[0], l.pos[2]).distance(p) < 1.1)
        {
            let id = self.lights[pos].id;
            self.lights.remove(pos);
            if self.selected_light == Some(id) {
                self.selected_light = None;
            }
            return;
        }
        if let Some(pos) = self
            .emitters
            .iter()
            .position(|em| Vec2::new(em.pos[0], em.pos[2]).distance(p) < 1.15)
        {
            let id = self.emitters[pos].id;
            self.emitters.remove(pos);
            if self.selected_emitter == Some(id) {
                self.selected_emitter = None;
            }
            return;
        }
        self.tilemap.set(wx.floor() as i32, wz.floor() as i32, 0, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_build_and_serialize() {
        for tpl in ["arpg", "tactics", "platformer", "night_raid"] {
            let world = World::from_template(tpl);
            assert!(!world.entities.is_empty());
            assert!(!world.lights.is_empty());
            let json = world.to_persistent_json().unwrap();
            let back = World::migrate_from_json(&json).unwrap();
            assert_eq!(back.template_name, tpl);
            assert_eq!(back.schema_version, CURRENT_SCHEMA_VERSION);
            assert!(back.voxel_assets.is_empty(), "v3 persistent scene must not inline voxel arrays");
        }
    }

    #[test]
    fn script_commands_update_world() {
        let mut world = World::template_arpg();
        let hero_id = world.selected_entity.unwrap();
        let start_x = world.entities.iter().find(|e| e.id == hero_id).unwrap().pos[0];
        world.apply_commands(&[
            ScriptCommand::MoveEntity {
                id: hero_id,
                dx: 1.5,
                dy: 0.0,
                dz: 0.0,
            },
            ScriptCommand::SetNight { night: 0.8 },
        ]);
        let end_x = world.entities.iter().find(|e| e.id == hero_id).unwrap().pos[0];
        assert!((end_x - (start_x + 1.5)).abs() < 1e-4);
        assert!((world.settings.night - 0.8).abs() < 1e-4);
    }

    #[test]
    fn camera_ground_roundtrip_is_finite() {
        let cam = Camera25D::default();
        let hit = cam.ndc_to_ground(0.0, 0.0, 480, 270);
        assert!(hit[0].is_finite() && hit[1].is_finite());
        assert!((hit[0] - cam.target[0]).abs() < 1.0);
    }

    #[test]
    fn magicavoxel_binary_roundtrip_works() {
        let chest = VoxelModel::sample_chest(1);
        let bytes = chest.to_vox_bytes();
        assert_eq!(&bytes[0..4], b"VOX ");
        let parsed = VoxelModel::from_vox_bytes(2, "roundtrip", &bytes).unwrap();
        assert_eq!(parsed.size, chest.size);
        assert_eq!(parsed.voxels.len(), chest.voxels.len());
    }

    #[test]
    fn astar_routes_across_wooden_bridge_around_river() {
        let world = World::template_arpg();
        let path = find_path_25d(&world.tilemap, [10.0, 10.0], [18.5, 10.5], 1);
        assert!(path.len() >= 8);
        for pt in &path {
            let idx = world
                .tilemap
                .index(pt[0].floor() as i32, pt[2].floor() as i32)
                .unwrap();
            assert_ne!(world.tilemap.tiles[idx], 4);
        }
    }

    #[test]
    fn particle_emitters_serialize_and_script_update() {
        let mut world = World::template_arpg();
        assert!(world.emitters.len() >= 3);
        let em_id = world.emitters[0].id;
        world.apply_commands(&[ScriptCommand::SetEmitter {
            id: em_id,
            enabled: Some(false),
            pos: Some([12.0, 1.5, 8.0]),
            count: Some(80),
        }]);
        let em = world.emitters.iter().find(|e| e.id == em_id).unwrap();
        assert!(!em.enabled);
        assert_eq!(em.count, 80);
        assert!((em.pos[0] - 12.0).abs() < 1e-4);
    }

    #[test]
    fn audio_and_dialogue_story_serialize_cleanly() {
        let world = World::template_arpg();
        assert!(world.sfx_assets.len() >= 6);
        assert!(world.dialogue_nodes.len() >= 3);
        let json = serde_json::to_string(&world).unwrap();
        let back: World = serde_json::from_str(&json).unwrap();
        assert_eq!(back.sfx_assets.len(), world.sfx_assets.len());
        assert_eq!(back.dialogue_nodes[0].id, "intro");
    }

    #[test]
    fn night_raid_collision_and_raycast_block_walls() {
        let world = World::template_night_raid();
        let moved = move_with_collision(&world.tilemap, 8.5, 4.5, 0.0, 1.0, 0.32);
        assert!(moved[1] < 5.0, "actor must stop outside clinic wall");
        let hit = raycast_world(&world.tilemap, &world.entities, 8.5, 3.5, 0.0, 1.0, 10.0, None);
        assert!(hit.hit && hit.hit_wall);
        assert!(hit.z >= 4.9 && hit.z <= 5.2);
        assert!(!has_line_of_sight(&world.tilemap, 8.5, 3.5, 8.5, 8.5));
    }

    #[test]
    fn physics_entity_circle_box_separation_and_contacts() {
        let mut world = World::template_arpg();
        world.entities.clear();
        world.physics.enabled = true;

        let box_id = world.add_entity("Crate", VoxelPrefab::Crate, 10.0, 10.0, 0.0, 1.0, "prop");
        let hero_id = world.add_entity("ActorA", VoxelPrefab::Hero, 10.4, 10.0, 0.0, 1.0, "actor");
        let hero2_id = world.add_entity("ActorB", VoxelPrefab::Hero, 12.0, 10.0, 0.0, 1.0, "npc");
        let hero3_id = world.add_entity("ActorC", VoxelPrefab::Hero, 12.2, 10.0, 0.0, 1.0, "npc");

        if let Some(crate_ent) = world.entities.iter_mut().find(|e| e.id == box_id) {
            crate_ent.body_type = "static".into();
            crate_ent.collider_shape = "box".into();
            crate_ent.half_extents = [0.6, 0.6];
        }
        if let Some(hero_ent) = world.entities.iter_mut().find(|e| e.id == hero_id) {
            hero_ent.body_type = "dynamic".into();
            hero_ent.collider_shape = "circle".into();
            hero_ent.radius = 0.38;
        }

        world.step(FIXED_PHYSICS_DT);
        let crate_pos = world.entities.iter().find(|e| e.id == box_id).unwrap().pos;
        let hero_pos = world.entities.iter().find(|e| e.id == hero_id).unwrap().pos;
        assert!((crate_pos[0] - 10.0).abs() < 1e-4, "static crate should not move");
        assert!(hero_pos[0] >= 10.95, "dynamic body must separate outside static box");

        let h2_x = world.entities.iter().find(|e| e.id == hero2_id).unwrap().pos[0];
        let h3_x = world.entities.iter().find(|e| e.id == hero3_id).unwrap().pos[0];
        assert!((h3_x - h2_x) >= 0.67, "dynamic circles must push apart");
        assert!(!world.collisions.is_empty(), "collision contacts must be recorded");
    }

    #[test]
    fn physics_impulse_gravity_and_ground_landing() {
        let mut world = World::template_arpg();
        let hero_id = world.selected_entity.unwrap();
        world.apply_commands(&[ScriptCommand::ApplyImpulse {
            id: hero_id,
            ix: 0.0,
            iy: 7.5,
            iz: 0.0,
        }]);
        world.step(0.05);
        let airborne = world.entities.iter().find(|e| e.id == hero_id).unwrap();
        assert!(!airborne.grounded);
        assert!(airborne.pos[1] > 0.2);

        for _ in 0..80 {
            world.step(0.02);
        }
        let landed = world.entities.iter().find(|e| e.id == hero_id).unwrap();
        assert!(landed.grounded);
        assert!(landed.vel[1].abs() < 1e-3);
    }

    #[test]
    fn physics_layer_mask_filtering_and_box_raycast() {
        let mut world = World::template_arpg();
        world.entities.clear();
        let box_id = world.add_entity("Crate", VoxelPrefab::Crate, 10.0, 10.0, 0.0, 1.0, "prop");
        let ghost_id = world.add_entity("Ghost", VoxelPrefab::Hero, 10.2, 10.0, 0.0, 1.0, "ghost");

        if let Some(crate_ent) = world.entities.iter_mut().find(|e| e.id == box_id) {
            crate_ent.body_type = "static".into();
            crate_ent.collider_shape = "box".into();
            crate_ent.half_extents = [0.6, 0.6];
            crate_ent.layer = 1 << 0;
            crate_ent.mask = 1 << 0;
        }
        if let Some(ghost_ent) = world.entities.iter_mut().find(|e| e.id == ghost_id) {
            ghost_ent.body_type = "dynamic".into();
            ghost_ent.layer = 1 << 2;
            ghost_ent.mask = 1 << 2;
        }
        world.step(FIXED_PHYSICS_DT);
        let ghost_x = world.entities.iter().find(|e| e.id == ghost_id).unwrap().pos[0];
        assert!((ghost_x - 10.2).abs() < 1e-3);

        if let Some(ghost_ent) = world.entities.iter_mut().find(|e| e.id == ghost_id) {
            ghost_ent.mask = 0xFFFF;
        }
        if let Some(crate_ent) = world.entities.iter_mut().find(|e| e.id == box_id) {
            crate_ent.mask = 0xFFFF;
        }
        world.step(FIXED_PHYSICS_DT);
        let separated_x = world.entities.iter().find(|e| e.id == ghost_id).unwrap().pos[0];
        assert!(separated_x > 10.8);

        let hit = raycast_world(
            &world.tilemap,
            &world.entities,
            7.0,
            10.0,
            1.0,
            0.0,
            8.0,
            Some(ghost_id),
        );
        assert!(hit.hit && !hit.hit_wall);
        assert_eq!(hit.entity_id, Some(box_id));
        assert!((hit.x - 9.4).abs() < 0.12);
    }

    #[test]
    fn fixed_timestep_determinism_60hz_vs_120hz() {
        let mut w60 = World::template_arpg();
        let mut w120 = World::template_arpg();
        let hero60 = w60.selected_entity.unwrap();
        let hero120 = w120.selected_entity.unwrap();
        w60.apply_commands(&[ScriptCommand::ApplyImpulse {
            id: hero60,
            ix: 2.0,
            iy: 7.2,
            iz: 0.0,
        }]);
        w120.apply_commands(&[ScriptCommand::ApplyImpulse {
            id: hero120,
            ix: 2.0,
            iy: 7.2,
            iz: 0.0,
        }]);

        for _ in 0..30 {
            w60.step(1.0 / 60.0);
        }
        for _ in 0..60 {
            w120.step(1.0 / 120.0);
        }
        let p60 = w60.entities.iter().find(|e| e.id == hero60).unwrap().pos;
        let p120 = w120.entities.iter().find(|e| e.id == hero120).unwrap().pos;
        assert!((p60[0] - p120[0]).abs() < 1e-3);
        assert!((p60[1] - p120[1]).abs() < 1e-3);
    }

    #[test]
    fn ccd_prevents_high_speed_wall_tunneling() {
        let mut world = World::template_night_raid();
        world.entities.clear();
        let runner = world.add_entity("Dash", VoxelPrefab::Hero, 8.5, 4.2, 0.0, 1.0, "actor");
        world.apply_commands(&[ScriptCommand::SetVelocity {
            id: runner,
            vx: 0.0,
            vy: 0.0,
            vz: 120.0,
        }]);
        world.step(FIXED_PHYSICS_DT);
        let pos = world.entities.iter().find(|e| e.id == runner).unwrap().pos;
        assert!(pos[2] < 5.0);
    }

    #[test]
    fn trigger_sensor_emits_contact_without_pushing_bodies() {
        let mut world = World::template_arpg();
        world.entities.clear();
        let sensor_id = world.add_entity("Plate", VoxelPrefab::Crate, 10.0, 10.0, 0.0, 1.0, "trigger");
        let hero_id = world.add_entity("Actor", VoxelPrefab::Hero, 10.1, 10.0, 0.0, 1.0, "actor");
        if let Some(s) = world.entities.iter_mut().find(|e| e.id == sensor_id) {
            s.is_trigger = true;
            s.solid = false;
            s.half_extents = [0.6, 0.6];
        }
        world.step(FIXED_PHYSICS_DT);
        let hero_x = world.entities.iter().find(|e| e.id == hero_id).unwrap().pos[0];
        assert!((hero_x - 10.1).abs() < 1e-3);
        assert!(world.collisions.iter().any(|c| c.is_trigger));
    }

    #[test]
    fn schema_v2_migrates_inline_vox_and_roof_reveal_to_v3() {
        let mut world = World::template_arpg();
        world.zones.push(Zone {
            id: "legacy_roof".to_string(),
            name: "Legacy Roof".to_string(),
            kind: "roof_reveal".to_string(),
            min_x: 4.0,
            min_z: 4.0,
            max_x: 8.0,
            max_z: 8.0,
            y: 1.2,
            color: [0.3, 0.3, 0.4],
            event_name: String::new(),
            active: true,
            meta_json: String::new(),
        });
        world.voxel_assets = vec![VoxelModel::sample_chest(777)];
        let vox_ent = world.add_entity("LegacyChest", VoxelPrefab::Crate, 9.0, 9.0, 0.0, 1.0, "vox");
        if let Some(e) = world.entities.iter_mut().find(|e| e.id == vox_ent) {
            e.custom_vox_id = Some(777);
            e.vox_asset = None;
        }
        let mut legacy_val = serde_json::to_value(&world).unwrap();
        legacy_val.as_object_mut().unwrap().insert("schema_version".into(), serde_json::json!(2));

        let migrated = World::migrate_from_json(&legacy_val.to_string()).unwrap();
        assert_eq!(migrated.schema_version, CURRENT_SCHEMA_VERSION);
        assert!(migrated.voxel_assets.is_empty());
        assert!(migrated.vox_registry.contains("embedded://777"));
        let ent = migrated.entities.iter().find(|e| e.id == vox_ent).unwrap();
        assert_eq!(ent.vox_asset.as_deref(), Some("embedded://777"));
        assert!(migrated.occlusion_volumes.iter().any(|v| v.id == "legacy_roof"));
        assert!(!migrated.zones.iter().any(|z| z.kind == "roof_reveal"));
    }

    #[test]
    fn parent_child_transform_propagation_physics_raycast_and_erase() {
        let mut world = World::template_arpg();
        world.entities.clear();
        let p_id = world.add_entity("Parent", VoxelPrefab::Crate, 10.0, 10.0, 0.0, 1.0, "parent");
        let c_id = world.add_entity("Child", VoxelPrefab::Crate, 12.0, 10.0, 0.0, 1.0, "child");
        assert!(world.set_entity_parent(c_id, Some(p_id)));
        assert!(!world.set_entity_parent(p_id, Some(p_id)));
        assert!(!world.set_entity_parent(p_id, Some(c_id)));

        // Rotate parent 90 deg and move to (13, 10) -> child world pos is (13, 8)
        if let Some(p) = world.entities.iter_mut().find(|e| e.id == p_id) {
            p.pos[0] = 13.0;
            p.yaw_deg = 90.0;
        }
        let cwt = world.resolve_world_transform(c_id).unwrap();
        assert!((cwt.pos[0] - 13.0).abs() < 1e-3);
        assert!((cwt.pos[2] - 8.0).abs() < 1e-3);
        assert!((cwt.yaw_deg - 90.0).abs() < 1e-3);

        // 1. Physics collider on child must push overlapping dynamic body at child's WORLD pos (13, 8)
        let dyn_id = world.add_entity("Dyn", VoxelPrefab::Hero, 13.2, 8.0, 0.0, 1.0, "actor");
        world.step(FIXED_PHYSICS_DT);
        let dyn_pos = world.entities.iter().find(|e| e.id == dyn_id).unwrap().pos;
        assert!(
            dyn_pos[0] > 13.6,
            "dynamic body must separate from parented child collider at world (13, 8), got x={}",
            dyn_pos[0]
        );

        // 2. Raycast must hit child at its world position (13, 8)
        let hit = raycast_world(&world.tilemap, &world.entities, 10.0, 8.0, 1.0, 0.0, 6.0, None);
        assert_eq!(hit.entity_id, Some(c_id));

        // 3. erase_at_world at child's world position (13, 8) must erase child (not miss it!)
        world.erase_at_world(13.0, 8.0);
        assert!(!world.entities.iter().any(|e| e.id == c_id));
        assert!(world.entities.iter().any(|e| e.id == p_id));
    }

    #[test]
    fn physics_is_deterministic_regardless_of_entity_vec_order() {
        let mut w_a = World::template_arpg();
        let mut w_b = World::template_arpg();
        w_a.entities.clear();
        w_b.entities.clear();

        let a1 = w_a.add_entity("A", VoxelPrefab::Hero, 10.0, 10.0, 0.0, 1.0, "actor");
        let a2 = w_a.add_entity("B", VoxelPrefab::Hero, 10.2, 10.05, 0.0, 1.0, "actor");
        let a3 = w_a.add_entity("C", VoxelPrefab::Hero, 10.1, 10.2, 0.0, 1.0, "actor");

        w_b.entities = w_a.entities.clone();
        w_b.entities.reverse();

        for _ in 0..20 {
            w_a.step(FIXED_PHYSICS_DT);
            w_b.step(FIXED_PHYSICS_DT);
        }
        for id in [a1, a2, a3] {
            let pa = w_a.entities.iter().find(|e| e.id == id).unwrap().pos;
            let pb = w_b.entities.iter().find(|e| e.id == id).unwrap().pos;
            assert!((pa[0] - pb[0]).abs() < 1e-5 && (pa[2] - pb[2]).abs() < 1e-5);
        }
    }

    #[test]
    fn kinematic_body_moves_by_velocity_and_pushes_dynamic_body() {
        let mut world = World::template_arpg();
        world.entities.clear();
        let kin_id = world.add_entity("Mover", VoxelPrefab::Crate, 10.0, 10.0, 0.0, 1.0, "mover");
        let dyn_id = world.add_entity("Box", VoxelPrefab::Crate, 10.8, 10.0, 0.0, 1.0, "box");
        if let Some(k) = world.entities.iter_mut().find(|e| e.id == kin_id) {
            k.body_type = "kinematic".to_string();
            k.vel = [4.0, 0.0, 0.0];
            k.radius = 0.45;
        }
        if let Some(d) = world.entities.iter_mut().find(|e| e.id == dyn_id) {
            d.body_type = "dynamic".to_string();
            d.radius = 0.45;
        }
        for _ in 0..10 {
            world.step(FIXED_PHYSICS_DT);
        }
        let kx = world.entities.iter().find(|e| e.id == kin_id).unwrap().pos[0];
        let dx = world.entities.iter().find(|e| e.id == dyn_id).unwrap().pos[0];
        assert!(kx > 10.5);
        assert!(dx > kx + 0.7);
    }

    #[test]
    fn ui_render_commands_serialize_cleanly() {
        let cmds = vec![
            UiRenderCommand::Panel {
                x: 8,
                y: 8,
                w: 140,
                h: 36,
                ramp_id: 1,
                border_ramp_id: Some(2),
                nine_slice: true,
            },
            UiRenderCommand::Text {
                x: 16,
                y: 16,
                text: "PPPixel".to_string(),
                ramp_id: 4,
                scale: 1,
            },
        ];
        let json = serde_json::to_string(&cmds).unwrap();
        let back: Vec<UiRenderCommand> = serde_json::from_str(&json).unwrap();
        assert_eq!(back.len(), 2);
    }

    #[test]
    fn entity_3d_euler_parent_child_and_v3_backward_compat() {
        let mut world = World::template_arpg();
        world.entities.clear();
        let p_id = world.add_entity("Parent", VoxelPrefab::Crate, 4.0, 6.0, 30.0, 1.5, "parent");
        let c_id = world.add_entity("Child", VoxelPrefab::Crate, 6.0, 8.0, 15.0, 0.8, "child");
        if let Some(p) = world.entities.iter_mut().find(|e| e.id == p_id) {
            p.pitch_deg = 20.0;
            p.roll_deg = -12.0;
        }
        if let Some(c) = world.entities.iter_mut().find(|e| e.id == c_id) {
            c.pitch_deg = -8.0;
            c.roll_deg = 14.0;
        }
        let before = world.resolve_world_transform(c_id).unwrap();
        assert!(world.set_entity_parent(c_id, Some(p_id)));
        let after = world.resolve_world_transform(c_id).unwrap();
        for i in 0..3 {
            assert!((before.pos[i] - after.pos[i]).abs() < 1e-4);
        }
        assert!((before.quat().dot(after.quat()).abs() - 1.0).abs() < 1e-4);

        // Backward-compat: strip all V4 fields from serialized JSON and deserialize cleanly
        let mut val: serde_json::Value =
            serde_json::from_str(&world.to_persistent_json().unwrap()).unwrap();
        if let Some(obj) = val.as_object_mut() {
            obj.remove("spatial_field");
            obj.remove("water_surface");
            obj.remove("ripples");
            if let Some(ents) = obj.get_mut("entities").and_then(|v| v.as_array_mut()) {
                for e in ents {
                    if let Some(eo) = e.as_object_mut() {
                        eo.remove("pitch_deg");
                        eo.remove("roll_deg");
                        eo.remove("sway_strength");
                        eo.remove("field_emitter");
                        eo.remove("buoyancy");
                    }
                }
            }
        }
        let restored: World = serde_json::from_value(val).unwrap();
        assert_eq!(restored.schema_version, CURRENT_SCHEMA_VERSION);
        assert!(!restored.spatial_field.enabled);
        assert!(!restored.water_surface.enabled);
    }

    #[test]
    fn tilemap_wetness_bounds_and_shore_dist_bfs() {
        let mut tm = TileMap::new(10, 10, 4);
        for gy in 0..10 {
            tm.set(0, gy, 1, 1);
        }
        let rev0 = tm.revision;
        tm.set_wetness(-1, 0, 200);
        tm.set_wetness(99, 0, 200);
        assert_eq!(tm.revision, rev0);
        tm.set_wetness(0, 5, 255);
        assert_eq!(tm.revision, rev0 + 1);
        assert!((tm.wetness_at(0, 5) - 1.0).abs() < 1e-5);

        let rgba = tm.build_surface_field_rgba8();
        assert_eq!(rgba.len(), 10 * 10 * 4);
        let b_at = |gx: usize, gy: usize| rgba[(gy * 10 + gx) * 4 + 2];
        assert_eq!(b_at(0, 5), 0);
        assert!(b_at(1, 5) > 0);
        assert!(b_at(2, 5) > b_at(1, 5));
        assert!(b_at(4, 5) > b_at(2, 5));
        assert_eq!(rgba[(5 * 10) * 4 + 1], 255);
    }
}
