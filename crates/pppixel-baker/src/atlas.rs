use pppixel_core::{AtlasRect, EngineError, EngineResult, SurfaceEncoding, MAX_ATLAS_PAGE_SIZE};

use crate::{BakedSubMeshPayload, EncodedColorData};

const ATLAS_PADDING_PX: u32 = 1;

#[derive(Debug, Clone)]
pub enum AtlasColorPlane {
    Indexed16(Vec<u16>),
    DirectRgba8(Vec<[u8; 4]>),
}

#[derive(Debug, Clone)]
pub struct AtlasPageData {
    pub width: u32,
    pub height: u32,
    pub encoding: SurfaceEncoding,
    pub color: AtlasColorPlane,
    pub normal_mat_rgba: Vec<[u8; 4]>,
    pub height_u8: Vec<u8>,
    cursor_x: u32,
    cursor_y: u32,
    shelf_height: u32,
}

impl AtlasPageData {
    fn new(size: u32, encoding: SurfaceEncoding) -> Self {
        let total = (size as usize) * (size as usize);
        let color = match encoding {
            SurfaceEncoding::Indexed16 => AtlasColorPlane::Indexed16(vec![0; total]),
            SurfaceEncoding::DirectRgba8 => AtlasColorPlane::DirectRgba8(vec![[0, 0, 0, 0]; total]),
        };
        Self {
            width: size,
            height: size,
            encoding,
            color,
            normal_mat_rgba: vec![[128, 128, 0, 0]; total],
            height_u8: vec![0; total],
            cursor_x: ATLAS_PADDING_PX,
            cursor_y: ATLAS_PADDING_PX,
            shelf_height: 0,
        }
    }

    fn try_alloc(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        let padded_w = w.checked_add(ATLAS_PADDING_PX)?;
        let padded_h = h.checked_add(ATLAS_PADDING_PX)?;
        if self.cursor_x.checked_add(padded_w)? <= self.width
            && self.cursor_y.checked_add(padded_h)? <= self.height
        {
            let pos = (self.cursor_x, self.cursor_y);
            self.cursor_x += padded_w;
            self.shelf_height = self.shelf_height.max(padded_h);
            return Some(pos);
        }
        let next_y = self.cursor_y.checked_add(self.shelf_height)?;
        if ATLAS_PADDING_PX.checked_add(padded_w)? <= self.width
            && next_y.checked_add(padded_h)? <= self.height
        {
            self.cursor_x = ATLAS_PADDING_PX + padded_w;
            self.cursor_y = next_y;
            self.shelf_height = padded_h;
            return Some((ATLAS_PADDING_PX, next_y));
        }
        None
    }

    /// Bytes occupied on GPU by color/index + normal_mat (`RGBA8`) + height (`R8`).
    pub fn vram_bytes(&self) -> u64 {
        let pixels = (self.width as u64) * (self.height as u64);
        let color_bpp: u64 = match self.encoding {
            SurfaceEncoding::Indexed16 => 2,   // R16Uint
            SurfaceEncoding::DirectRgba8 => 4, // RGBA8
        };
        // color_bpp + 4 bytes normal_mat (RGBA8) + 1 byte height_u8 (R8)
        pixels * (color_bpp + 5)
    }
}

#[derive(Debug, Clone)]
pub struct AtlasPageBuilder {
    page_size: u32,
    pub pages: Vec<AtlasPageData>,
}

pub(crate) struct AtlasRollbackSnapshot {
    page_count: usize,
    cursors: Vec<(u32, u32, u32)>,
}

impl AtlasPageBuilder {
    pub fn new(page_size: u32) -> Self {
        let clamped = page_size.clamp(128, MAX_ATLAS_PAGE_SIZE);
        Self {
            page_size: clamped,
            pages: Vec::new(),
        }
    }

    pub(crate) fn snapshot(&self) -> AtlasRollbackSnapshot {
        AtlasRollbackSnapshot {
            page_count: self.pages.len(),
            cursors: self
                .pages
                .iter()
                .map(|p| (p.cursor_x, p.cursor_y, p.shelf_height))
                .collect(),
        }
    }

    pub(crate) fn rollback(&mut self, snap: AtlasRollbackSnapshot, written_rects: &[AtlasRect]) {
        self.pages.truncate(snap.page_count);
        for (page, (cx, cy, sh)) in self.pages.iter_mut().zip(snap.cursors) {
            page.cursor_x = cx;
            page.cursor_y = cy;
            page.shelf_height = sh;
        }
        for rect in written_rects {
            let page_idx = rect.page as usize;
            if let Some(page) = self.pages.get_mut(page_idx) {
                for py in 0..rect.height {
                    for px in 0..rect.width {
                        let dst_i = ((rect.y + py) as usize) * (page.width as usize)
                            + ((rect.x + px) as usize);
                        match &mut page.color {
                            AtlasColorPlane::Indexed16(dst) => dst[dst_i] = 0,
                            AtlasColorPlane::DirectRgba8(dst) => dst[dst_i] = [0, 0, 0, 0],
                        }
                        page.normal_mat_rgba[dst_i] = [128, 128, 0, 0];
                        page.height_u8[dst_i] = 0;
                    }
                }
            }
        }
    }

    pub fn pack_payload(
        &mut self,
        asset_id: &str,
        payload: &BakedSubMeshPayload,
    ) -> EngineResult<AtlasRect> {
        if payload.width == 0 || payload.height == 0 {
            return Err(EngineError::InvalidAssetInput {
                path: asset_id.to_string(),
                reason: format!(
                    "cannot pack zero-sized payload {}x{}",
                    payload.width, payload.height
                ),
            });
        }
        let req_w = payload.width.checked_add(2 * ATLAS_PADDING_PX);
        let req_h = payload.height.checked_add(2 * ATLAS_PADDING_PX);
        if req_w.is_none_or(|w| w > self.page_size) || req_h.is_none_or(|h| h > self.page_size)
        {
            return Err(EngineError::AtlasOverflow {
                asset_id: asset_id.to_string(),
                width: payload.width,
                height: payload.height,
                max_page: self.page_size,
            });
        }

        let encoding = match &payload.color {
            EncodedColorData::Indexed16(_) => SurfaceEncoding::Indexed16,
            EncodedColorData::DirectRgba8(_) => SurfaceEncoding::DirectRgba8,
        };

        let mut chosen: Option<(usize, u32, u32)> = None;
        for (idx, page) in self.pages.iter_mut().enumerate() {
            if page.encoding != encoding {
                continue;
            }
            if let Some((x, y)) = page.try_alloc(payload.width, payload.height) {
                chosen = Some((idx, x, y));
                break;
            }
        }
        let (page_idx, dst_x, dst_y) = match chosen {
            Some(c) => c,
            None => {
                let mut page = AtlasPageData::new(self.page_size, encoding);
                let (x, y) = page.try_alloc(payload.width, payload.height).ok_or_else(|| {
                    EngineError::AtlasOverflow {
                        asset_id: asset_id.to_string(),
                        width: payload.width,
                        height: payload.height,
                        max_page: self.page_size,
                    }
                })?;
                self.pages.push(page);
                (self.pages.len() - 1, x, y)
            }
        };

        let page = &mut self.pages[page_idx];
        for py in 0..payload.height {
            for px in 0..payload.width {
                let src_i = (py as usize) * (payload.width as usize) + (px as usize);
                let dst_i = ((dst_y + py) as usize) * (page.width as usize) + ((dst_x + px) as usize);
                match (&payload.color, &mut page.color) {
                    (EncodedColorData::Indexed16(slots), AtlasColorPlane::Indexed16(dst)) => {
                        dst[dst_i] = slots[src_i];
                    }
                    (EncodedColorData::DirectRgba8(pxs), AtlasColorPlane::DirectRgba8(dst)) => {
                        dst[dst_i] = pxs[src_i];
                    }
                    _ => {}
                }
                page.normal_mat_rgba[dst_i] = payload.normal_mat_rgba[src_i];
                page.height_u8[dst_i] = payload.height_u8[src_i];
            }
        }

        Ok(AtlasRect {
            page: page_idx as u16,
            x: dst_x,
            y: dst_y,
            width: payload.width,
            height: payload.height,
        })
    }

    pub fn total_vram_bytes(&self) -> u64 {
        self.pages.iter().map(AtlasPageData::vram_bytes).sum()
    }
}
