use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use crate::RgbaImage;

pub const DEFAULT_IOU_THRESHOLD: f32 = 0.78;

/// Explicit canonical orthographic view axes (no black-box direction guessing).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewAxis {
    /// Looking at the +Z face (front facade), image right = +X, image up = +Y.
    Front,
    /// Looking at the -Z face (back facade), image right = -X, image up = +Y.
    Back,
    /// Looking at the -X face (left side), image right = +Z, image up = +Y.
    Left,
    /// Looking at the +X face (right side), image right = -Z, image up = +Y.
    Right,
    /// Looking down at the +Y face (top roof), image right = +X, image down = +Z.
    Top,
    /// Looking at the 45° horizontal diagonal between +Z and +X.
    Diag45,
}

impl ViewAxis {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "front" | "+z" | "pos_z" => Some(Self::Front),
            "back" | "-z" | "neg_z" => Some(Self::Back),
            "left" | "-x" | "neg_x" => Some(Self::Left),
            "right" | "+x" | "pos_x" => Some(Self::Right),
            "top" | "+y" | "pos_y" => Some(Self::Top),
            "diag45" | "iso45" | "45" => Some(Self::Diag45),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Front => "front",
            Self::Back => "back",
            Self::Left => "left",
            Self::Right => "right",
            Self::Top => "top",
            Self::Diag45 => "diag45",
        }
    }

    /// Outward surface normal facing this orthographic camera.
    pub fn outward_normal(self) -> [f32; 3] {
        const INV_SQRT2: f32 = std::f32::consts::FRAC_1_SQRT_2;
        match self {
            Self::Front => [0.0, 0.0, 1.0],
            Self::Back => [0.0, 0.0, -1.0],
            Self::Left => [-1.0, 0.0, 0.0],
            Self::Right => [1.0, 0.0, 0.0],
            Self::Top => [0.0, 1.0, 0.0],
            Self::Diag45 => [INV_SQRT2, 0.0, INV_SQRT2],
        }
    }

    /// Projects normalized voxel coordinate `(nx, ny, nz)` in `[0, 1]³` into image UV `(u, v)` in `[0, 1]²`
    /// where `u=0` is left, `u=1` is right, `v=0` is top of image, `v=1` is bottom of image.
    pub fn project_norm_to_uv(self, nx: f32, ny: f32, nz: f32) -> (f32, f32) {
        let v_up = 1.0 - ny;
        match self {
            Self::Front => (nx, v_up),
            Self::Back => (1.0 - nx, v_up),
            Self::Left => (nz, v_up),
            Self::Right => (1.0 - nz, v_up),
            Self::Top => (nx, nz),
            Self::Diag45 => {
                // Horizontal 45 deg camera facing (+X, +Z): right axis is (+X - Z) / sqrt(2)
                let rx = nx - 0.5;
                let rz = nz - 0.5;
                let u = 0.5 + (rx - rz) * 0.70710678;
                (u.clamp(0.0, 1.0), v_up)
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisterOptions {
    pub iou_threshold: f32,
    pub strip_outer_outline: bool,
    pub bg_color_tolerance: u8,
    pub alpha_threshold: u8,
}

impl Default for RegisterOptions {
    fn default() -> Self {
        Self {
            iou_threshold: DEFAULT_IOU_THRESHOLD,
            strip_outer_outline: true,
            bg_color_tolerance: 18,
            alpha_threshold: 128,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RegisteredView {
    pub axis: ViewAxis,
    pub image: RgbaImage,
    /// Tightly cropped foreground mask matching `image.width * image.height`.
    pub mask: Vec<bool>,
    /// Source crop rectangle `[x0, y0, w, h]` in the original input view.
    pub source_bbox: [u32; 4],
    pub fg_pixels: usize,
    pub bg_key_rgb: Option<[u8; 3]>,
}

impl RegisteredView {
    pub fn sample_mask_uv(&self, u: f32, v: f32) -> bool {
        if self.image.width == 0 || self.image.height == 0 {
            return false;
        }
        let x = ((u.clamp(0.0, 0.999_999)) * self.image.width as f32).floor() as u32;
        let y = ((v.clamp(0.0, 0.999_999)) * self.image.height as f32).floor() as u32;
        self.mask[(y * self.image.width + x) as usize]
    }

    /// Samples foreground RGB at `(u, v)`, falling back to the nearest foreground pixel within `search_r` px.
    pub fn sample_fg_rgb_uv(&self, u: f32, v: f32, search_r: i32) -> Option<[u8; 3]> {
        if self.image.width == 0 || self.image.height == 0 {
            return None;
        }
        let cx = ((u.clamp(0.0, 0.999_999)) * self.image.width as f32).floor() as i32;
        let cy = ((v.clamp(0.0, 0.999_999)) * self.image.height as f32).floor() as i32;
        let w = self.image.width as i32;
        let h = self.image.height as i32;
        if cx >= 0 && cy >= 0 && cx < w && cy < h {
            if self.mask[(cy * w + cx) as usize] {
                let p = self.image.get_pixel(cx as u32, cy as u32);
                return Some([p[0], p[1], p[2]]);
            }
        }
        let mut best_dist = i32::MAX;
        let mut best_rgb = None;
        for dy in -search_r..=search_r {
            for dx in -search_r..=search_r {
                let nx = cx + dx;
                let ny = cy + dy;
                if nx < 0 || ny < 0 || nx >= w || ny >= h {
                    continue;
                }
                if self.mask[(ny * w + nx) as usize] {
                    let d2 = dx * dx + dy * dy;
                    if d2 < best_dist {
                        best_dist = d2;
                        let p = self.image.get_pixel(nx as u32, ny as u32);
                        best_rgb = Some([p[0], p[1], p[2]]);
                    }
                }
            }
        }
        best_rgb
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ViewPairIou {
    pub view_a: String,
    pub view_b: String,
    pub comparison: String,
    pub iou: f32,
}

#[derive(Debug, Clone)]
pub struct RegistrationReport {
    pub views: Vec<RegisteredView>,
    pub pair_ious: Vec<ViewPairIou>,
    pub min_iou: f32,
    pub mean_iou: f32,
}

#[derive(Debug, Clone)]
pub struct RegistrationError {
    pub message: String,
    pub min_iou: f32,
    pub threshold: f32,
    pub pair_ious: Vec<ViewPairIou>,
    pub mismatch_png: Option<Vec<u8>>,
}

impl std::fmt::Display for RegistrationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

/// Splits a regular grid sheet into explicitly ordered orthographic views.
pub fn split_grid_sheet(
    sheet: &RgbaImage,
    cols: u32,
    rows: u32,
    order: &[ViewAxis],
) -> Result<Vec<(ViewAxis, RgbaImage)>, String> {
    if cols == 0 || rows == 0 {
        return Err("Grid cols and rows must both be >= 1".to_string());
    }
    let max_cells = (cols as usize) * (rows as usize);
    if order.is_empty() || order.len() > max_cells {
        return Err(format!(
            "Grid order length {} must be in 1..={max_cells}",
            order.len()
        ));
    }
    let cell_w = sheet.width / cols;
    let cell_h = sheet.height / rows;
    if cell_w == 0 || cell_h == 0 {
        return Err(format!(
            "Sheet {}x{} too small for {cols}x{rows} grid",
            sheet.width, sheet.height
        ));
    }
    let mut out = Vec::with_capacity(order.len());
    for (idx, &axis) in order.iter().enumerate() {
        let c = (idx as u32) % cols;
        let r = (idx as u32) / cols;
        let sub = sheet.crop(c * cell_w, r * cell_h, cell_w, cell_h)?;
        out.push((axis, sub));
    }
    Ok(out)
}

fn extract_foreground_mask(
    img: &RgbaImage,
    opts: &RegisterOptions,
) -> (Vec<bool>, Option<[u8; 3]>) {
    let w = img.width as usize;
    let h = img.height as usize;
    let mut has_transparent = false;
    for px in img.data.chunks_exact(4) {
        if px[3] < opts.alpha_threshold {
            has_transparent = true;
            break;
        }
    }
    if has_transparent {
        let mut mask = vec![false; w * h];
        for i in 0..(w * h) {
            mask[i] = img.data[i * 4 + 3] >= opts.alpha_threshold;
        }
        return (mask, None);
    }

    // Opaque sheet: sample 4 corners and flood-fill background from image border.
    let corners = [
        img.get_pixel(0, 0),
        img.get_pixel(img.width.saturating_sub(1), 0),
        img.get_pixel(0, img.height.saturating_sub(1)),
        img.get_pixel(img.width.saturating_sub(1), img.height.saturating_sub(1)),
    ];
    let bg_rgb = [
        ((corners[0][0] as u32 + corners[1][0] as u32 + corners[2][0] as u32 + corners[3][0] as u32) / 4) as u8,
        ((corners[0][1] as u32 + corners[1][1] as u32 + corners[2][1] as u32 + corners[3][1] as u32) / 4) as u8,
        ((corners[0][2] as u32 + corners[1][2] as u32 + corners[2][2] as u32 + corners[3][2] as u32) / 4) as u8,
    ];
    let tol = opts.bg_color_tolerance as i32;
    let corners_consistent = corners.iter().all(|c| {
        (c[0] as i32 - bg_rgb[0] as i32).abs() <= tol
            && (c[1] as i32 - bg_rgb[1] as i32).abs() <= tol
            && (c[2] as i32 - bg_rgb[2] as i32).abs() <= tol
    });
    if !corners_consistent {
        return (vec![true; w * h], None);
    }
    let is_bg_color = |x: u32, y: u32| -> bool {
        let p = img.get_pixel(x, y);
        (p[0] as i32 - bg_rgb[0] as i32).abs() <= tol
            && (p[1] as i32 - bg_rgb[1] as i32).abs() <= tol
            && (p[2] as i32 - bg_rgb[2] as i32).abs() <= tol
    };

    let mut is_bg = vec![false; w * h];
    let mut queue = VecDeque::new();
    for x in 0..img.width {
        for &y in &[0u32, img.height.saturating_sub(1)] {
            let idx = (y as usize) * w + (x as usize);
            if !is_bg[idx] && is_bg_color(x, y) {
                is_bg[idx] = true;
                queue.push_back((x, y));
            }
        }
    }
    for y in 0..img.height {
        for &x in &[0u32, img.width.saturating_sub(1)] {
            let idx = (y as usize) * w + (x as usize);
            if !is_bg[idx] && is_bg_color(x, y) {
                is_bg[idx] = true;
                queue.push_back((x, y));
            }
        }
    }
    while let Some((cx, cy)) = queue.pop_front() {
        for (dx, dy) in [(1i32, 0i32), (-1, 0), (0, 1), (0, -1)] {
            let nx = cx as i32 + dx;
            let ny = cy as i32 + dy;
            if nx < 0 || ny < 0 || nx >= img.width as i32 || ny >= img.height as i32 {
                continue;
            }
            let idx = (ny as usize) * w + (nx as usize);
            if !is_bg[idx] && is_bg_color(nx as u32, ny as u32) {
                is_bg[idx] = true;
                queue.push_back((nx as u32, ny as u32));
            }
        }
    }
    let mut mask: Vec<bool> = is_bg.into_iter().map(|b| !b).collect();
    // If an opaque view was already tightly pre-cropped with uniform foreground color touching all 4 edges,
    // flood-fill marks 100% of pixels as background; treat the whole frame as foreground instead.
    if !mask.iter().any(|&v| v) {
        mask.fill(true);
        return (mask, None);
    }
    (mask, Some(bg_rgb))
}

/// Strips a 1px dark outer silhouette outline only where pixels are near-black and border background.
fn strip_dark_outer_outline(img: &RgbaImage, mask: &mut [bool]) {
    let w = img.width as i32;
    let h = img.height as i32;
    let orig = mask.to_vec();
    for y in 0..h {
        for x in 0..w {
            let idx = (y * w + x) as usize;
            if !orig[idx] {
                continue;
            }
            let touches_bg = [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().any(|&(dx, dy)| {
                let nx = x + dx;
                let ny = y + dy;
                nx < 0 || ny < 0 || nx >= w || ny >= h || !orig[(ny * w + nx) as usize]
            });
            if !touches_bg {
                continue;
            }
            let p = img.get_pixel(x as u32, y as u32);
            let luma = (p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000;
            // Only strip very dark ink outlines (luma < 36) while keeping inner fg intact.
            if luma < 36 {
                let fg_neighbors = [(1, 0), (-1, 0), (0, 1), (0, -1)]
                    .iter()
                    .filter(|&&(dx, dy)| {
                        let nx = x + dx;
                        let ny = y + dy;
                        nx >= 0 && ny >= 0 && nx < w && ny < h && orig[(ny * w + nx) as usize]
                    })
                    .count();
                if fg_neighbors >= 2 {
                    mask[idx] = false;
                }
            }
        }
    }
}

fn crop_registered_view(
    axis: ViewAxis,
    img: &RgbaImage,
    opts: &RegisterOptions,
) -> Result<RegisteredView, String> {
    let (mut mask, bg_key_rgb) = extract_foreground_mask(img, opts);
    if opts.strip_outer_outline {
        strip_dark_outer_outline(img, &mut mask);
    }
    let mut min_x = img.width;
    let mut min_y = img.height;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut fg_count = 0usize;
    for y in 0..img.height {
        for x in 0..img.width {
            if mask[(y * img.width + x) as usize] {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
                fg_count += 1;
            }
        }
    }
    if fg_count == 0 {
        return Err(format!(
            "View '{}' contains zero foreground pixels after background keying",
            axis.as_str()
        ));
    }
    let bw = max_x - min_x + 1;
    let bh = max_y - min_y + 1;
    let cropped = img.crop(min_x, min_y, bw, bh)?;
    let mut cropped_mask = vec![false; (bw * bh) as usize];
    for dy in 0..bh {
        for dx in 0..bw {
            cropped_mask[(dy * bw + dx) as usize] =
                mask[((min_y + dy) * img.width + (min_x + dx)) as usize];
        }
    }
    Ok(RegisteredView {
        axis,
        image: cropped,
        mask: cropped_mask,
        source_bbox: [min_x, min_y, bw, bh],
        fg_pixels: fg_count,
        bg_key_rgb,
    })
}

fn compute_mirrored_silhouette_iou(
    a: &RegisteredView,
    b: &RegisteredView,
    grid_res: u32,
) -> (f32, RgbaImage) {
    let mut inter = 0u32;
    let mut union = 0u32;
    let mut diag = RgbaImage::new(grid_res, grid_res);
    for gy in 0..grid_res {
        let v = (gy as f32 + 0.5) / grid_res as f32;
        for gx in 0..grid_res {
            let u = (gx as f32 + 0.5) / grid_res as f32;
            let fa = a.sample_mask_uv(u, v);
            let fb = b.sample_mask_uv(1.0 - u, v);
            match (fa, fb) {
                (true, true) => {
                    inter += 1;
                    union += 1;
                    diag.set_pixel(gx, gy, [64, 210, 110, 255]); // green = consistent
                }
                (true, false) => {
                    union += 1;
                    diag.set_pixel(gx, gy, [235, 70, 70, 255]); // red = A only
                }
                (false, true) => {
                    union += 1;
                    diag.set_pixel(gx, gy, [70, 130, 240, 255]); // blue = B only
                }
                (false, false) => {
                    diag.set_pixel(gx, gy, [20, 22, 28, 255]);
                }
            }
        }
    }
    let iou = if union == 0 {
        0.0
    } else {
        inter as f32 / union as f32
    };
    (iou, diag)
}

fn compute_vertical_profile_iou(a: &RegisteredView, b: &RegisteredView, samples: u32) -> f32 {
    let mut inter = 0u32;
    let mut union = 0u32;
    for gy in 0..samples {
        let v = (gy as f32 + 0.5) / samples as f32;
        let mut row_a = false;
        let mut row_b = false;
        for gx in 0..samples {
            let u = (gx as f32 + 0.5) / samples as f32;
            if a.sample_mask_uv(u, v) {
                row_a = true;
            }
            if b.sample_mask_uv(u, v) {
                row_b = true;
            }
            if row_a && row_b {
                break;
            }
        }
        if row_a && row_b {
            inter += 1;
            union += 1;
        } else if row_a || row_b {
            union += 1;
        }
    }
    if union == 0 {
        0.0
    } else {
        inter as f32 / union as f32
    }
}

fn compute_horizontal_span_iou(
    top: &RegisteredView,
    side: &RegisteredView,
    top_uses_v: bool,
    samples: u32,
) -> f32 {
    let mut inter = 0u32;
    let mut union = 0u32;
    for idx in 0..samples {
        let t = (idx as f32 + 0.5) / samples as f32;
        let mut has_top = false;
        let mut has_side = false;
        for s in 0..samples {
            let o = (s as f32 + 0.5) / samples as f32;
            let top_hit = if top_uses_v {
                top.sample_mask_uv(o, t)
            } else {
                top.sample_mask_uv(t, o)
            };
            if top_hit {
                has_top = true;
            }
            if side.sample_mask_uv(t, o) {
                has_side = true;
            }
            if has_top && has_side {
                break;
            }
        }
        if has_top && has_side {
            inter += 1;
            union += 1;
        } else if has_top || has_side {
            union += 1;
        }
    }
    if union == 0 {
        0.0
    } else {
        inter as f32 / union as f32
    }
}

/// Registers explicit multi-view orthographic images, strips backgrounds/outlines, aligns bounding boxes,
/// and enforces cross-view projection silhouette consistency IoU >= `opts.iou_threshold` (default `0.78`).
pub fn register_views(
    inputs: &[(ViewAxis, RgbaImage)],
    opts: &RegisterOptions,
) -> Result<RegistrationReport, RegistrationError> {
    if inputs.is_empty() {
        return Err(RegistrationError {
            message: "At least one orthographic view is required".to_string(),
            min_iou: 0.0,
            threshold: opts.iou_threshold,
            pair_ious: Vec::new(),
            mismatch_png: None,
        });
    }
    let mut views = Vec::with_capacity(inputs.len());
    for (axis, img) in inputs {
        match crop_registered_view(*axis, img, opts) {
            Ok(v) => views.push(v),
            Err(msg) => {
                return Err(RegistrationError {
                    message: msg,
                    min_iou: 0.0,
                    threshold: opts.iou_threshold,
                    pair_ious: Vec::new(),
                    mismatch_png: None,
                });
            }
        }
    }

    let find = |ax: ViewAxis| views.iter().find(|v| v.axis == ax);
    let mut pair_ious = Vec::new();
    let mut worst_diag: Option<(f32, RgbaImage)> = None;

    if let (Some(front), Some(back)) = (find(ViewAxis::Front), find(ViewAxis::Back)) {
        let (iou, diag) = compute_mirrored_silhouette_iou(front, back, 64);
        pair_ious.push(ViewPairIou {
            view_a: "front".to_string(),
            view_b: "back".to_string(),
            comparison: "mirrored_silhouette".to_string(),
            iou,
        });
        if worst_diag.as_ref().is_none_or(|(w, _)| iou < *w) {
            worst_diag = Some((iou, diag));
        }
    }
    if let (Some(left), Some(right)) = (find(ViewAxis::Left), find(ViewAxis::Right)) {
        let (iou, diag) = compute_mirrored_silhouette_iou(left, right, 64);
        pair_ious.push(ViewPairIou {
            view_a: "left".to_string(),
            view_b: "right".to_string(),
            comparison: "mirrored_silhouette".to_string(),
            iou,
        });
        if worst_diag.as_ref().is_none_or(|(w, _)| iou < *w) {
            worst_diag = Some((iou, diag));
        }
    }
    if let Some(front) = find(ViewAxis::Front) {
        for side_ax in [ViewAxis::Left, ViewAxis::Right] {
            if let Some(side) = find(side_ax) {
                let iou = compute_vertical_profile_iou(front, side, 64);
                pair_ious.push(ViewPairIou {
                    view_a: "front".to_string(),
                    view_b: side_ax.as_str().to_string(),
                    comparison: "vertical_profile".to_string(),
                    iou,
                });
            }
        }
    }
    if let Some(top) = find(ViewAxis::Top) {
        if let Some(front) = find(ViewAxis::Front) {
            let iou = compute_horizontal_span_iou(top, front, false, 64);
            pair_ious.push(ViewPairIou {
                view_a: "top".to_string(),
                view_b: "front".to_string(),
                comparison: "x_span_profile".to_string(),
                iou,
            });
        }
        if let Some(left) = find(ViewAxis::Left) {
            let iou = compute_horizontal_span_iou(top, left, true, 64);
            pair_ious.push(ViewPairIou {
                view_a: "top".to_string(),
                view_b: "left".to_string(),
                comparison: "z_span_profile".to_string(),
                iou,
            });
        }
    }

    let (min_iou, mean_iou) = if pair_ious.is_empty() {
        (1.0, 1.0)
    } else {
        let min_v = pair_ious
            .iter()
            .map(|p| p.iou)
            .fold(f32::INFINITY, f32::min);
        let mean_v = pair_ious.iter().map(|p| p.iou).sum::<f32>() / pair_ious.len() as f32;
        (min_v, mean_v)
    };

    if min_iou < opts.iou_threshold {
        let mismatch_png = worst_diag.and_then(|(_, img)| img.encode_png().ok());
        return Err(RegistrationError {
            message: format!(
                "Multi-view silhouette IoU gate failed: min_iou={min_iou:.3} < threshold={:.3}",
                opts.iou_threshold
            ),
            min_iou,
            threshold: opts.iou_threshold,
            pair_ious,
            mismatch_png,
        });
    }

    Ok(RegistrationReport {
        views,
        pair_ious,
        min_iou,
        mean_iou,
    })
}
