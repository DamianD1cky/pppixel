use pppixel_core::{MaterialType, StyleDna, VoxelCell, VoxelModel, MAX_VOX_DIM};
use serde::{Deserialize, Serialize};

use crate::DenseVoxelGrid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoolMode {
    Add,
    Subtract,
}

impl Default for BoolMode {
    fn default() -> Self {
        Self::Add
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MirrorAxis {
    X,
    Z,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlopeDir {
    PosX,
    NegX,
    PosZ,
    NegZ,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OpMaterialStyle {
    #[serde(default)]
    pub ramp_id: Option<u8>,
    #[serde(default)]
    pub color: Option<[u8; 3]>,
    #[serde(default)]
    pub material: Option<MaterialType>,
    #[serde(default)]
    pub emissive: u8,
    #[serde(default)]
    pub part_id: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum BuildOp {
    Box {
        min: [i32; 3],
        max: [i32; 3],
        #[serde(default)]
        boolean: BoolMode,
        #[serde(flatten)]
        style: OpMaterialStyle,
    },
    Cylinder {
        center_xz: [f32; 2],
        y_min: i32,
        y_max: i32,
        radius: f32,
        #[serde(default)]
        boolean: BoolMode,
        #[serde(flatten)]
        style: OpMaterialStyle,
    },
    Sphere {
        center: [f32; 3],
        radius: f32,
        #[serde(default)]
        boolean: BoolMode,
        #[serde(flatten)]
        style: OpMaterialStyle,
    },
    GableRoof {
        min: [i32; 3],
        max: [i32; 3],
        #[serde(default = "default_ridge_axis")]
        ridge_axis: MirrorAxis,
        #[serde(default)]
        boolean: BoolMode,
        #[serde(flatten)]
        style: OpMaterialStyle,
    },
    SlopeRoof {
        min: [i32; 3],
        max: [i32; 3],
        slope_dir: SlopeDir,
        #[serde(default)]
        boolean: BoolMode,
        #[serde(flatten)]
        style: OpMaterialStyle,
    },
    Arch {
        min: [i32; 3],
        max: [i32; 3],
        #[serde(default = "default_ridge_axis")]
        axis: MirrorAxis,
        #[serde(default)]
        boolean: BoolMode,
        #[serde(flatten)]
        style: OpMaterialStyle,
    },
    Mirror {
        axis: MirrorAxis,
    },
    Bevel {
        #[serde(default = "default_bevel_passes")]
        passes: u8,
    },
}

fn default_ridge_axis() -> MirrorAxis {
    MirrorAxis::Z
}

fn default_bevel_passes() -> u8 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoxBuildSpec {
    pub name: String,
    /// Explicit voxel dimensions `[sx, sy, sz]` (1..=256). Takes precedence if non-zero.
    #[serde(default)]
    pub size: Option<[u16; 3]>,
    /// World-space dimensions in meters; multiplied by `style.scale.vox_per_meter` when `size` is omitted.
    #[serde(default)]
    pub size_meters: Option<[f32; 3]>,
    #[serde(default)]
    pub default_ramp_id: Option<u8>,
    #[serde(default)]
    pub ops: Vec<BuildOp>,
}

impl VoxBuildSpec {
    pub fn resolve_size(&self, style: &StyleDna) -> Result<[u16; 3], String> {
        if let Some(sz) = self.size {
            for (i, &d) in sz.iter().enumerate() {
                if d == 0 || d > MAX_VOX_DIM {
                    return Err(format!("spec.size[{i}] = {d} out of range 1..={MAX_VOX_DIM}"));
                }
            }
            return Ok(sz);
        }
        if let Some(meters) = self.size_meters {
            let vpm = style.scale.vox_per_meter.clamp(4.0, 64.0);
            let mut out = [1u16; 3];
            for i in 0..3 {
                let v = (meters[i] * vpm).round() as i32;
                if v < 1 || v > MAX_VOX_DIM as i32 {
                    return Err(format!(
                        "spec.size_meters[{i}]={} * vox_per_meter={vpm} -> {v} out of range 1..={MAX_VOX_DIM}",
                        meters[i]
                    ));
                }
                out[i] = v as u16;
            }
            return Ok(out);
        }
        Err("VoxBuildSpec requires either `size` or `size_meters`".to_string())
    }
}

fn resolve_op_cell_proto(
    op_style: &OpMaterialStyle,
    default_ramp_id: Option<u8>,
    style: &StyleDna,
) -> ([u8; 4], u8, MaterialType, u8, u16) {
    let ramp_id = op_style
        .ramp_id
        .or(default_ramp_id)
        .or_else(|| {
            op_style
                .color
                .and_then(|rgb| style.palette.quantize_to_ramp(rgb, op_style.material))
        })
        .or_else(|| style.palette.ramps.first().map(|r| r.id))
        .unwrap_or(1);

    let ramp = style.palette.find_ramp(ramp_id);
    let rgb = op_style
        .color
        .or_else(|| ramp.and_then(|r| r.base_rgb().ok()))
        .unwrap_or([160, 160, 168]);
    let mat = op_style
        .material
        .or_else(|| ramp.map(|r| r.material))
        .unwrap_or(MaterialType::Matte);
    let emissive = if mat == MaterialType::Emissive {
        op_style.emissive.max(200)
    } else {
        op_style.emissive
    };
    ([rgb[0], rgb[1], rgb[2], 255], ramp_id, mat, emissive, op_style.part_id)
}

fn apply_voxel_op(
    grid: &mut DenseVoxelGrid,
    x: i32,
    y: i32,
    z: i32,
    boolean: BoolMode,
    proto: ([u8; 4], u8, MaterialType, u8, u16),
) {
    if x < 0
        || y < 0
        || z < 0
        || x >= grid.size[0] as i32
        || y >= grid.size[1] as i32
        || z >= grid.size[2] as i32
    {
        return;
    }
    let (xu, yu, zu) = (x as u16, y as u16, z as u16);
    match boolean {
        BoolMode::Subtract => grid.clear(xu, yu, zu),
        BoolMode::Add => {
            let (color, ramp_id, material, emissive, part_id) = proto;
            grid.set(VoxelCell {
                x: xu,
                y: yu,
                z: zu,
                color,
                ramp_id,
                material,
                emissive,
                part_id,
            });
        }
    }
}

fn clamp_bounds(min: [i32; 3], max: [i32; 3], size: [u16; 3]) -> ([i32; 3], [i32; 3]) {
    let mut lo = [0i32; 3];
    let mut hi = [0i32; 3];
    for i in 0..3 {
        let a = min[i].min(max[i]);
        let b = min[i].max(max[i]);
        lo[i] = a.clamp(0, size[i] as i32 - 1);
        hi[i] = b.clamp(0, size[i] as i32 - 1);
    }
    (lo, hi)
}

/// Builds a parametric 3D graybox `VoxelModel` from declarative voxel primitives locked to `StyleDna`.
pub fn build_parametric_vox(spec: &VoxBuildSpec, style: &StyleDna) -> Result<VoxelModel, String> {
    let size = spec.resolve_size(style)?;
    let mut grid = DenseVoxelGrid::new(size)?;

    for op in &spec.ops {
        match op {
            BuildOp::Box {
                min,
                max,
                boolean,
                style: op_style,
            } => {
                let proto = resolve_op_cell_proto(op_style, spec.default_ramp_id, style);
                let (lo, hi) = clamp_bounds(*min, *max, size);
                for z in lo[2]..=hi[2] {
                    for y in lo[1]..=hi[1] {
                        for x in lo[0]..=hi[0] {
                            apply_voxel_op(&mut grid, x, y, z, *boolean, proto);
                        }
                    }
                }
            }
            BuildOp::Cylinder {
                center_xz,
                y_min,
                y_max,
                radius,
                boolean,
                style: op_style,
            } => {
                let proto = resolve_op_cell_proto(op_style, spec.default_ramp_id, style);
                let r2 = radius.max(0.5) * radius.max(0.5);
                let y0 = (*y_min).min(*y_max).clamp(0, size[1] as i32 - 1);
                let y1 = (*y_min).max(*y_max).clamp(0, size[1] as i32 - 1);
                let x0 = ((center_xz[0] - radius).floor() as i32).clamp(0, size[0] as i32 - 1);
                let x1 = ((center_xz[0] + radius).ceil() as i32).clamp(0, size[0] as i32 - 1);
                let z0 = ((center_xz[1] - radius).floor() as i32).clamp(0, size[2] as i32 - 1);
                let z1 = ((center_xz[1] + radius).ceil() as i32).clamp(0, size[2] as i32 - 1);
                for z in z0..=z1 {
                    let dz = (z as f32 + 0.5) - center_xz[1];
                    for x in x0..=x1 {
                        let dx = (x as f32 + 0.5) - center_xz[0];
                        if dx * dx + dz * dz <= r2 {
                            for y in y0..=y1 {
                                apply_voxel_op(&mut grid, x, y, z, *boolean, proto);
                            }
                        }
                    }
                }
            }
            BuildOp::Sphere {
                center,
                radius,
                boolean,
                style: op_style,
            } => {
                let proto = resolve_op_cell_proto(op_style, spec.default_ramp_id, style);
                let r2 = radius.max(0.5) * radius.max(0.5);
                let x0 = ((center[0] - radius).floor() as i32).clamp(0, size[0] as i32 - 1);
                let x1 = ((center[0] + radius).ceil() as i32).clamp(0, size[0] as i32 - 1);
                let y0 = ((center[1] - radius).floor() as i32).clamp(0, size[1] as i32 - 1);
                let y1 = ((center[1] + radius).ceil() as i32).clamp(0, size[1] as i32 - 1);
                let z0 = ((center[2] - radius).floor() as i32).clamp(0, size[2] as i32 - 1);
                let z1 = ((center[2] + radius).ceil() as i32).clamp(0, size[2] as i32 - 1);
                for z in z0..=z1 {
                    let dz = (z as f32 + 0.5) - center[2];
                    for y in y0..=y1 {
                        let dy = (y as f32 + 0.5) - center[1];
                        for x in x0..=x1 {
                            let dx = (x as f32 + 0.5) - center[0];
                            if dx * dx + dy * dy + dz * dz <= r2 {
                                apply_voxel_op(&mut grid, x, y, z, *boolean, proto);
                            }
                        }
                    }
                }
            }
            BuildOp::GableRoof {
                min,
                max,
                ridge_axis,
                boolean,
                style: op_style,
            } => {
                let proto = resolve_op_cell_proto(op_style, spec.default_ramp_id, style);
                let (lo, hi) = clamp_bounds(*min, *max, size);
                let height = (hi[1] - lo[1] + 1).max(1) as f32;
                let span = match ridge_axis {
                    MirrorAxis::Z => (hi[0] - lo[0] + 1).max(1) as f32,
                    MirrorAxis::X => (hi[2] - lo[2] + 1).max(1) as f32,
                };
                let half = (span * 0.5).max(0.5);
                let mid = match ridge_axis {
                    MirrorAxis::Z => lo[0] as f32 + half,
                    MirrorAxis::X => lo[2] as f32 + half,
                };
                for z in lo[2]..=hi[2] {
                    for x in lo[0]..=hi[0] {
                        let coord = match ridge_axis {
                            MirrorAxis::Z => x as f32 + 0.5,
                            MirrorAxis::X => z as f32 + 0.5,
                        };
                        let frac = (1.0 - ((coord - mid).abs() / half)).clamp(0.0, 1.0);
                        let y_top = lo[1] + ((frac * height).ceil() as i32) - 1;
                        for y in lo[1]..=y_top.min(hi[1]) {
                            apply_voxel_op(&mut grid, x, y, z, *boolean, proto);
                        }
                    }
                }
            }
            BuildOp::SlopeRoof {
                min,
                max,
                slope_dir,
                boolean,
                style: op_style,
            } => {
                let proto = resolve_op_cell_proto(op_style, spec.default_ramp_id, style);
                let (lo, hi) = clamp_bounds(*min, *max, size);
                let height = (hi[1] - lo[1] + 1).max(1) as f32;
                for z in lo[2]..=hi[2] {
                    for x in lo[0]..=hi[0] {
                        let frac = match slope_dir {
                            SlopeDir::PosX => {
                                let s = (hi[0] - lo[0]).max(1) as f32;
                                ((x - lo[0]) as f32) / s
                            }
                            SlopeDir::NegX => {
                                let s = (hi[0] - lo[0]).max(1) as f32;
                                ((hi[0] - x) as f32) / s
                            }
                            SlopeDir::PosZ => {
                                let s = (hi[2] - lo[2]).max(1) as f32;
                                ((z - lo[2]) as f32) / s
                            }
                            SlopeDir::NegZ => {
                                let s = (hi[2] - lo[2]).max(1) as f32;
                                ((hi[2] - z) as f32) / s
                            }
                        };
                        let y_top = lo[1] + ((frac.clamp(0.0, 1.0) * (height - 1.0)).round() as i32);
                        for y in lo[1]..=y_top.min(hi[1]) {
                            apply_voxel_op(&mut grid, x, y, z, *boolean, proto);
                        }
                    }
                }
            }
            BuildOp::Arch {
                min,
                max,
                axis,
                boolean,
                style: op_style,
            } => {
                let proto = resolve_op_cell_proto(op_style, spec.default_ramp_id, style);
                let (lo, hi) = clamp_bounds(*min, *max, size);
                let span_min = match axis {
                    MirrorAxis::Z => lo[0],
                    MirrorAxis::X => lo[2],
                };
                let span_max = match axis {
                    MirrorAxis::Z => hi[0],
                    MirrorAxis::X => hi[2],
                };
                let radius = ((span_max - span_min + 1) as f32 * 0.5).max(1.0);
                let center_s = span_min as f32 + radius;
                let spring_y = (hi[1] as f32 + 1.0 - radius).max(lo[1] as f32);
                for z in lo[2]..=hi[2] {
                    for y in lo[1]..=hi[1] {
                        for x in lo[0]..=hi[0] {
                            let s = match axis {
                                MirrorAxis::Z => x as f32 + 0.5,
                                MirrorAxis::X => z as f32 + 0.5,
                            };
                            let yf = y as f32 + 0.5;
                            let inside = if yf <= spring_y {
                                true
                            } else {
                                let ds = s - center_s;
                                let dy = yf - spring_y;
                                ds * ds + dy * dy <= radius * radius
                            };
                            if inside {
                                apply_voxel_op(&mut grid, x, y, z, *boolean, proto);
                            }
                        }
                    }
                }
            }
            BuildOp::Mirror { axis } => {
                let snapshot = grid.clone();
                for z in 0..size[2] {
                    for y in 0..size[1] {
                        for x in 0..size[0] {
                            if let Some(mut cell) = snapshot.get(x as i32, y as i32, z as i32) {
                                match axis {
                                    MirrorAxis::X => {
                                        cell.x = size[0] - 1 - x;
                                    }
                                    MirrorAxis::Z => {
                                        cell.z = size[2] - 1 - z;
                                    }
                                }
                                grid.set(cell);
                            }
                        }
                    }
                }
            }
            BuildOp::Bevel { passes } => {
                for _ in 0..(*passes).min(4) {
                    let snapshot = grid.clone();
                    for z in 0..size[2] {
                        for y in 0..size[1] {
                            for x in 0..size[0] {
                                let (xi, yi, zi) = (x as i32, y as i32, z as i32);
                                if !snapshot.is_occupied(xi, yi, zi) {
                                    continue;
                                }
                                // Remove sharp outer 3-axis corner voxels (exposed on X, Y, and Z simultaneously)
                                let exp_x = !snapshot.is_occupied(xi + 1, yi, zi)
                                    || !snapshot.is_occupied(xi - 1, yi, zi);
                                let exp_y = !snapshot.is_occupied(xi, yi + 1, zi)
                                    || !snapshot.is_occupied(xi, yi - 1, zi);
                                let exp_z = !snapshot.is_occupied(xi, yi, zi + 1)
                                    || !snapshot.is_occupied(xi, yi, zi - 1);
                                // Only strip upper/outer corners while keeping ground contact (y == 0) intact
                                if y > 0 && exp_x && exp_y && exp_z {
                                    let occ_neighbors = [
                                        (1, 0, 0),
                                        (-1, 0, 0),
                                        (0, 1, 0),
                                        (0, -1, 0),
                                        (0, 0, 1),
                                        (0, 0, -1),
                                    ]
                                    .iter()
                                    .filter(|&&(dx, dy, dz)| {
                                        snapshot.is_occupied(xi + dx, yi + dy, zi + dz)
                                    })
                                    .count();
                                    if occ_neighbors <= 3 {
                                        grid.clear(x, y, z);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if grid.non_empty_count() == 0 {
        return Err("Parametric build produced an empty voxel model".to_string());
    }
    grid.to_voxel_model(1, &spec.name)
}

/// Built-in sample graybox specification: timber cottage with gable roof, arched doorway, window cutout, and chimney.
pub fn sample_cottage_spec() -> VoxBuildSpec {
    VoxBuildSpec {
        name: "SampleCottage".to_string(),
        size: Some([24, 24, 20]),
        size_meters: None,
        default_ramp_id: Some(2),
        ops: vec![
            // Stone foundation
            BuildOp::Box {
                min: [2, 0, 2],
                max: [21, 2, 17],
                boolean: BoolMode::Add,
                style: OpMaterialStyle {
                    ramp_id: Some(3),
                    part_id: 1,
                    ..Default::default()
                },
            },
            // Timber walls
            BuildOp::Box {
                min: [3, 3, 3],
                max: [20, 13, 16],
                boolean: BoolMode::Add,
                style: OpMaterialStyle {
                    ramp_id: Some(2),
                    part_id: 2,
                    ..Default::default()
                },
            },
            // Hollow interior
            BuildOp::Box {
                min: [5, 3, 5],
                max: [18, 12, 14],
                boolean: BoolMode::Subtract,
                style: OpMaterialStyle::default(),
            },
            // Arched doorway on +Z facade
            BuildOp::Arch {
                min: [9, 3, 14],
                max: [14, 10, 17],
                axis: MirrorAxis::Z,
                boolean: BoolMode::Subtract,
                style: OpMaterialStyle::default(),
            },
            // Window cutout on +X facade
            BuildOp::Box {
                min: [18, 6, 8],
                max: [21, 10, 11],
                boolean: BoolMode::Subtract,
                style: OpMaterialStyle::default(),
            },
            // Glowing window lantern seated on the +X window sill (connected to wall at y=5)
            BuildOp::Box {
                min: [19, 6, 9],
                max: [19, 9, 10],
                boolean: BoolMode::Add,
                style: OpMaterialStyle {
                    ramp_id: Some(4),
                    material: Some(MaterialType::Emissive),
                    emissive: 220,
                    part_id: 4,
                    ..Default::default()
                },
            },
            // Gable roof with 1-vox overhang
            BuildOp::GableRoof {
                min: [1, 14, 1],
                max: [22, 22, 18],
                ridge_axis: MirrorAxis::Z,
                boolean: BoolMode::Add,
                style: OpMaterialStyle {
                    ramp_id: Some(5),
                    part_id: 3,
                    ..Default::default()
                },
            },
            // Chimney
            BuildOp::Box {
                min: [16, 15, 4],
                max: [19, 23, 7],
                boolean: BoolMode::Add,
                style: OpMaterialStyle {
                    ramp_id: Some(3),
                    part_id: 5,
                    ..Default::default()
                },
            },
            BuildOp::Bevel { passes: 1 },
        ],
    }
}
