use std::collections::BTreeMap;

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use slotmap::{new_key_type, SlotMap};

use crate::anim::AnimAssetSet;
use crate::error::{EngineError, EngineResult};
use crate::style::{oklab_distance_sq, srgb_to_oklab};

pub const BAKED_RELIEF_VERSION: u32 = 1;
pub const MAX_SWATCH_SLOTS: usize = 65_535;
pub const MAX_ATLAS_PAGE_SIZE: u32 = 4096;

new_key_type! {
    pub struct AssetId;
    pub struct TileSetId;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceEncoding {
    Indexed16,
    DirectRgba8,
}

#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum SemanticGroup {
    #[default]
    Default = 0,
    Wood = 1,
    Stone = 2,
    Metal = 3,
    Foliage = 4,
    WaterShore = 5,
    Cloth = 6,
    Skin = 7,
    ArmorAlly = 8,
    ArmorEnemy = 9,
    EmissiveAccent = 10,
    Custom = 11,
}

impl SemanticGroup {
    pub fn from_u8(val: u8) -> Self {
        match val {
            1 => Self::Wood,
            2 => Self::Stone,
            3 => Self::Metal,
            4 => Self::Foliage,
            5 => Self::WaterShore,
            6 => Self::Cloth,
            7 => Self::Skin,
            8 => Self::ArmorAlly,
            9 => Self::ArmorEnemy,
            10 => Self::EmissiveAccent,
            11 => Self::Custom,
            _ => Self::Default,
        }
    }
}

/// Fixed 16-byte GPU-aligned Swatch entry for the shared `SceneSwatchTable` StorageBuffer.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Pod, Zeroable, Serialize, Deserialize)]
pub struct SwatchEntry {
    pub albedo_rgba8: [u8; 4],
    pub roughness: u8,
    pub metallic: u8,
    pub emissive_boost: u8,
    pub semantic_group: u8,
    pub specular_tint: [u8; 4],
    pub flags: u32,
}

impl SwatchEntry {
    pub const FLAG_WIND_SWAY: u32 = 1 << 0;
    pub const FLAG_WATER_SURFACE: u32 = 1 << 1;
    pub const FLAG_EMISSIVE_BLOOM: u32 = 1 << 2;
    pub const FLAG_POSTERIZE_SHADING: u32 = 1 << 3;

    pub fn matte(rgb: [u8; 3], group: SemanticGroup) -> Self {
        Self {
            albedo_rgba8: [rgb[0], rgb[1], rgb[2], 255],
            roughness: 215,
            metallic: 0,
            emissive_boost: 0,
            semantic_group: group as u8,
            specular_tint: [255, 255, 255, 255],
            flags: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GroupTintOverride {
    pub tint_rgb: [f32; 3],
    pub brightness: f32,
}

impl Default for GroupTintOverride {
    fn default() -> Self {
        Self {
            tint_rgb: [1.0, 1.0, 1.0],
            brightness: 1.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SceneSwatchTable {
    pub entries: Vec<SwatchEntry>,
    pub group_overrides: BTreeMap<SemanticGroup, GroupTintOverride>,
    pub arena_dirty_start: usize,
}

impl Default for SceneSwatchTable {
    fn default() -> Self {
        Self::new()
    }
}

impl SceneSwatchTable {
    pub fn new() -> Self {
        // Slot 0 is always reserved for transparent / empty sentinel.
        Self {
            entries: vec![SwatchEntry {
                albedo_rgba8: [0, 0, 0, 0],
                roughness: 255,
                metallic: 0,
                emissive_boost: 0,
                semantic_group: SemanticGroup::Default as u8,
                specular_tint: [0, 0, 0, 0],
                flags: 0,
            }],
            group_overrides: BTreeMap::new(),
            arena_dirty_start: 1,
        }
    }

    /// Returns the un-uploaded Arena dirty slot range `[start, end)`.
    pub fn dirty_range(&self) -> std::ops::Range<usize> {
        self.arena_dirty_start.min(self.entries.len())..self.entries.len()
    }

    /// Marks all currently allocated Arena slots as uploaded to GPU.
    pub fn mark_uploaded(&mut self) {
        self.arena_dirty_start = self.entries.len();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.len() <= 1
    }

    pub fn remaining_capacity(&self) -> usize {
        MAX_SWATCH_SLOTS.saturating_sub(self.entries.len())
    }

    /// Dev-mode append-only Arena allocation with optional OKLab tolerance deduplication.
    pub fn alloc_or_find(
        &mut self,
        entry: SwatchEntry,
        oklab_tolerance: f32,
    ) -> EngineResult<u16> {
        if entry.albedo_rgba8[3] == 0 {
            return Ok(0);
        }
        let tol_sq = oklab_tolerance.max(0.0) * oklab_tolerance.max(0.0);
        let target_lab = srgb_to_oklab([
            entry.albedo_rgba8[0],
            entry.albedo_rgba8[1],
            entry.albedo_rgba8[2],
        ]);

        for (idx, existing) in self.entries.iter().enumerate().skip(1) {
            if existing.semantic_group == entry.semantic_group
                && existing.roughness == entry.roughness
                && existing.metallic == entry.metallic
                && existing.emissive_boost == entry.emissive_boost
                && existing.specular_tint == entry.specular_tint
                && existing.flags == entry.flags
            {
                if existing.albedo_rgba8 == entry.albedo_rgba8 {
                    return Ok(idx as u16);
                }
                if tol_sq > 0.0 && existing.albedo_rgba8[3] == entry.albedo_rgba8[3] {
                    let lab = srgb_to_oklab([
                        existing.albedo_rgba8[0],
                        existing.albedo_rgba8[1],
                        existing.albedo_rgba8[2],
                    ]);
                    if oklab_distance_sq(lab, target_lab) <= tol_sq {
                        return Ok(idx as u16);
                    }
                }
            }
        }

        if self.entries.len() >= MAX_SWATCH_SLOTS {
            return Err(EngineError::SwatchPoolOverflow {
                requested: self.entries.len() + 1,
                max_slots: MAX_SWATCH_SLOTS,
            });
        }
        let slot = self.entries.len() as u16;
        self.entries.push(entry);
        Ok(slot)
    }

    pub fn set_group_override(&mut self, group: SemanticGroup, tint: GroupTintOverride) {
        self.group_overrides.insert(group, tint);
    }

    pub fn resolve_rgba(&self, slot: u16) -> [u8; 4] {
        let Some(entry) = self.entries.get(slot as usize) else {
            return [0, 0, 0, 0];
        };
        let group = SemanticGroup::from_u8(entry.semantic_group);
        let Some(ovr) = self.group_overrides.get(&group) else {
            return entry.albedo_rgba8;
        };
        let scale = |ch: u8, mul: f32| -> u8 {
            ((ch as f32) * mul * ovr.brightness).clamp(0.0, 255.0).round() as u8
        };
        [
            scale(entry.albedo_rgba8[0], ovr.tint_rgb[0]),
            scale(entry.albedo_rgba8[1], ovr.tint_rgb[1]),
            scale(entry.albedo_rgba8[2], ovr.tint_rgb[2]),
            entry.albedo_rgba8[3],
        ]
    }
}

/// Bit-packed 1-bit per pixel alpha mask for zero-stall CPU pixel-accurate ID picking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlphaMask {
    pub width: u32,
    pub height: u32,
    pub bits: Vec<u8>,
}

impl AlphaMask {
    pub fn from_alpha_fn<F>(width: u32, height: u32, mut is_solid: F) -> Self
    where
        F: FnMut(u32, u32) -> bool,
    {
        let total = (width as usize).saturating_mul(height as usize);
        let mut bits = vec![0u8; total.div_ceil(8)];
        for py in 0..height {
            for px in 0..width {
                if is_solid(px, py) {
                    let idx = (py as usize) * (width as usize) + (px as usize);
                    bits[idx / 8] |= 1u8 << (idx % 8);
                }
            }
        }
        Self {
            width,
            height,
            bits,
        }
    }

    pub fn is_opaque(&self, px: u32, py: u32) -> bool {
        if px >= self.width || py >= self.height {
            return false;
        }
        let idx = (py as usize) * (self.width as usize) + (px as usize);
        let byte = self.bits.get(idx / 8).copied().unwrap_or(0);
        (byte & (1u8 << (idx % 8))) != 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(tag = "shape", rename_all = "snake_case")]
pub enum Collider2D {
    Circle { radius: f32 },
    Aabb { half_extents: [f32; 2] },
    #[default]
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AtlasRect {
    pub page: u16,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubMesh25D {
    pub atlas_rect: AtlasRect,
    pub pivot_px: [f32; 2],
    pub height_scale: f32,
    pub alpha_mask: AlphaMask,
    /// Local relative height per pixel (0..=255) retained for exact CPU picking depth tie-breaks.
    pub height_u8: Vec<u8>,
}

impl SubMesh25D {
    pub fn sample_height_u8(&self, px: u32, py: u32) -> u8 {
        if px >= self.atlas_rect.width || py >= self.atlas_rect.height {
            return 0;
        }
        let idx = (py as usize) * (self.atlas_rect.width as usize) + (px as usize);
        self.height_u8.get(idx).copied().unwrap_or(0)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SocketDef {
    pub name: String,
    pub offset_px: [f32; 2],
    pub z_offset: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompiledAsset25D {
    pub key: String,
    pub encoding: SurfaceEncoding,
    pub body: SubMesh25D,
    pub canopy: Option<SubMesh25D>,
    pub collider: Collider2D,
    pub sockets: Vec<SocketDef>,
    pub content_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompiledTileSet {
    pub key: String,
    pub tile_width: u32,
    pub tile_height: u32,
    pub columns: u32,
    pub tile_count: u32,
    pub atlas_rect: AtlasRect,
    pub content_sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BakedReliefV1 {
    pub format_version: u32,
    pub baker_version: String,
    pub asset: CompiledAsset25D,
    pub local_swatches: Vec<SwatchEntry>,
}

#[derive(Debug, Clone, Default)]
pub struct AssetRegistry {
    pub assets: SlotMap<AssetId, CompiledAsset25D>,
    pub by_key: BTreeMap<String, AssetId>,
    pub tilesets: SlotMap<TileSetId, CompiledTileSet>,
    pub tilesets_by_key: BTreeMap<String, TileSetId>,
    pub anim_sets: BTreeMap<String, AnimAssetSet>,
    pub swatch_table: SceneSwatchTable,
    pub content_hashes: BTreeMap<AssetId, String>,
}

impl AssetRegistry {
    pub fn new() -> Self {
        Self {
            assets: SlotMap::with_key(),
            by_key: BTreeMap::new(),
            tilesets: SlotMap::with_key(),
            tilesets_by_key: BTreeMap::new(),
            anim_sets: BTreeMap::new(),
            swatch_table: SceneSwatchTable::new(),
            content_hashes: BTreeMap::new(),
        }
    }

    pub fn register_asset(&mut self, asset: CompiledAsset25D) -> AssetId {
        let key = asset.key.clone();
        let hash = asset.content_sha256.clone();
        if let Some(&existing_id) = self.by_key.get(&key) {
            self.assets[existing_id] = asset;
            self.content_hashes.insert(existing_id, hash);
            return existing_id;
        }
        let id = self.assets.insert(asset);
        self.by_key.insert(key, id);
        self.content_hashes.insert(id, hash);
        id
    }

    pub fn get_by_key(&self, key: &str) -> EngineResult<(AssetId, &CompiledAsset25D)> {
        let &id = self
            .by_key
            .get(key)
            .ok_or_else(|| EngineError::AssetNotFound {
                id: key.to_string(),
            })?;
        let asset = self
            .assets
            .get(id)
            .ok_or_else(|| EngineError::AssetNotFound {
                id: key.to_string(),
            })?;
        Ok((id, asset))
    }

    pub fn register_tileset(&mut self, tileset: CompiledTileSet) -> TileSetId {
        let key = tileset.key.clone();
        if let Some(&existing_id) = self.tilesets_by_key.get(&key) {
            self.tilesets[existing_id] = tileset;
            return existing_id;
        }
        let id = self.tilesets.insert(tileset);
        self.tilesets_by_key.insert(key, id);
        id
    }

    pub fn get_tileset_by_key(&self, key: &str) -> Option<&CompiledTileSet> {
        self.tilesets_by_key
            .get(key)
            .and_then(|&id| self.tilesets.get(id))
    }
}

/// Encodes a unit 3D surface normal into 2 bytes (`RG8`) using octahedral mapping.
pub fn encode_oct_normal_rg8(normal: Vec3) -> [u8; 2] {
    let n = if normal.length_squared() > 1e-8 {
        normal.normalize()
    } else {
        Vec3::Z
    };
    let inv_l1 = 1.0 / (n.x.abs() + n.y.abs() + n.z.abs()).max(1e-6);
    let mut ox = n.x * inv_l1;
    let mut oy = n.y * inv_l1;
    if n.z < 0.0 {
        let old_x = ox;
        let old_y = oy;
        ox = (1.0 - old_y.abs()) * if old_x >= 0.0 { 1.0 } else { -1.0 };
        oy = (1.0 - old_x.abs()) * if old_y >= 0.0 { 1.0 } else { -1.0 };
    }
    let u = ((ox * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8;
    let v = ((oy * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8;
    [u, v]
}

/// Decodes an octahedral `RG8` normal back to a unit 3D vector.
pub fn decode_oct_normal_rg8(rg: [u8; 2]) -> Vec3 {
    let mut ox = (rg[0] as f32 / 255.0) * 2.0 - 1.0;
    let mut oy = (rg[1] as f32 / 255.0) * 2.0 - 1.0;
    let oz = 1.0 - ox.abs() - oy.abs();
    if oz < 0.0 {
        let old_x = ox;
        let old_y = oy;
        ox = (1.0 - old_y.abs()) * if old_x >= 0.0 { 1.0 } else { -1.0 };
        oy = (1.0 - old_x.abs()) * if old_y >= 0.0 { 1.0 } else { -1.0 };
    }
    Vec3::new(ox, oy, oz).normalize_or_zero()
}
