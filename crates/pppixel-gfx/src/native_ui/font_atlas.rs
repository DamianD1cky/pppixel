use std::collections::BTreeMap;

use pppixel_core::{EngineError, EngineResult};

pub const FONT_ATLAS_SIZE: u32 = 2048;
const GLYPH_PADDING: u32 = 1;

pub static BUILTIN_CJK_PIXEL_FONT_BYTES: &[u8] =
    include_bytes!("../../../../assets/fonts/fusion-pixel-12px-zh_hans.ttf");
pub static BUILTIN_CJK_PIXEL_FONT_LICENSE: &str =
    include_str!("../../../../assets/fonts/FUSION_PIXEL_OFL_LICENSE.txt");

#[derive(Debug, Clone, Copy)]
pub struct CachedGlyph {
    pub uv_min: [f32; 2],
    pub uv_max: [f32; 2],
    pub width: u32,
    pub height: u32,
    pub xmin: i32,
    pub ymin: i32,
    pub advance_px: i32,
    pub last_used_frame: u64,
}

pub struct FontAtlas {
    font: fontdue::Font,
    cache: BTreeMap<(char, u16), CachedGlyph>,
    atlas_size: u32,
    cursor_x: u32,
    cursor_y: u32,
    shelf_height: u32,
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub frame_counter: u64,
    pub missing_glyph_hits: u64,
    pub eviction_count: u64,
    pub atlas_epoch: u64,
    pub crisp_pixel_cutoff: bool,
}

impl FontAtlas {
    pub fn new_builtin(device: &wgpu::Device) -> EngineResult<Self> {
        Self::from_bytes(device, BUILTIN_CJK_PIXEL_FONT_BYTES)
    }

    pub fn from_bytes(device: &wgpu::Device, font_bytes: &[u8]) -> EngineResult<Self> {
        Self::from_bytes_with_size(device, font_bytes, FONT_ATLAS_SIZE)
    }

    pub fn from_bytes_with_size(
        device: &wgpu::Device,
        font_bytes: &[u8],
        atlas_size: u32,
    ) -> EngineResult<Self> {
        let atlas_size = atlas_size.clamp(64, FONT_ATLAS_SIZE);
        let font = fontdue::Font::from_bytes(font_bytes, fontdue::FontSettings::default())
            .map_err(|msg| EngineError::InvalidAssetInput {
                path: "builtin_cjk_font".to_string(),
                reason: format!("fontdue failed to parse font: {msg}"),
            })?;

        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("native_ui.font_atlas_r8"),
            size: wgpu::Extent3d {
                width: atlas_size,
                height: atlas_size,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        Ok(Self {
            font,
            cache: BTreeMap::new(),
            atlas_size,
            cursor_x: GLYPH_PADDING,
            cursor_y: GLYPH_PADDING,
            shelf_height: 0,
            texture,
            view,
            frame_counter: 1,
            missing_glyph_hits: 0,
            eviction_count: 0,
            atlas_epoch: 0,
            crisp_pixel_cutoff: true,
        })
    }

    /// Pre-warms all glyphs needed for the current frame BEFORE vertex batching begins so that
    /// LRU compaction never overwrites atlas slots referenced by already-emitted quads.
    pub fn prepare_glyphs(&mut self, queue: &wgpu::Queue, glyphs: &[(char, u16)]) {
        for &(ch, px_size) in glyphs {
            let _ = self.get_or_rasterize(queue, ch, px_size);
        }
    }

    /// Read-only cache lookup used during vertex batch emission after `prepare_glyphs`.
    /// Never mutates or compacts the GPU atlas mid-batch; returns an empty glyph with
    /// accurate advance if a glyph was evicted during single-frame atlas overflow.
    pub fn get_cached(&self, ch: char, px_size: u16) -> CachedGlyph {
        let size = px_size.max(8);
        if let Some(entry) = self.cache.get(&(ch, size)) {
            return *entry;
        }
        CachedGlyph {
            uv_min: [0.0, 0.0],
            uv_max: [0.0, 0.0],
            width: 0,
            height: 0,
            xmin: 0,
            ymin: 0,
            advance_px: self.char_advance_px(ch, size) as i32,
            last_used_frame: self.frame_counter,
        }
    }

    pub fn begin_frame(&mut self) {
        self.frame_counter = self.frame_counter.saturating_add(1);
    }

    pub fn has_glyph(&self, ch: char) -> bool {
        ch.is_whitespace() || self.font.lookup_glyph_index(ch) != 0
    }

    pub fn line_height_px(&self, px_size: u16) -> u32 {
        let size = px_size.max(8) as f32;
        if let Some(lm) = self.font.horizontal_line_metrics(size) {
            lm.new_line_size.ceil().max(size) as u32
        } else {
            (size * 1.25).ceil() as u32
        }
    }

    pub fn ascent_px(&self, px_size: u16) -> i32 {
        let size = px_size.max(8) as f32;
        if let Some(lm) = self.font.horizontal_line_metrics(size) {
            lm.ascent.ceil() as i32
        } else {
            (size * 0.85).ceil() as i32
        }
    }

    pub fn char_advance_px(&self, ch: char, px_size: u16) -> u32 {
        let metrics = self.font.metrics(ch, px_size.max(8) as f32);
        let base = metrics.advance_width.ceil().max(1.0) as i32;
        let padded = if metrics.width > 0 {
            base.max(metrics.xmin + metrics.width as i32 + 1)
        } else {
            base
        };
        padded.max(1) as u32
    }

    pub fn measure_line_width(&self, line: &str, px_size: u16) -> u32 {
        let mut width = 0u32;
        for ch in line.chars() {
            width = width.saturating_add(self.char_advance_px(ch, px_size));
        }
        width
    }

    /// Wraps mixed ASCII + CJK text into lines fitting within `max_width_px`.
    pub fn wrap_text(&self, text: &str, px_size: u16, max_width_px: u32) -> Vec<String> {
        let limit = max_width_px.max(px_size.max(8) as u32);
        let mut lines = Vec::new();
        for paragraph in text.split('\n') {
            if paragraph.is_empty() {
                lines.push(String::new());
                continue;
            }
            let mut current = String::new();
            let mut cur_w = 0u32;
            for ch in paragraph.chars() {
                let adv = self.char_advance_px(ch, px_size);
                if !current.is_empty() && cur_w.saturating_add(adv) > limit {
                    lines.push(current);
                    current = String::new();
                    cur_w = 0;
                    if ch == ' ' {
                        continue;
                    }
                }
                current.push(ch);
                cur_w = cur_w.saturating_add(adv);
            }
            lines.push(current);
        }
        if lines.is_empty() {
            lines.push(String::new());
        }
        lines
    }

    /// Rasterizes (or fetches from LRU cache) a glyph into the 2048x2048 R8Unorm GPU texture.
    pub fn get_or_rasterize(
        &mut self,
        queue: &wgpu::Queue,
        ch: char,
        px_size: u16,
    ) -> CachedGlyph {
        let size = px_size.max(8);
        let key = (ch, size);
        if let Some(entry) = self.cache.get_mut(&key) {
            entry.last_used_frame = self.frame_counter;
            return *entry;
        }

        if !ch.is_whitespace() && self.font.lookup_glyph_index(ch) == 0 {
            self.missing_glyph_hits += 1;
        }

        let (metrics, mut bitmap) = self.font.rasterize(ch, size as f32);
        if self.crisp_pixel_cutoff {
            // Keep pixel CJK font razor sharp without blurry subpixel AA fringes.
            for alpha in &mut bitmap {
                *alpha = if *alpha >= 118 { 255 } else { 0 };
            }
        }

        let gw = metrics.width as u32;
        let gh = metrics.height as u32;
        let max_dim = self.atlas_size.saturating_sub(GLYPH_PADDING * 2);
        let base_adv = metrics.advance_width.ceil().max(1.0) as i32;
        let advance_px = if gw > 0 {
            base_adv.max(metrics.xmin + gw as i32 + 1)
        } else {
            base_adv
        };

        if gw == 0 || gh == 0 || gw > max_dim || gh > max_dim {
            let empty = CachedGlyph {
                uv_min: [0.0, 0.0],
                uv_max: [0.0, 0.0],
                width: 0,
                height: 0,
                xmin: metrics.xmin,
                ymin: metrics.ymin,
                advance_px,
                last_used_frame: self.frame_counter,
            };
            self.cache.insert(key, empty);
            return empty;
        }

        let (dst_x, dst_y) = match self.alloc_rect(gw, gh) {
            Some(pos) => pos,
            None => {
                // Compact atlas retaining current-frame and most-recently-used glyphs.
                self.evict_and_compact(queue);
                match self.alloc_rect(gw, gh) {
                    Some(pos) => pos,
                    None => {
                        // Even after compacting, only current-frame pinned glyphs overflow the atlas:
                        // fall back to full clean reset so this glyph never writes out of bounds.
                        self.clear_atlas_texture(queue);
                        self.cache.clear();
                        self.cursor_x = GLYPH_PADDING;
                        self.cursor_y = GLYPH_PADDING;
                        self.shelf_height = 0;
                        self.atlas_epoch = self.atlas_epoch.saturating_add(1);
                        let Some(pos) = self.alloc_rect(gw, gh) else {
                            return CachedGlyph {
                                uv_min: [0.0, 0.0],
                                uv_max: [0.0, 0.0],
                                width: 0,
                                height: 0,
                                xmin: metrics.xmin,
                                ymin: metrics.ymin,
                                advance_px,
                                last_used_frame: self.frame_counter,
                            };
                        };
                        pos
                    }
                }
            }
        };

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: dst_x,
                    y: dst_y,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &bitmap,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(gw),
                rows_per_image: Some(gh),
            },
            wgpu::Extent3d {
                width: gw,
                height: gh,
                depth_or_array_layers: 1,
            },
        );

        let inv = 1.0 / (self.atlas_size as f32);
        let cached = CachedGlyph {
            uv_min: [dst_x as f32 * inv, dst_y as f32 * inv],
            uv_max: [(dst_x + gw) as f32 * inv, (dst_y + gh) as f32 * inv],
            width: gw,
            height: gh,
            xmin: metrics.xmin,
            ymin: metrics.ymin,
            advance_px,
            last_used_frame: self.frame_counter,
        };
        self.cache.insert(key, cached);
        cached
    }

    pub fn cached_glyph_count(&self) -> usize {
        self.cache.len()
    }

    pub fn vram_bytes(&self) -> u64 {
        (self.atlas_size as u64) * (self.atlas_size as u64)
    }

    fn alloc_rect(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        let pw = w.checked_add(GLYPH_PADDING)?;
        let ph = h.checked_add(GLYPH_PADDING)?;
        if self.cursor_x.checked_add(pw)? <= self.atlas_size
            && self.cursor_y.checked_add(ph)? <= self.atlas_size
        {
            let pos = (self.cursor_x, self.cursor_y);
            self.cursor_x += pw;
            self.shelf_height = self.shelf_height.max(ph);
            return Some(pos);
        }
        let next_y = self.cursor_y.checked_add(self.shelf_height)?;
        if GLYPH_PADDING.checked_add(pw)? <= self.atlas_size
            && next_y.checked_add(ph)? <= self.atlas_size
        {
            self.cursor_x = GLYPH_PADDING + pw;
            self.cursor_y = next_y;
            self.shelf_height = ph;
            return Some((GLYPH_PADDING, next_y));
        }
        None
    }

    fn clear_atlas_texture(&self, queue: &wgpu::Queue) {
        let zeros = vec![0u8; (self.atlas_size as usize) * (self.atlas_size as usize)];
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &zeros,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(self.atlas_size),
                rows_per_image: Some(self.atlas_size),
            },
            wgpu::Extent3d {
                width: self.atlas_size,
                height: self.atlas_size,
                depth_or_array_layers: 1,
            },
        );
    }

    fn evict_and_compact(&mut self, queue: &wgpu::Queue) {
        let stale_cutoff = self.frame_counter.saturating_sub(2);
        let prev_count = self.cache.len();
        // Retain current-frame pinned glyphs and recently-used LRU glyphs, dropping stale ones.
        let mut retained: Vec<((char, u16), u64)> = self
            .cache
            .iter()
            .filter(|(_, g)| g.last_used_frame >= self.frame_counter || g.last_used_frame > stale_cutoff)
            .map(|(&k, g)| (k, g.last_used_frame))
            .collect();
        retained.sort_by_key(|a| std::cmp::Reverse(a.1));

        self.cache.clear();
        self.cursor_x = GLYPH_PADDING;
        self.cursor_y = GLYPH_PADDING;
        self.shelf_height = 0;
        self.clear_atlas_texture(queue);
        self.eviction_count = self.eviction_count.saturating_add(1);
        self.atlas_epoch = self.atlas_epoch.saturating_add(1);

        let inv = 1.0 / (self.atlas_size as f32);
        let max_dim = self.atlas_size.saturating_sub(GLYPH_PADDING * 2);
        for ((ch, size), last_frame) in retained {
            let (metrics, mut bitmap) = self.font.rasterize(ch, size as f32);
            if self.crisp_pixel_cutoff {
                for alpha in &mut bitmap {
                    *alpha = if *alpha >= 118 { 255 } else { 0 };
                }
            }
            let gw = metrics.width as u32;
            let gh = metrics.height as u32;
            let base_adv = metrics.advance_width.ceil().max(1.0) as i32;
            let advance_px = if gw > 0 {
                base_adv.max(metrics.xmin + gw as i32 + 1)
            } else {
                base_adv
            };
            if gw == 0 || gh == 0 || gw > max_dim || gh > max_dim {
                continue;
            }
            // Keep at least a quarter of atlas height free for incoming glyphs after compaction.
            if self.cursor_y > (self.atlas_size * 3) / 4 && last_frame < self.frame_counter {
                continue;
            }
            let Some((dst_x, dst_y)) = self.alloc_rect(gw, gh) else {
                break;
            };
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: dst_x,
                        y: dst_y,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &bitmap,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(gw),
                    rows_per_image: Some(gh),
                },
                wgpu::Extent3d {
                    width: gw,
                    height: gh,
                    depth_or_array_layers: 1,
                },
            );
            self.cache.insert(
                (ch, size),
                CachedGlyph {
                    uv_min: [dst_x as f32 * inv, dst_y as f32 * inv],
                    uv_max: [(dst_x + gw) as f32 * inv, (dst_y + gh) as f32 * inv],
                    width: gw,
                    height: gh,
                    xmin: metrics.xmin,
                    ymin: metrics.ymin,
                    advance_px,
                    last_used_frame: last_frame,
                },
            );
        }
        tracing::debug!(
            prev_count,
            retained = self.cache.len(),
            evictions = self.eviction_count,
            "native_ui font atlas LRU compacted"
        );
    }
}
