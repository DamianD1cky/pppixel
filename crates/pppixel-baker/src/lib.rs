pub mod atlas;
pub mod gates;
pub mod pak;
pub mod swatch_pool;
pub mod tier0_png;
pub mod tier1_import;
pub mod tier2_blueprint;

use image::RgbaImage;
use pppixel_core::{
    sha256_hex, AlphaMask, AnimAssetSet, AtlasRect, Collider2D, CompiledAsset25D, EngineResult,
    SceneSwatchTable, SemanticGroup, SocketDef, SubMesh25D, SurfaceEncoding, SwatchEntry,
};

pub const BAKER_VERSION: &str = "0.5.0-v5";

#[derive(Debug, Clone)]
pub struct BakerConfig {
    pub encoding: SurfaceEncoding,
    pub oklab_tolerance: f32,
    pub alpha_threshold: u8,
    pub gate_thresholds: gates::GateThresholds,
    pub vram_budget_bytes: u64,
}

impl Default for BakerConfig {
    fn default() -> Self {
        Self {
            encoding: SurfaceEncoding::Indexed16,
            oklab_tolerance: 0.008,
            alpha_threshold: 128,
            gate_thresholds: gates::GateThresholds::default(),
            vram_budget_bytes: 512 * 1024 * 1024,
        }
    }
}

/// Canonical intermediate 2.5D surface produced by Tier 0, Tier 1, or Tier 2 before packing.
#[derive(Debug, Clone)]
pub struct RawSurface25D {
    pub width: u32,
    pub height: u32,
    pub albedo_rgba: Vec<[u8; 4]>,
    pub normal_rg: Vec<[u8; 2]>,
    pub mat_id: Vec<u8>,
    pub emissive_flags: Vec<u8>,
    pub height_u8: Vec<u8>,
    pub semantic_group: Vec<SemanticGroup>,
    pub pivot_px: [f32; 2],
    pub height_scale: f32,
}

impl RawSurface25D {
    pub fn pixel_count(&self) -> usize {
        (self.width as usize) * (self.height as usize)
    }

    pub fn to_rgba_image(&self) -> RgbaImage {
        let mut img = RgbaImage::new(self.width, self.height);
        for y in 0..self.height {
            for x in 0..self.width {
                let idx = (y as usize) * (self.width as usize) + (x as usize);
                img.put_pixel(x, y, image::Rgba(self.albedo_rgba[idx]));
            }
        }
        img
    }

    pub fn build_alpha_mask(&self, alpha_threshold: u8) -> AlphaMask {
        AlphaMask::from_alpha_fn(self.width, self.height, |px, py| {
            let idx = (py as usize) * (self.width as usize) + (px as usize);
            let a = self.albedo_rgba[idx][3];
            a > 0 && a >= alpha_threshold
        })
    }

    pub fn build_normal_mat_rgba(&self) -> Vec<[u8; 4]> {
        let n = self.pixel_count();
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            out.push([
                self.normal_rg[i][0],
                self.normal_rg[i][1],
                self.mat_id[i],
                self.emissive_flags[i],
            ]);
        }
        out
    }

    pub fn swatch_at(&self, idx: usize) -> SwatchEntry {
        let rgba = self.albedo_rgba[idx];
        if rgba[3] == 0 {
            return SwatchEntry {
                albedo_rgba8: [0, 0, 0, 0],
                roughness: 255,
                metallic: 0,
                emissive_boost: 0,
                semantic_group: SemanticGroup::Default as u8,
                specular_tint: [0, 0, 0, 0],
                flags: 0,
            };
        }
        let group = self.semantic_group[idx];
        let emissive_boost = self.emissive_flags[idx];
        let (roughness, metallic) = match group {
            SemanticGroup::Metal => (76, 220),
            SemanticGroup::WaterShore => (50, 0),
            SemanticGroup::Wood => (200, 0),
            SemanticGroup::Stone => (224, 0),
            SemanticGroup::Foliage => (184, 0),
            _ => (210, 0),
        };
        let mut flags = 0u32;
        if group == SemanticGroup::Foliage {
            flags |= SwatchEntry::FLAG_WIND_SWAY;
        }
        if emissive_boost > 0 {
            flags |= SwatchEntry::FLAG_EMISSIVE_BLOOM;
        }
        SwatchEntry {
            albedo_rgba8: rgba,
            roughness,
            metallic,
            emissive_boost,
            semantic_group: group as u8,
            specular_tint: [255, 255, 255, 255],
            flags,
        }
    }
}

#[derive(Debug, Clone)]
pub enum EncodedColorData {
    Indexed16(Vec<u16>),
    DirectRgba8(Vec<[u8; 4]>),
}

#[derive(Debug, Clone)]
pub struct BakedSubMeshPayload {
    pub width: u32,
    pub height: u32,
    pub color: EncodedColorData,
    pub normal_mat_rgba: Vec<[u8; 4]>,
    pub height_u8: Vec<u8>,
    pub alpha_mask: AlphaMask,
    pub pivot_px: [f32; 2],
    pub height_scale: f32,
}

#[derive(Debug, Clone)]
pub struct BakedAssetOutput {
    pub compiled: CompiledAsset25D,
    pub body_payload: BakedSubMeshPayload,
    pub canopy_payload: Option<BakedSubMeshPayload>,
    pub anim_set: Option<AnimAssetSet>,
    pub gate_report: gates::QualityGateReport,
}

/// Computes deterministic byte-identical SHA-256 hash of a baked asset from canonical surface
/// swatches (independent of mutable `SceneSwatchTable` slot indices) and asset metadata.
pub fn compute_baked_asset_sha256(input: &FinalizeAssetInput<'_>, cfg: &BakerConfig) -> String {
    let mut buf = Vec::with_capacity(4096);
    buf.extend_from_slice(BAKER_VERSION.as_bytes());
    buf.push(0);
    buf.extend_from_slice(input.key.as_bytes());
    buf.push(match cfg.encoding {
        SurfaceEncoding::Indexed16 => 1,
        SurfaceEncoding::DirectRgba8 => 2,
    });
    buf.push(cfg.alpha_threshold);
    hash_raw_surface(&mut buf, input.body_raw, cfg.alpha_threshold);
    if let Some(c) = input.canopy_raw {
        buf.push(1);
        hash_raw_surface(&mut buf, c, cfg.alpha_threshold);
    } else {
        buf.push(0);
    }
    if let Ok(meta) = serde_json::to_vec(&(&input.collider, &input.sockets, &input.anim_set)) {
        buf.extend_from_slice(&(meta.len() as u32).to_le_bytes());
        buf.extend_from_slice(&meta);
    }
    sha256_hex(&buf)
}

fn hash_raw_surface(buf: &mut Vec<u8>, p: &RawSurface25D, alpha_threshold: u8) {
    buf.extend_from_slice(&p.width.to_le_bytes());
    buf.extend_from_slice(&p.height.to_le_bytes());
    buf.extend_from_slice(&p.pivot_px[0].to_bits().to_le_bytes());
    buf.extend_from_slice(&p.pivot_px[1].to_bits().to_le_bytes());
    buf.extend_from_slice(&p.height_scale.to_bits().to_le_bytes());
    for i in 0..p.pixel_count() {
        if p.albedo_rgba[i][3] == 0 || p.albedo_rgba[i][3] < alpha_threshold {
            buf.push(0);
        } else {
            buf.push(1);
            let sw = p.swatch_at(i);
            buf.extend_from_slice(&sw.albedo_rgba8);
            buf.push(sw.roughness);
            buf.push(sw.metallic);
            buf.push(sw.emissive_boost);
            buf.push(sw.semantic_group);
            buf.extend_from_slice(&sw.specular_tint);
            buf.extend_from_slice(&sw.flags.to_le_bytes());
        }
    }
    for nm in p.build_normal_mat_rgba() {
        buf.extend_from_slice(&nm);
    }
    buf.extend_from_slice(&p.height_u8);
}

/// Input bundle for finalizing a raw 2.5D asset into an atlas-packed `BakedAssetOutput`.
pub struct FinalizeAssetInput<'a> {
    pub key: String,
    pub raw_source_for_gates: Option<&'a RgbaImage>,
    pub body_raw: &'a RawSurface25D,
    pub canopy_raw: Option<&'a RawSurface25D>,
    pub collider: Collider2D,
    pub sockets: Vec<SocketDef>,
    pub anim_set: Option<AnimAssetSet>,
}

/// Encodes raw `body` (+ optional `canopy`) surfaces into a `BakedAssetOutput`,
/// checking quality gates and registering swatches into `swatch_table` (dev Arena mode).
pub fn finalize_raw_asset(
    input: FinalizeAssetInput<'_>,
    cfg: &BakerConfig,
    swatch_table: &mut SceneSwatchTable,
    atlas: &mut atlas::AtlasPageBuilder,
) -> EngineResult<BakedAssetOutput> {
    let content_sha256 = compute_baked_asset_sha256(&input, cfg);
    let FinalizeAssetInput {
        key,
        raw_source_for_gates,
        body_raw,
        canopy_raw,
        collider,
        sockets,
        anim_set,
    } = input;
    let gate_report = gates::evaluate_asset_gates(
        &key,
        raw_source_for_gates,
        body_raw,
        canopy_raw,
        cfg.alpha_threshold,
        &cfg.gate_thresholds,
    )?;

    let saved_swatch_len = swatch_table.entries.len();
    let saved_dirty_start = swatch_table.arena_dirty_start;
    let atlas_snap = atlas.snapshot();
    let mut written_rects: Vec<AtlasRect> = Vec::with_capacity(2);

    let commit_res: EngineResult<(
        BakedSubMeshPayload,
        Option<BakedSubMeshPayload>,
        AtlasRect,
        Option<AtlasRect>,
    )> = (|| {
        let body_payload = encode_submesh(body_raw, cfg, swatch_table)?;
        let canopy_payload = match canopy_raw {
            Some(c) => Some(encode_submesh(c, cfg, swatch_table)?),
            None => None,
        };

        let body_rect = atlas.pack_payload(&key, &body_payload)?;
        written_rects.push(body_rect);
        let canopy_rect = match &canopy_payload {
            Some(c) => {
                let r = atlas.pack_payload(&format!("{key}#canopy"), c)?;
                written_rects.push(r);
                Some(r)
            }
            None => None,
        };

        gates::check_vram_budget(&key, atlas.total_vram_bytes(), cfg.vram_budget_bytes)?;
        Ok((body_payload, canopy_payload, body_rect, canopy_rect))
    })();

    let (body_payload, canopy_payload, body_rect, canopy_rect) = match commit_res {
        Ok(committed) => committed,
        Err(err) => {
            swatch_table.entries.truncate(saved_swatch_len);
            swatch_table.arena_dirty_start = saved_dirty_start;
            atlas.rollback(atlas_snap, &written_rects);
            return Err(err);
        }
    };

    tracing::debug!(
        asset_key = %key,
        asset_hash = %content_sha256,
        vram_bytes = atlas.total_vram_bytes(),
        swatch_slots = swatch_table.len(),
        has_canopy = canopy_payload.is_some(),
        "baked 2.5D asset finalized"
    );

    let body_sub = SubMesh25D {
        atlas_rect: body_rect,
        pivot_px: body_payload.pivot_px,
        height_scale: body_payload.height_scale,
        alpha_mask: body_payload.alpha_mask.clone(),
        height_u8: body_payload.height_u8.clone(),
    };
    let canopy_sub = canopy_payload.as_ref().zip(canopy_rect).map(|(p, r)| SubMesh25D {
        atlas_rect: r,
        pivot_px: p.pivot_px,
        height_scale: p.height_scale,
        alpha_mask: p.alpha_mask.clone(),
        height_u8: p.height_u8.clone(),
    });

    let compiled = CompiledAsset25D {
        key,
        encoding: cfg.encoding,
        body: body_sub,
        canopy: canopy_sub,
        collider,
        sockets,
        content_sha256,
    };

    Ok(BakedAssetOutput {
        compiled,
        body_payload,
        canopy_payload,
        anim_set,
        gate_report,
    })
}

fn encode_submesh(
    raw: &RawSurface25D,
    cfg: &BakerConfig,
    swatch_table: &mut SceneSwatchTable,
) -> EngineResult<BakedSubMeshPayload> {
    let n = raw.pixel_count();
    let color = match cfg.encoding {
        SurfaceEncoding::Indexed16 => {
            let mut indices = Vec::with_capacity(n);
            for i in 0..n {
                if raw.albedo_rgba[i][3] == 0 || raw.albedo_rgba[i][3] < cfg.alpha_threshold {
                    indices.push(0);
                } else {
                    let slot = swatch_table.alloc_or_find(raw.swatch_at(i), cfg.oklab_tolerance)?;
                    indices.push(slot);
                }
            }
            EncodedColorData::Indexed16(indices)
        }
        SurfaceEncoding::DirectRgba8 => {
            let cleaned = raw
                .albedo_rgba
                .iter()
                .map(|&px| {
                    if px[3] == 0 || px[3] < cfg.alpha_threshold {
                        [0, 0, 0, 0]
                    } else {
                        [px[0], px[1], px[2], 255]
                    }
                })
                .collect();
            EncodedColorData::DirectRgba8(cleaned)
        }
    };

    Ok(BakedSubMeshPayload {
        width: raw.width,
        height: raw.height,
        color,
        normal_mat_rgba: raw.build_normal_mat_rgba(),
        height_u8: raw.height_u8.clone(),
        alpha_mask: raw.build_alpha_mask(cfg.alpha_threshold),
        pivot_px: raw.pivot_px,
        height_scale: raw.height_scale,
    })
}
