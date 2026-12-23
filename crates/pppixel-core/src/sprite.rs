use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpriteFrame {
    /// Flat RGBA array of length width * height * 4
    pub pixels: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PixelSpriteAsset {
    pub id: u32,
    pub name: String,
    pub width: u8,
    pub height: u8,
    pub fps: f32,
    pub frames: Vec<SpriteFrame>,
}

impl PixelSpriteAsset {
    pub fn new_blank(id: u32, name: impl Into<String>, width: u8, height: u8) -> Self {
        let w = width.clamp(8, 128);
        let h = height.clamp(8, 128);
        Self {
            id,
            name: name.into(),
            width: w,
            height: h,
            fps: 6.0,
            frames: vec![SpriteFrame {
                pixels: vec![0; (w as usize) * (h as usize) * 4],
            }],
        }
    }

    pub fn set_pixel(&mut self, frame_idx: usize, x: u8, y: u8, rgba: [u8; 4]) {
        if x >= self.width || y >= self.height {
            return;
        }
        if let Some(frame) = self.frames.get_mut(frame_idx) {
            let off = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
            if off + 4 <= frame.pixels.len() {
                frame.pixels[off..off + 4].copy_from_slice(&rgba);
            }
        }
    }

    pub fn get_pixel(&self, frame_idx: usize, x: i32, y: i32) -> [u8; 4] {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return [0, 0, 0, 0];
        }
        if let Some(frame) = self.frames.get(frame_idx) {
            let off = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
            if off + 4 <= frame.pixels.len() {
                return [
                    frame.pixels[off],
                    frame.pixels[off + 1],
                    frame.pixels[off + 2],
                    frame.pixels[off + 3],
                ];
            }
        }
        [0, 0, 0, 0]
    }

    pub fn duplicate_frame(&mut self, frame_idx: usize) -> usize {
        let src = self
            .frames
            .get(frame_idx)
            .cloned()
            .unwrap_or_else(|| SpriteFrame {
                pixels: vec![0; (self.width as usize) * (self.height as usize) * 4],
            });
        self.frames.push(src);
        self.frames.len() - 1
    }

    /// Built-in 3-frame animated HD-2D 2D pixel sprite: Cyan Slime (16x16)
    pub fn sample_slime(id: u32) -> Self {
        let mut s = Self::new_blank(id, "史莱姆 · Slime.spr", 16, 16);
        s.fps = 5.0;
        s.frames.clear();
        let frames_spec: [(i32, i32, i32); 3] = [(0, 6, 5), (1, 7, 4), (-1, 5, 6)];
        for (y_shift, rx, ry) in frames_spec {
            let mut f = SpriteFrame { pixels: vec![0; 16 * 16 * 4] };
            let cx = 7.5f32;
            let cy = (11.0 + y_shift as f32) as f32;
            for y in 0..16u8 {
                for x in 0..16u8 {
                    let dx = (x as f32 - cx) / (rx as f32);
                    let dy = (y as f32 - cy) / (ry as f32);
                    let d2 = dx * dx + dy * dy;
                    if d2 <= 1.0 && (y as i32) <= 13 {
                        let off = ((y as usize) * 16 + (x as usize)) * 4;
                        let is_outline = d2 > 0.72 || y == 13;
                        let is_spec = (x == 5 || x == 6) && (y as i32 == (cy as i32 - 2));
                        let is_eye = (x == 6 || x == 10) && (y as i32 == cy as i32);
                        let col = if is_eye {
                            [22, 32, 48, 255]
                        } else if is_spec {
                            [222, 255, 248, 255]
                        } else if is_outline {
                            [36, 134, 138, 255]
                        } else if (y as f32) < cy {
                            [104, 232, 206, 255]
                        } else {
                            [64, 194, 178, 255]
                        };
                        f.pixels[off..off + 4].copy_from_slice(&col);
                    }
                }
            }
            s.frames.push(f);
        }
        s
    }

    /// Built-in 3-frame animated Flame Spirit (16x16)
    pub fn sample_flame(id: u32) -> Self {
        let mut s = Self::new_blank(id, "焰灵 · Wisp.spr", 16, 16);
        s.fps = 7.0;
        s.frames.clear();
        for fi in 0..3i32 {
            let mut f = SpriteFrame { pixels: vec![0; 16 * 16 * 4] };
            let sway = if fi == 1 { 1 } else if fi == 2 { -1 } else { 0 };
            for y in 2..15u8 {
                for x in 3..13u8 {
                    let t = (14.0 - y as f32) / 12.0; // 0 at base, 1 at tip
                    let center = 7.5 + (sway as f32) * t;
                    let half = (4.4 * (1.0 - t * 0.78)).max(0.7);
                    let dist = (x as f32 - center).abs() / half;
                    if dist <= 1.0 {
                        let off = ((y as usize) * 16 + (x as usize)) * 4;
                        let col = if dist < 0.38 && y >= 7 && y <= 12 {
                            [255, 248, 196, 255]
                        } else if dist < 0.72 {
                            [255, 174, 66, 255]
                        } else {
                            [224, 78, 44, 255]
                        };
                        f.pixels[off..off + 4].copy_from_slice(&col);
                    }
                }
            }
            // Cute eyes
            for ex in [6usize, 9usize] {
                let off = (10 * 16 + ex) * 4;
                f.pixels[off..off + 4].copy_from_slice(&[34, 18, 14, 255]);
            }
            s.frames.push(f);
        }
        s
    }
}
