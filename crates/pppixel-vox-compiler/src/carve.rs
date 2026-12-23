use pppixel_core::{MaterialType, StyleDna, VoxelCell, VoxelModel, MAX_VOX_DIM};
use serde::{Deserialize, Serialize};

use crate::project::{project_views_onto_graybox, DeLightConfig, ProjectConfig};
use crate::register::RegisteredView;
use crate::DenseVoxelGrid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CarveConfig {
    /// Explicit target grid size `[sx, sy, sz]`, or `None` to derive from `target_height_vox` and view aspect ratios.
    #[serde(default)]
    pub target_size: Option<[u16; 3]>,
    /// Used when `target_size` is `None`.
    #[serde(default = "default_target_height")]
    pub target_height_vox: u16,
    /// Fraction of views required to vote occupied (K = ceil(N * vote_ratio)).
    /// Default `0.75` gives K-of-N soft voting (e.g. 3-of-4, 4-of-5) instead of fragile hard intersection.
    #[serde(default = "default_vote_ratio")]
    pub vote_ratio: f32,
    /// Minimum structural thickness in voxels preserved along thin bridges/limbs.
    #[serde(default = "default_min_thickness")]
    pub min_thickness_vox: u8,
    #[serde(default)]
    pub delight: DeLightConfig,
}

fn default_target_height() -> u16 {
    32
}

fn default_vote_ratio() -> f32 {
    0.75
}

fn default_min_thickness() -> u8 {
    2
}

impl Default for CarveConfig {
    fn default() -> Self {
        Self {
            target_size: None,
            target_height_vox: default_target_height(),
            vote_ratio: default_vote_ratio(),
            min_thickness_vox: default_min_thickness(),
            delight: DeLightConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CarveReport {
    pub size: [u16; 3],
    pub view_count: usize,
    pub k_required: usize,
    pub hard_intersection_voxels: usize,
    pub soft_voted_voxels: usize,
    pub preserved_thin_voxels: usize,
}

fn infer_grid_size(views: &[RegisteredView], cfg: &CarveConfig) -> Result<[u16; 3], String> {
    if let Some(sz) = cfg.target_size {
        for (i, &d) in sz.iter().enumerate() {
            if d == 0 || d > MAX_VOX_DIM {
                return Err(format!("target_size[{i}] = {d} out of range 1..={MAX_VOX_DIM}"));
            }
        }
        return Ok(sz);
    }
    let sy = cfg.target_height_vox.clamp(4, MAX_VOX_DIM);
    let front_or_back = views.iter().find(|v| {
        matches!(
            v.axis,
            crate::register::ViewAxis::Front | crate::register::ViewAxis::Back
        )
    });
    let side = views.iter().find(|v| {
        matches!(
            v.axis,
            crate::register::ViewAxis::Left | crate::register::ViewAxis::Right
        )
    });
    let sx = if let Some(v) = front_or_back {
        let aspect = v.image.width as f32 / v.image.height.max(1) as f32;
        ((sy as f32 * aspect).round() as u16).clamp(4, MAX_VOX_DIM)
    } else {
        sy
    };
    let sz = if let Some(v) = side {
        let aspect = v.image.width as f32 / v.image.height.max(1) as f32;
        ((sy as f32 * aspect).round() as u16).clamp(4, MAX_VOX_DIM)
    } else {
        sx
    };
    Ok([sx, sy, sz])
}

/// Carves a 3D `VoxelModel` from registered multi-view silhouettes using K-of-N probabilistic soft voting,
/// protects thin connected structures, and projects de-lighted colors locked to `style.dna.json`.
pub fn carve_from_registered_views(
    name: &str,
    views: &[RegisteredView],
    style: &StyleDna,
    cfg: &CarveConfig,
) -> Result<(VoxelModel, CarveReport), String> {
    if views.is_empty() {
        return Err("At least one registered view is required for carving".to_string());
    }
    let size = infer_grid_size(views, cfg)?;
    let n_views = views.len();
    let k_required = ((n_views as f32 * cfg.vote_ratio.clamp(0.5, 1.0)).ceil() as usize)
        .clamp(1, n_views);

    let (sx, sy, sz) = (size[0] as usize, size[1] as usize, size[2] as usize);
    let total = sx * sy * sz;
    let mut votes = vec![0u8; total];
    let mut occ = vec![false; total];
    let mut hard_intersection_voxels = 0usize;
    let mut soft_voted_voxels = 0usize;

    for z in 0..sz {
        let nz = (z as f32 + 0.5) / sz as f32;
        for y in 0..sy {
            let ny = (y as f32 + 0.5) / sy as f32;
            for x in 0..sx {
                let nx = (x as f32 + 0.5) / sx as f32;
                let mut v_cnt = 0usize;
                for view in views {
                    let (u, v) = view.axis.project_norm_to_uv(nx, ny, nz);
                    if view.sample_mask_uv(u, v) {
                        v_cnt += 1;
                    }
                }
                let idx = z * sy * sx + y * sx + x;
                votes[idx] = v_cnt.min(255) as u8;
                if v_cnt == n_views {
                    hard_intersection_voxels += 1;
                }
                if v_cnt >= k_required {
                    occ[idx] = true;
                    soft_voted_voxels += 1;
                }
            }
        }
    }

    // Thin-structure minimum thickness & connectivity protection:
    // rescue near-threshold voxels (votes == k_required - 1) that bridge two occupied neighbors along an axis.
    let mut preserved_thin_voxels = 0usize;
    if cfg.min_thickness_vox >= 2 && k_required >= 2 {
        let near_k = (k_required - 1) as u8;
        let snap = occ.clone();
        let at = |x: i32, y: i32, z: i32| -> bool {
            if x < 0 || y < 0 || z < 0 || x >= sx as i32 || y >= sy as i32 || z >= sz as i32 {
                return false;
            }
            snap[(z as usize) * sy * sx + (y as usize) * sx + (x as usize)]
        };
        for z in 0..sz {
            for y in 0..sy {
                for x in 0..sx {
                    let idx = z * sy * sx + y * sx + x;
                    if snap[idx] || votes[idx] < near_k {
                        continue;
                    }
                    let (xi, yi, zi) = (x as i32, y as i32, z as i32);
                    let bridge_x = at(xi - 1, yi, zi) && at(xi + 1, yi, zi);
                    let bridge_y = at(xi, yi - 1, zi) && at(xi, yi + 1, zi);
                    let bridge_z = at(xi, yi, zi - 1) && at(xi, yi, zi + 1);
                    if bridge_x || bridge_y || bridge_z {
                        occ[idx] = true;
                        preserved_thin_voxels += 1;
                    }
                }
            }
        }
    }

    let mut grid = DenseVoxelGrid::new(size)?;
    let default_ramp = style.palette.ramps.first().map(|r| r.id).unwrap_or(1);
    for z in 0..sz {
        for y in 0..sy {
            for x in 0..sx {
                let idx = z * sy * sx + y * sx + x;
                if occ[idx] {
                    grid.set(VoxelCell {
                        x: x as u16,
                        y: y as u16,
                        z: z as u16,
                        color: [180, 180, 185, 255],
                        ramp_id: default_ramp,
                        material: MaterialType::Matte,
                        emissive: 0,
                        part_id: 0,
                    });
                }
            }
        }
    }

    if grid.non_empty_count() == 0 {
        return Err(format!(
            "Soft carving produced 0 voxels (views={n_views}, k_required={k_required})"
        ));
    }

    let raw_model = grid.to_voxel_model(1, name)?;
    let proj_cfg = ProjectConfig {
        delight: cfg.delight.clone(),
        snap_to_ramp_base_rgb: true,
        preserve_existing_emissive: false,
    };
    let (colored, _) = project_views_onto_graybox(&raw_model, views, style, &proj_cfg)?;

    let report = CarveReport {
        size,
        view_count: n_views,
        k_required,
        hard_intersection_voxels,
        soft_voted_voxels,
        preserved_thin_voxels,
    };
    Ok((colored, report))
}
