use glam::{IVec2, Vec2, Vec3};
use serde::{Deserialize, Serialize};

use crate::error::{EngineError, EngineResult, ErrorStage};

pub const OVERSCAN_PX: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WorldPos25D {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl WorldPos25D {
    pub const ZERO: Self = Self {
        x: 0.0,
        y: 0.0,
        z: 0.0,
    };

    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }

    pub fn xy(self) -> Vec2 {
        Vec2::new(self.x, self.y)
    }

    pub fn as_vec3(self) -> Vec3 {
        Vec3::new(self.x, self.y, self.z)
    }
}

impl Default for WorldPos25D {
    fn default() -> Self {
        Self::ZERO
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Camera25DConfig {
    pub virtual_width: u32,
    pub virtual_height: u32,
    pub pixels_per_unit: f32,
    pub foreshorten_y: f32,
    pub height_scale_y: f32,
}

impl Default for Camera25DConfig {
    fn default() -> Self {
        Self {
            virtual_width: 480,
            virtual_height: 270,
            pixels_per_unit: 32.0,
            foreshorten_y: 0.75,
            height_scale_y: 1.0,
        }
    }
}

impl Camera25DConfig {
    pub fn validate(&self) -> EngineResult<()> {
        if self.virtual_width < 64 || self.virtual_height < 64 {
            return Err(EngineError::Validation {
                stage: ErrorStage::Spatial,
                message: format!(
                    "virtual resolution {}x{} must be at least 64x64",
                    self.virtual_width, self.virtual_height
                ),
            });
        }
        if !self.pixels_per_unit.is_finite() || self.pixels_per_unit <= 0.0 {
            return Err(EngineError::Validation {
                stage: ErrorStage::Spatial,
                message: format!("pixels_per_unit must be > 0, got {}", self.pixels_per_unit),
            });
        }
        if !(0.5..=1.0).contains(&self.foreshorten_y) {
            return Err(EngineError::Validation {
                stage: ErrorStage::Spatial,
                message: format!(
                    "foreshorten_y must be in [0.5, 1.0], got {}",
                    self.foreshorten_y
                ),
            });
        }
        if !self.height_scale_y.is_finite() || self.height_scale_y <= 0.0 {
            return Err(EngineError::Validation {
                stage: ErrorStage::Spatial,
                message: format!("height_scale_y must be > 0, got {}", self.height_scale_y),
            });
        }
        Ok(())
    }

    pub fn stage_texture_size(&self) -> [u32; 2] {
        [
            self.virtual_width + OVERSCAN_PX,
            self.virtual_height + OVERSCAN_PX,
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IntegerPresentFit {
    pub scale: u32,
    pub rect_x: i32,
    pub rect_y: i32,
    pub rect_w: u32,
    pub rect_h: u32,
}

pub fn compute_integer_present_fit(
    window_width: u32,
    window_height: u32,
    virtual_width: u32,
    virtual_height: u32,
) -> IntegerPresentFit {
    let scale_x = window_width / virtual_width.max(1);
    let scale_y = window_height / virtual_height.max(1);
    let scale = scale_x.min(scale_y).max(1);
    let rect_w = virtual_width.saturating_mul(scale);
    let rect_h = virtual_height.saturating_mul(scale);
    let rect_x = (window_width as i32 - rect_w as i32) / 2;
    let rect_y = (window_height as i32 - rect_h as i32) / 2;
    IntegerPresentFit {
        scale,
        rect_x,
        rect_y,
        rect_w,
        rect_h,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SubpixelCameraState {
    pub cam_world: Vec2,
    pub cam_snap_px: IVec2,
    pub cam_frac_px: Vec2,
    pub present_offset_phys: IVec2,
    pub stage_tex_size: [u32; 2],
}

#[derive(Debug, Clone, PartialEq)]
pub struct ViewportTransform {
    pub config: Camera25DConfig,
    pub camera: SubpixelCameraState,
    pub present: IntegerPresentFit,
    pub window_size: [u32; 2],
}

impl ViewportTransform {
    pub fn new(
        config: Camera25DConfig,
        cam_world: Vec2,
        window_width: u32,
        window_height: u32,
    ) -> Self {
        let present = compute_integer_present_fit(
            window_width,
            window_height,
            config.virtual_width,
            config.virtual_height,
        );
        let cam_px_x = cam_world.x * config.pixels_per_unit;
        let cam_px_y = cam_world.y * config.foreshorten_y * config.pixels_per_unit;
        let snap_x = cam_px_x.floor() as i32;
        let snap_y = cam_px_y.floor() as i32;
        let frac_x = cam_px_x - snap_x as f32;
        let frac_y = cam_px_y - snap_y as f32;
        let scale_f = present.scale as f32;
        let present_offset_phys = IVec2::new(
            -(frac_x * scale_f).round() as i32,
            -(frac_y * scale_f).round() as i32,
        );
        let stage_tex_size = config.stage_texture_size();
        Self {
            config,
            camera: SubpixelCameraState {
                cam_world,
                cam_snap_px: IVec2::new(snap_x, snap_y),
                cam_frac_px: Vec2::new(frac_x, frac_y),
                present_offset_phys,
                stage_tex_size,
            },
            present,
            window_size: [window_width, window_height],
        }
    }

    /// Projects a world 2.5D position into the snapped `(W_vis + 2) x (H_vis + 2)` stage texture.
    pub fn world_to_stage_px(&self, pos: WorldPos25D) -> Vec2 {
        let half_w = self.config.virtual_width as f32 * 0.5 + 1.0;
        let half_h = self.config.virtual_height as f32 * 0.5 + 1.0;
        let world_px_x = pos.x * self.config.pixels_per_unit;
        let world_px_y = (pos.y * self.config.foreshorten_y - pos.z * self.config.height_scale_y)
            * self.config.pixels_per_unit;
        Vec2::new(
            world_px_x - self.camera.cam_snap_px.x as f32 + half_w,
            world_px_y - self.camera.cam_snap_px.y as f32 + half_h,
        )
    }

    /// Projects a world 2.5D position into physical screen pixels for crisp native UI anchoring.
    pub fn world_to_phys_ui(&self, pos: WorldPos25D) -> Vec2 {
        let stage_px = self.world_to_stage_px(pos);
        let vis_px = stage_px - Vec2::splat(1.0);
        let scale_f = self.present.scale as f32;
        Vec2::new(
            self.present.rect_x as f32 + vis_px.x * scale_f + self.camera.present_offset_phys.x as f32,
            self.present.rect_y as f32 + vis_px.y * scale_f + self.camera.present_offset_phys.y as f32,
        )
    }

    /// Inverse-maps a physical window pixel into the overscanned stage texture coordinate.
    /// Returns `None` if outside the presented visible stage rectangle.
    pub fn phys_to_stage_px(&self, phys: Vec2) -> Option<Vec2> {
        let rx = self.present.rect_x as f32;
        let ry = self.present.rect_y as f32;
        let rw = self.present.rect_w as f32;
        let rh = self.present.rect_h as f32;
        if phys.x < rx || phys.x >= rx + rw || phys.y < ry || phys.y >= ry + rh {
            return None;
        }
        let scale_f = self.present.scale as f32;
        let vis_x = (phys.x - rx - self.camera.present_offset_phys.x as f32) / scale_f;
        let vis_y = (phys.y - ry - self.camera.present_offset_phys.y as f32) / scale_f;
        Some(Vec2::new(vis_x + 1.0, vis_y + 1.0))
    }

    /// Inverse-maps a stage pixel onto the horizontal ground plane at elevation `ground_z`.
    pub fn stage_px_to_world_at_z(&self, stage_px: Vec2, ground_z: f32) -> WorldPos25D {
        let half_w = self.config.virtual_width as f32 * 0.5 + 1.0;
        let half_h = self.config.virtual_height as f32 * 0.5 + 1.0;
        let world_px_x = stage_px.x - half_w + self.camera.cam_snap_px.x as f32;
        let world_px_y = stage_px.y - half_h + self.camera.cam_snap_px.y as f32;
        let x = world_px_x / self.config.pixels_per_unit;
        let y = (world_px_y / self.config.pixels_per_unit + ground_z * self.config.height_scale_y)
            / self.config.foreshorten_y;
        WorldPos25D::new(x, y, ground_z)
    }

    pub fn phys_to_world_at_z(&self, phys: Vec2, ground_z: f32) -> Option<WorldPos25D> {
        let stage_px = self.phys_to_stage_px(phys)?;
        Some(self.stage_px_to_world_at_z(stage_px, ground_z))
    }

    /// Deterministic 2.5D sort depth key normalized into `[0.0, 1.0]` for fragment depth writing.
    pub fn compute_normalized_depth(y_world: f32, world_height: f32, y_min: f32, y_max: f32) -> f32 {
        let span = (y_max - y_min).max(1.0);
        let y_norm = ((y_world - y_min) / span).clamp(0.0, 1.0);
        let z_bias = (world_height * 0.0025).clamp(0.0, 0.25);
        (1.0 - y_norm - z_bias).clamp(0.0, 1.0)
    }
}
