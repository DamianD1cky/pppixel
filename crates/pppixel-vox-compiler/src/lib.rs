use std::io::Cursor;

use pppixel_core::{MaterialType, VoxelCell, VoxelModel, MAX_VOX_DIM, MAX_VOX_NON_EMPTY};

pub mod assemble;
pub mod build;
pub mod carve;
pub mod project;
pub mod register;
pub mod relief;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl RgbaImage {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            data: vec![0u8; (width as usize).saturating_mul(height as usize).saturating_mul(4)],
        }
    }

    pub fn from_rgba(width: u32, height: u32, data: Vec<u8>) -> Result<Self, String> {
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| "Image dimensions overflow".to_string())?;
        if data.len() != expected {
            return Err(format!(
                "RGBA buffer length mismatch: expected {expected}, got {}",
                data.len()
            ));
        }
        Ok(Self {
            width,
            height,
            data,
        })
    }

    #[inline]
    pub fn get_pixel(&self, x: u32, y: u32) -> [u8; 4] {
        if x >= self.width || y >= self.height {
            return [0, 0, 0, 0];
        }
        let off = ((y * self.width + x) as usize) * 4;
        [
            self.data[off],
            self.data[off + 1],
            self.data[off + 2],
            self.data[off + 3],
        ]
    }

    #[inline]
    pub fn set_pixel(&mut self, x: u32, y: u32, rgba: [u8; 4]) {
        if x >= self.width || y >= self.height {
            return;
        }
        let off = ((y * self.width + x) as usize) * 4;
        self.data[off..off + 4].copy_from_slice(&rgba);
    }

    pub fn crop(&self, x0: u32, y0: u32, w: u32, h: u32) -> Result<Self, String> {
        if w == 0 || h == 0 || x0 + w > self.width || y0 + h > self.height {
            return Err(format!(
                "Crop rect ({x0},{y0},{w},{h}) out of bounds for {}x{}",
                self.width, self.height
            ));
        }
        let mut out = Self::new(w, h);
        for dy in 0..h {
            let src_off = (((y0 + dy) * self.width + x0) as usize) * 4;
            let dst_off = ((dy * w) as usize) * 4;
            let row_len = (w as usize) * 4;
            out.data[dst_off..dst_off + row_len]
                .copy_from_slice(&self.data[src_off..src_off + row_len]);
        }
        Ok(out)
    }

    pub fn decode_png(bytes: &[u8]) -> Result<Self, String> {
        let mut decoder = png::Decoder::new(Cursor::new(bytes));
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = decoder
            .read_info()
            .map_err(|e| format!("Failed to decode PNG header: {e}"))?;
        let mut buf = vec![0u8; reader.output_buffer_size()];
        let info = reader
            .next_frame(&mut buf)
            .map_err(|e| format!("Failed to decode PNG frame: {e}"))?;
        let raw = &buf[..info.buffer_size()];
        let px_count = (info.width as usize) * (info.height as usize);
        let mut rgba = Vec::with_capacity(px_count * 4);
        match info.color_type {
            png::ColorType::Rgba => rgba.extend_from_slice(raw),
            png::ColorType::Rgb => {
                for chunk in raw.chunks_exact(3) {
                    rgba.extend_from_slice(&[chunk[0], chunk[1], chunk[2], 255]);
                }
            }
            png::ColorType::GrayscaleAlpha => {
                for chunk in raw.chunks_exact(2) {
                    rgba.extend_from_slice(&[chunk[0], chunk[0], chunk[0], chunk[1]]);
                }
            }
            png::ColorType::Grayscale => {
                for &g in raw {
                    rgba.extend_from_slice(&[g, g, g, 255]);
                }
            }
            other => {
                return Err(format!("Unsupported decoded PNG color type: {other:?}"));
            }
        }
        Self::from_rgba(info.width, info.height, rgba)
    }

    pub fn encode_png(&self) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        {
            let mut cursor = Cursor::new(&mut out);
            let mut encoder = png::Encoder::new(&mut cursor, self.width, self.height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.set_compression(png::Compression::Fast);
            let mut writer = encoder
                .write_header()
                .map_err(|e| format!("PNG header encode error: {e}"))?;
            writer
                .write_image_data(&self.data)
                .map_err(|e| format!("PNG pixel encode error: {e}"))?;
        }
        Ok(out)
    }
}

/// Fast flat 3D voxel buffer used inside the compiler to avoid O(N²) linear searches.
#[derive(Debug, Clone)]
pub struct DenseVoxelGrid {
    pub size: [u16; 3],
    cells: Vec<Option<VoxelCell>>,
    non_empty: usize,
}

impl DenseVoxelGrid {
    pub fn new(size: [u16; 3]) -> Result<Self, String> {
        for (axis, &dim) in size.iter().enumerate() {
            if dim == 0 || dim > MAX_VOX_DIM {
                return Err(format!(
                    "Voxel dimension axis {axis} = {dim} out of valid range 1..={MAX_VOX_DIM}"
                ));
            }
        }
        let total = (size[0] as usize) * (size[1] as usize) * (size[2] as usize);
        Ok(Self {
            size,
            cells: vec![None; total],
            non_empty: 0,
        })
    }

    pub fn from_voxel_model(model: &VoxelModel) -> Result<Self, String> {
        let mut grid = Self::new(model.size)?;
        for cell in &model.voxels {
            grid.set(*cell);
        }
        Ok(grid)
    }

    #[inline]
    fn idx(&self, x: u16, y: u16, z: u16) -> Option<usize> {
        if x >= self.size[0] || y >= self.size[1] || z >= self.size[2] {
            return None;
        }
        let sx = self.size[0] as usize;
        let sy = self.size[1] as usize;
        Some((z as usize) * sy * sx + (y as usize) * sx + (x as usize))
    }

    #[inline]
    pub fn get(&self, x: i32, y: i32, z: i32) -> Option<VoxelCell> {
        if x < 0 || y < 0 || z < 0 {
            return None;
        }
        let idx = self.idx(x as u16, y as u16, z as u16)?;
        self.cells[idx]
    }

    #[inline]
    pub fn is_occupied(&self, x: i32, y: i32, z: i32) -> bool {
        self.get(x, y, z).is_some()
    }

    #[inline]
    pub fn set(&mut self, mut cell: VoxelCell) {
        let Some(idx) = self.idx(cell.x, cell.y, cell.z) else {
            return;
        };
        if cell.color[3] == 0 {
            self.clear(cell.x, cell.y, cell.z);
            return;
        }
        if cell.material == MaterialType::Emissive {
            cell.emissive = cell.emissive.max(128);
        }
        if self.cells[idx].is_none() {
            self.non_empty += 1;
        }
        self.cells[idx] = Some(cell);
    }

    #[inline]
    pub fn clear(&mut self, x: u16, y: u16, z: u16) {
        let Some(idx) = self.idx(x, y, z) else {
            return;
        };
        if self.cells[idx].is_some() {
            self.cells[idx] = None;
            self.non_empty -= 1;
        }
    }

    pub fn non_empty_count(&self) -> usize {
        self.non_empty
    }

    pub fn is_surface(&self, x: u16, y: u16, z: u16) -> bool {
        let (xi, yi, zi) = (x as i32, y as i32, z as i32);
        if !self.is_occupied(xi, yi, zi) {
            return false;
        }
        const DIRS: [(i32, i32, i32); 6] = [
            (1, 0, 0),
            (-1, 0, 0),
            (0, 1, 0),
            (0, -1, 0),
            (0, 0, 1),
            (0, 0, -1),
        ];
        DIRS.iter()
            .any(|&(dx, dy, dz)| !self.is_occupied(xi + dx, yi + dy, zi + dz))
    }

    /// Estimates outward unit normal from the 6-neighborhood emptiness (or local 3x3x3 gradient fallback).
    pub fn estimate_outward_normal(&self, x: u16, y: u16, z: u16) -> [f32; 3] {
        let (xi, yi, zi) = (x as i32, y as i32, z as i32);
        let mut nx = 0.0f32;
        let mut ny = 0.0f32;
        let mut nz = 0.0f32;
        if !self.is_occupied(xi + 1, yi, zi) {
            nx += 1.0;
        }
        if !self.is_occupied(xi - 1, yi, zi) {
            nx -= 1.0;
        }
        if !self.is_occupied(xi, yi + 1, zi) {
            ny += 1.0;
        }
        if !self.is_occupied(xi, yi - 1, zi) {
            ny -= 1.0;
        }
        if !self.is_occupied(xi, yi, zi + 1) {
            nz += 1.0;
        }
        if !self.is_occupied(xi, yi, zi - 1) {
            nz -= 1.0;
        }
        let len = (nx * nx + ny * ny + nz * nz).sqrt();
        if len > 1e-4 {
            return [nx / len, ny / len, nz / len];
        }
        // Interior fallback: point outward from grid center
        let cx = (self.size[0] as f32) * 0.5;
        let cy = (self.size[1] as f32) * 0.5;
        let cz = (self.size[2] as f32) * 0.5;
        let dx = (x as f32 + 0.5) - cx;
        let dy = (y as f32 + 0.5) - cy;
        let dz = (z as f32 + 0.5) - cz;
        let dlen = (dx * dx + dy * dy + dz * dz).sqrt();
        if dlen > 1e-4 {
            [dx / dlen, dy / dlen, dz / dlen]
        } else {
            [0.0, 1.0, 0.0]
        }
    }

    pub fn to_voxel_model(&self, id: u32, name: impl Into<String>) -> Result<VoxelModel, String> {
        if self.non_empty > MAX_VOX_NON_EMPTY {
            return Err(format!(
                "Voxel count {} exceeds MAX_VOX_NON_EMPTY ({MAX_VOX_NON_EMPTY})",
                self.non_empty
            ));
        }
        let mut voxels = Vec::with_capacity(self.non_empty);
        for cell in self.cells.iter().flatten() {
            voxels.push(*cell);
        }
        let mut model = VoxelModel {
            id,
            name: name.into(),
            size: self.size,
            voxels,
            pivot: VoxelModel::bottom_center_pivot(self.size),
            content_hash: String::new(),
        };
        model.recompute_content_hash();
        Ok(model)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assemble::{assemble_parts, inspect_voxel_model, AssemblePartSpec, AssembleSpec};
    use crate::build::{build_parametric_vox, sample_cottage_spec, BoolMode, BuildOp, MirrorAxis, OpMaterialStyle, VoxBuildSpec};
    use crate::carve::{carve_from_registered_views, CarveConfig};
    use crate::project::{delight_image, project_views_onto_graybox, DeLightConfig, ProjectConfig};
    use crate::register::{register_views, split_grid_sheet, RegisterOptions, ViewAxis, DEFAULT_IOU_THRESHOLD};
    use crate::relief::{apply_explicit_masks, ReliefConfig};
    use pppixel_core::{ColliderLayer, StyleDna};

    fn make_solid_rect_view(w: u32, h: u32, rect: [u32; 4], rgb: [u8; 3]) -> RgbaImage {
        let mut img = RgbaImage::new(w, h);
        for y in rect[1]..rect[3].min(h) {
            for x in rect[0]..rect[2].min(w) {
                img.set_pixel(x, y, [rgb[0], rgb[1], rgb[2], 255]);
            }
        }
        img
    }

    #[test]
    fn parametric_graybox_build_supports_booleans_roofs_mirror_and_meters() {
        let style = StyleDna::default();
        let cottage = build_parametric_vox(&sample_cottage_spec(), &style).unwrap();
        assert_eq!(cottage.size, [24, 24, 20]);
        assert!(cottage.voxels.len() > 1000);
        // Interior hollow cutout must be empty
        assert!(cottage.get_voxel(11, 7, 10).is_none());
        // Glowing window lantern voxel seated on window sill must be Emissive and connected
        let lantern = cottage.get_voxel_cell(19, 8, 9).expect("missing lantern voxel");
        assert_eq!(lantern.material, MaterialType::Emissive);
        assert!(lantern.emissive >= 200);
        let cottage_report = inspect_voxel_model(&cottage, &style, None).unwrap();
        assert_eq!(cottage_report.floating_islands, 0);
        assert!(cottage_report.passed);

        // size_meters resolves strictly via style.scale.vox_per_meter (default 16 vox/m)
        let spec = VoxBuildSpec {
            name: "SymmetricPillar".to_string(),
            size: None,
            size_meters: Some([1.0, 2.0, 1.0]),
            default_ramp_id: Some(2),
            ops: vec![
                BuildOp::Box {
                    min: [2, 0, 2],
                    max: [6, 31, 13],
                    boolean: BoolMode::Add,
                    style: OpMaterialStyle::default(),
                },
                BuildOp::Mirror { axis: MirrorAxis::X },
            ],
        };
        let pillar = build_parametric_vox(&spec, &style).unwrap();
        let expected_vpm = style.scale.vox_per_meter.round() as u16;
        assert_eq!(pillar.size, [expected_vpm, expected_vpm * 2, expected_vpm]);
        assert!(pillar.get_voxel(2, 10, 5).is_some());
        assert!(pillar.get_voxel(expected_vpm - 3, 10, 5).is_some());
    }

    #[test]
    fn registration_iou_gate_passes_consistent_views_and_rejects_mismatched_with_png() {
        let front = make_solid_rect_view(64, 64, [12, 8, 52, 56], [190, 110, 80]);
        let back = make_solid_rect_view(64, 64, [12, 8, 52, 56], [170, 95, 70]);
        let left = make_solid_rect_view(64, 64, [16, 8, 48, 56], [140, 160, 100]);
        let right = make_solid_rect_view(64, 64, [16, 8, 48, 56], [120, 150, 95]);
        let top = make_solid_rect_view(64, 64, [12, 16, 52, 48], [90, 130, 190]);

        let ok_rep = register_views(
            &[
                (ViewAxis::Front, front.clone()),
                (ViewAxis::Back, back),
                (ViewAxis::Left, left),
                (ViewAxis::Right, right),
                (ViewAxis::Top, top),
            ],
            &RegisterOptions::default(),
        )
        .unwrap();
        assert!(ok_rep.min_iou >= DEFAULT_IOU_THRESHOLD);
        assert_eq!(ok_rep.views.len(), 5);

        // Deliberately mismatched Back view (L-shape vs full rectangle -> IoU ~ 0.5 < 0.78)
        let mut bad_back = RgbaImage::new(64, 64);
        for y in 8..56 {
            for x in 12..30 {
                bad_back.set_pixel(x, y, [170, 95, 70, 255]);
            }
        }
        for y in 40..56 {
            for x in 12..52 {
                bad_back.set_pixel(x, y, [170, 95, 70, 255]);
            }
        }
        let err = register_views(
            &[(ViewAxis::Front, front), (ViewAxis::Back, bad_back)],
            &RegisterOptions::default(),
        )
        .unwrap_err();
        assert!(err.min_iou < DEFAULT_IOU_THRESHOLD);
        let png = err.mismatch_png.expect("must emit mismatch diagnostic PNG");
        let decoded = RgbaImage::decode_png(&png).unwrap();
        assert_eq!((decoded.width, decoded.height), (64, 64));
    }

    #[test]
    fn delight_and_six_axis_projection_color_graybox_and_lock_to_palette() {
        let style = StyleDna::default();
        // Create a graybox cube
        let mut cube = VoxelModel::new_empty(1, "ColorCube", 12, 12, 12);
        for z in 0..12u16 {
            for y in 0..12u16 {
                for x in 0..12u16 {
                    cube.set_voxel(x, y, z, [128, 128, 128, 255]);
                }
            }
        }

        // Build synthetic views with distinct matte palette ramp colors on Front (terracotta) vs Top (pine_foliage)
        let ramp_front = style.palette.find_ramp(3).unwrap();
        let ramp_top = style.palette.find_ramp(6).unwrap();
        let ramp_a = ramp_front.base_rgb().unwrap();
        let ramp_b = ramp_top.base_rgb().unwrap();
        let mut front_img = RgbaImage::new(32, 32);
        for y in 0..32 {
            // Simulated baked top-down shading gradient centered around 1.0
            let shade = 0.78 + 0.36 * (1.0 - y as f32 / 31.0);
            for x in 0..32 {
                front_img.set_pixel(
                    x,
                    y,
                    [
                        (ramp_a[0] as f32 * shade).clamp(0.0, 255.0).round() as u8,
                        (ramp_a[1] as f32 * shade).clamp(0.0, 255.0).round() as u8,
                        (ramp_a[2] as f32 * shade).clamp(0.0, 255.0).round() as u8,
                        255,
                    ],
                );
            }
        }
        let top_img = make_solid_rect_view(32, 32, [0, 0, 32, 32], ramp_b);

        // Verify de-lighting reduces top-vs-bottom luminance gap
        let full_mask = vec![true; 32 * 32];
        let delighted = delight_image(&front_img, &full_mask, &DeLightConfig::default());
        let top_luma_before = front_img.get_pixel(16, 2)[0] as i32;
        let bot_luma_before = front_img.get_pixel(16, 29)[0] as i32;
        let top_luma_after = delighted.get_pixel(16, 2)[0] as i32;
        let bot_luma_after = delighted.get_pixel(16, 29)[0] as i32;
        assert!((top_luma_after - bot_luma_after).abs() < (top_luma_before - bot_luma_before).abs());

        let reg = register_views(
            &[
                (ViewAxis::Front, front_img),
                (ViewAxis::Top, top_img),
            ],
            &RegisterOptions::default(),
        )
        .unwrap();
        let (projected, stats) =
            project_views_onto_graybox(&cube, &reg.views, &style, &ProjectConfig::default()).unwrap();
        assert_eq!(stats.projected_voxels, cube.voxels.len());
        let front_cell = projected.get_voxel_cell(6, 6, 11).unwrap();
        let top_cell = projected.get_voxel_cell(6, 11, 6).unwrap();
        assert_eq!(front_cell.ramp_id, ramp_front.id);
        assert_eq!(top_cell.ramp_id, ramp_top.id);
    }

    #[test]
    fn soft_voting_carve_tolerates_single_view_drift_and_splits_explicit_grid() {
        let style = StyleDna::default();
        // Assemble a 2x2 grid sheet: Front, Back, Left, Right where Back has a small 2px notch drift
        let mut sheet = RgbaImage::new(64, 64);
        let draw_cell = |img: &mut RgbaImage, cx: u32, cy: u32, rgb: [u8; 3], notch: bool| {
            for y in 4..28 {
                for x in 4..28 {
                    if notch && x >= 14 && x <= 17 && y >= 14 && y <= 17 {
                        continue;
                    }
                    img.set_pixel(cx * 32 + x, cy * 32 + y, [rgb[0], rgb[1], rgb[2], 255]);
                }
            }
        };
        let col = style.palette.ramps[2].base_rgb().unwrap();
        draw_cell(&mut sheet, 0, 0, col, false);
        draw_cell(&mut sheet, 1, 0, col, true); // slight drift in Back view
        draw_cell(&mut sheet, 0, 1, col, false);
        draw_cell(&mut sheet, 1, 1, col, false);

        let split = split_grid_sheet(
            &sheet,
            2,
            2,
            &[ViewAxis::Front, ViewAxis::Back, ViewAxis::Left, ViewAxis::Right],
        )
        .unwrap();
        let reg = register_views(&split, &RegisterOptions::default()).unwrap();
        assert!(reg.min_iou >= DEFAULT_IOU_THRESHOLD);

        let (carved, report) = carve_from_registered_views(
            "SoftCarvedBox",
            &reg.views,
            &style,
            &CarveConfig {
                target_size: Some([16, 16, 16]),
                target_height_vox: 16,
                vote_ratio: 0.75,
                min_thickness_vox: 2,
                delight: DeLightConfig::default(),
            },
        )
        .unwrap();
        // 3-of-4 soft voting recovers voxels missed by the single drifted view
        assert_eq!(report.k_required, 3);
        assert!(report.soft_voted_voxels > report.hard_intersection_voxels);
        assert_eq!(carved.voxels.len(), 16 * 16 * 16);
    }

    #[test]
    fn explicit_masks_stamp_emissive_and_relief_without_blind_guessing() {
        let style = StyleDna::default();
        let mut model = VoxelModel::new_empty(1, "ReliefPanel", 12, 12, 12);
        for z in 2..10u16 {
            for y in 0..10u16 {
                for x in 2..10u16 {
                    model.set_voxel(x, y, z, [140, 140, 145, 255]);
                }
            }
        }
        let before_count = model.voxels.len();
        // Default config does NOT mutate geometry blindly
        let noop = apply_explicit_masks(&mut model, &style, &ReliefConfig::default()).unwrap();
        assert!(noop.blind_grayscale_skipped);
        assert_eq!(model.voxels.len(), before_count);

        // Explicit emissive + relief masks on Front (+Z) face
        let em_mask = make_solid_rect_view(16, 16, [5, 5, 11, 11], [255, 255, 255]);
        let rel_mask = make_solid_rect_view(16, 16, [6, 6, 10, 10], [230, 230, 230]);
        let rep = apply_explicit_masks(
            &mut model,
            &style,
            &ReliefConfig {
                emissive_masks: vec![(ViewAxis::Front, em_mask)],
                relief_masks: vec![(ViewAxis::Front, rel_mask)],
                ..Default::default()
            },
        )
        .unwrap();
        assert!(rep.emissive_stamped > 0);
        assert!(rep.relief_extruded > 0);
        assert!(model.voxels.len() > before_count);
    }

    #[test]
    fn multi_part_assemble_and_inspect_detects_grounding_and_floating_islands() {
        let style = StyleDna::default();
        let mut base = VoxelModel::new_empty(1, "Base", 8, 4, 8);
        for z in 0..8u16 {
            for y in 0..4u16 {
                for x in 0..8u16 {
                    base.set_voxel(x, y, z, [120, 110, 100, 255]);
                }
            }
        }
        let mut cap = VoxelModel::new_empty(2, "Cap", 4, 4, 4);
        for z in 0..4u16 {
            for y in 0..4u16 {
                for x in 0..4u16 {
                    cap.set_voxel(x, y, z, [190, 90, 70, 255]);
                }
            }
        }

        let spec = AssembleSpec {
            name: "Statue".to_string(),
            asset: "assets/vox/statue.vox".to_string(),
            parts: vec![
                AssemblePartSpec {
                    path: "base.vox".to_string(),
                    part_id: 1,
                    offset: [0, 0, 0],
                    rot_y_deg: 0,
                    ramp_override: None,
                },
                AssemblePartSpec {
                    path: "cap.vox".to_string(),
                    part_id: 2,
                    offset: [2, 4, 2],
                    rot_y_deg: 90,
                    ramp_override: None,
                },
            ],
            collider_layer: ColliderLayer::Solid,
            ground_align: true,
            override_vox_per_meter: None,
            source_kind: "assembled".to_string(),
            prompt: None,
            source_files: vec![],
        };
        let (assembled, meta) =
            assemble_parts(&[(&base, &spec.parts[0]), (&cap, &spec.parts[1])], &spec, &style).unwrap();
        assert_eq!(assembled.size, [8, 8, 8]);
        assert!(meta.is_palette_compatible(&style.palette));
        let report = inspect_voxel_model(&assembled, &style, Some(&meta)).unwrap();
        assert!(report.passed);
        assert_eq!(report.connected_components, 1);
        assert_eq!(report.floating_islands, 0);
        assert_eq!(report.part_count, 2);

        // Introduce a floating island 3 voxels above the base
        let mut floating = assembled.clone();
        let mut float_spec = spec.clone();
        float_spec.parts[1].offset = [2, 7, 2];
        let (bad_model, _) = assemble_parts(
            &[(&base, &float_spec.parts[0]), (&cap, &float_spec.parts[1])],
            &float_spec,
            &style,
        )
        .unwrap();
        floating.voxels = bad_model.voxels;
        floating.size = bad_model.size;
        let bad_rep = inspect_voxel_model(&floating, &style, None).unwrap();
        assert!(!bad_rep.passed);
        assert_eq!(bad_rep.floating_islands, 1);
    }
}
