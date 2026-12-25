use std::collections::{BTreeMap, BTreeSet};

use crate::error::{EngineError, EngineResult, ErrorStage};
use serde::{Deserialize, Serialize};

pub const CHUNK_SIZE: usize = 16;
pub const CHUNK_CELLS: usize = CHUNK_SIZE * CHUNK_SIZE;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TileLayer {
    Ground,
    Decal,
    Body,
    Overhang,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TileTerrainRule {
    pub id: u16,
    pub name: String,
    /// Movement cost for A* pathfinding (100 = normal ground, 0 or !walkable = blocked).
    pub move_cost: u16,
    pub walkable: bool,
    pub blocks_sight: bool,
    pub water_depth: f32,
    pub default_elevation: f32,
}

impl TileTerrainRule {
    pub fn solid(id: u16, name: impl Into<String>, blocks_sight: bool) -> Self {
        Self {
            id,
            name: name.into(),
            move_cost: 0,
            walkable: false,
            blocks_sight,
            water_depth: 0.0,
            default_elevation: 0.0,
        }
    }

    pub fn ground(id: u16, name: impl Into<String>, move_cost: u16) -> Self {
        Self {
            id,
            name: name.into(),
            move_cost: move_cost.max(1),
            walkable: true,
            blocks_sight: false,
            water_depth: 0.0,
            default_elevation: 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TileChunk {
    pub ground: Vec<u16>,
    pub decal: Vec<u16>,
    pub body: Vec<u16>,
    pub overhang: Vec<u16>,
    /// Quantized ground elevation in tenths of a world unit (`z = elevation_dm as f32 * 0.1`).
    pub elevation_dm: Vec<i16>,
    /// Per-cell collision override bitmask (bit 0: blocked, bit 1: water, bit 2: blocks_sight).
    pub collision_flags: Vec<u8>,
}

impl Default for TileChunk {
    fn default() -> Self {
        Self {
            ground: vec![0; CHUNK_CELLS],
            decal: vec![0; CHUNK_CELLS],
            body: vec![0; CHUNK_CELLS],
            overhang: vec![0; CHUNK_CELLS],
            elevation_dm: vec![0; CHUNK_CELLS],
            collision_flags: vec![0; CHUNK_CELLS],
        }
    }
}

impl TileChunk {
    pub const FLAG_BLOCKED: u8 = 1 << 0;
    pub const FLAG_WATER: u8 = 1 << 1;
    pub const FLAG_BLOCKS_SIGHT: u8 = 1 << 2;

    #[inline]
    fn idx(lx: usize, ly: usize) -> usize {
        ly * CHUNK_SIZE + lx
    }

    pub fn layer_slice(&self, layer: TileLayer) -> &[u16] {
        match layer {
            TileLayer::Ground => &self.ground,
            TileLayer::Decal => &self.decal,
            TileLayer::Body => &self.body,
            TileLayer::Overhang => &self.overhang,
        }
    }

    pub fn layer_slice_mut(&mut self, layer: TileLayer) -> &mut [u16] {
        match layer {
            TileLayer::Ground => &mut self.ground,
            TileLayer::Decal => &mut self.decal,
            TileLayer::Body => &mut self.body,
            TileLayer::Overhang => &mut self.overhang,
        }
    }
}

/// Deterministic JSON-compatible serde helper for `BTreeMap<(i32, i32), V>` using `"x,y"` keys.
mod coord_map {
    use serde::de::{self, Deserializer, MapAccess, Visitor};
    use serde::ser::{SerializeMap, Serializer};
    use serde::{Deserialize, Serialize};
    use std::collections::BTreeMap;
    use std::fmt;
    use std::marker::PhantomData;

    pub fn serialize<S, V>(map: &BTreeMap<(i32, i32), V>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
        V: Serialize,
    {
        let mut state = serializer.serialize_map(Some(map.len()))?;
        for ((x, y), value) in map {
            state.serialize_entry(&format!("{x},{y}"), value)?;
        }
        state.end()
    }

    pub fn deserialize<'de, D, V>(deserializer: D) -> Result<BTreeMap<(i32, i32), V>, D::Error>
    where
        D: Deserializer<'de>,
        V: Deserialize<'de>,
    {
        struct CoordMapVisitor<V>(PhantomData<V>);

        impl<'de, V: Deserialize<'de>> Visitor<'de> for CoordMapVisitor<V> {
            type Value = BTreeMap<(i32, i32), V>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a map with \"x,y\" integer coordinate keys")
            }

            fn visit_map<A>(self, mut access: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut out = BTreeMap::new();
                while let Some((key, value)) = access.next_entry::<String, V>()? {
                    let (xs, ys) = key.split_once(',').ok_or_else(|| {
                        de::Error::custom(format!("invalid coord key '{key}', expected 'x,y'"))
                    })?;
                    let x: i32 = xs
                        .parse()
                        .map_err(|_| de::Error::custom(format!("invalid x coord in '{key}'")))?;
                    let y: i32 = ys
                        .parse()
                        .map_err(|_| de::Error::custom(format!("invalid y coord in '{key}'")))?;
                    out.insert((x, y), value);
                }
                Ok(out)
            }
        }

        deserializer.deserialize_map(CoordMapVisitor(PhantomData))
    }
}

/// Runtime mutable tile deltas (destructibles, doors, ground wetness) hashed by `SimWorld`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TileRuntimeDelta {
    #[serde(with = "coord_map")]
    pub blocked_overrides: BTreeMap<(i32, i32), bool>,
    #[serde(with = "coord_map")]
    pub wetness_u8: BTreeMap<(i32, i32), u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MultiLayerTileMap {
    pub width: u32,
    pub height: u32,
    pub tile_world_size: f32,
    pub tileset_key: String,
    pub terrain_rules: BTreeMap<u16, TileTerrainRule>,
    #[serde(with = "coord_map")]
    pub chunks: BTreeMap<(i32, i32), TileChunk>,
}

impl Default for MultiLayerTileMap {
    fn default() -> Self {
        Self::new(32, 32, 1.0, "default_tileset")
    }
}

impl MultiLayerTileMap {
    pub fn new(width: u32, height: u32, tile_world_size: f32, tileset_key: impl Into<String>) -> Self {
        let mut terrain_rules = BTreeMap::new();
        terrain_rules.insert(0, TileTerrainRule::solid(0, "void", false));
        terrain_rules.insert(1, TileTerrainRule::ground(1, "cobble", 100));
        terrain_rules.insert(2, TileTerrainRule::ground(2, "mud", 160));
        terrain_rules.insert(3, TileTerrainRule::solid(3, "wall", true));
        Self {
            width,
            height,
            tile_world_size: tile_world_size.max(0.1),
            tileset_key: tileset_key.into(),
            terrain_rules,
            chunks: BTreeMap::new(),
        }
    }

    #[inline]
    pub fn in_bounds(&self, tx: i32, ty: i32) -> bool {
        tx >= 0 && ty >= 0 && (tx as u32) < self.width && (ty as u32) < self.height
    }

    /// Validates tilemap invariants after deserialization to prevent out-of-bounds chunk access.
    pub fn validate(&self) -> EngineResult<()> {
        if !self.tile_world_size.is_finite() || self.tile_world_size <= 0.0 {
            return Err(EngineError::Validation {
                stage: ErrorStage::Schema,
                message: format!(
                    "tilemap.tile_world_size must be finite and > 0, got {}",
                    self.tile_world_size
                ),
            });
        }
        for (&(cx, cy), chunk) in &self.chunks {
            let lens = [
                ("ground", chunk.ground.len()),
                ("decal", chunk.decal.len()),
                ("body", chunk.body.len()),
                ("overhang", chunk.overhang.len()),
                ("elevation_dm", chunk.elevation_dm.len()),
                ("collision_flags", chunk.collision_flags.len()),
            ];
            for (name, len) in lens {
                if len != CHUNK_CELLS {
                    return Err(EngineError::Validation {
                        stage: ErrorStage::Schema,
                        message: format!(
                            "tilemap chunk ({cx},{cy}) layer '{name}' has {len} cells, expected {CHUNK_CELLS}"
                        ),
                    });
                }
            }
        }
        Ok(())
    }

    #[inline]
    fn split_coords(tx: i32, ty: i32) -> ((i32, i32), usize, usize) {
        let cs = CHUNK_SIZE as i32;
        let cx = tx.div_euclid(cs);
        let cy = ty.div_euclid(cs);
        let lx = tx.rem_euclid(cs) as usize;
        let ly = ty.rem_euclid(cs) as usize;
        ((cx, cy), lx, ly)
    }

    pub fn set_tile(&mut self, layer: TileLayer, tx: i32, ty: i32, tile_id: u16) {
        if !self.in_bounds(tx, ty) {
            return;
        }
        let (chunk_key, lx, ly) = Self::split_coords(tx, ty);
        let chunk = self.chunks.entry(chunk_key).or_default();
        chunk.layer_slice_mut(layer)[TileChunk::idx(lx, ly)] = tile_id;
    }

    pub fn get_tile(&self, layer: TileLayer, tx: i32, ty: i32) -> u16 {
        if !self.in_bounds(tx, ty) {
            return 0;
        }
        let (chunk_key, lx, ly) = Self::split_coords(tx, ty);
        let Some(chunk) = self.chunks.get(&chunk_key) else {
            return 0;
        };
        chunk.layer_slice(layer)[TileChunk::idx(lx, ly)]
    }

    pub fn set_elevation(&mut self, tx: i32, ty: i32, z: f32) {
        if !self.in_bounds(tx, ty) {
            return;
        }
        let (chunk_key, lx, ly) = Self::split_coords(tx, ty);
        let chunk = self.chunks.entry(chunk_key).or_default();
        chunk.elevation_dm[TileChunk::idx(lx, ly)] = (z * 10.0).round() as i16;
    }

    pub fn get_elevation(&self, tx: i32, ty: i32) -> f32 {
        if !self.in_bounds(tx, ty) {
            return 0.0;
        }
        let (chunk_key, lx, ly) = Self::split_coords(tx, ty);
        let Some(chunk) = self.chunks.get(&chunk_key) else {
            return 0.0;
        };
        chunk.elevation_dm[TileChunk::idx(lx, ly)] as f32 * 0.1
    }

    pub fn set_collision_flags(&mut self, tx: i32, ty: i32, flags: u8) {
        if !self.in_bounds(tx, ty) {
            return;
        }
        let (chunk_key, lx, ly) = Self::split_coords(tx, ty);
        let chunk = self.chunks.entry(chunk_key).or_default();
        chunk.collision_flags[TileChunk::idx(lx, ly)] = flags;
    }

    pub fn get_collision_flags(&self, tx: i32, ty: i32) -> u8 {
        if !self.in_bounds(tx, ty) {
            return TileChunk::FLAG_BLOCKED;
        }
        let (chunk_key, lx, ly) = Self::split_coords(tx, ty);
        let Some(chunk) = self.chunks.get(&chunk_key) else {
            return 0;
        };
        chunk.collision_flags[TileChunk::idx(lx, ly)]
    }

    /// Returns movement cost (`Some(cost >= 1)`) if walkable, or `None` if blocked.
    pub fn move_cost(
        &self,
        tx: i32,
        ty: i32,
        delta: Option<&TileRuntimeDelta>,
        dynamic_obstacles: Option<&BTreeSet<(i32, i32)>>,
    ) -> Option<u16> {
        if !self.in_bounds(tx, ty) {
            return None;
        }
        if dynamic_obstacles.is_some_and(|set| set.contains(&(tx, ty))) {
            return None;
        }
        let force_unblocked = if let Some(d) = delta {
            match d.blocked_overrides.get(&(tx, ty)) {
                Some(&true) => return None,
                Some(&false) => true,
                None => false,
            }
        } else {
            false
        };
        if !force_unblocked {
            let flags = self.get_collision_flags(tx, ty);
            if (flags & TileChunk::FLAG_BLOCKED) != 0 {
                return None;
            }
            let body_id = self.get_tile(TileLayer::Body, tx, ty);
            if body_id != 0 {
                let rule = self.terrain_rules.get(&body_id)?;
                if !rule.walkable {
                    return None;
                }
            }
        }
        let ground_id = self.get_tile(TileLayer::Ground, tx, ty);
        let rule = self.terrain_rules.get(&ground_id)?;
        if !rule.walkable || rule.move_cost == 0 {
            return None;
        }
        Some(rule.move_cost)
    }

    pub fn blocks_sight(&self, tx: i32, ty: i32) -> bool {
        if !self.in_bounds(tx, ty) {
            return true;
        }
        if (self.get_collision_flags(tx, ty) & TileChunk::FLAG_BLOCKS_SIGHT) != 0 {
            return true;
        }
        let body_id = self.get_tile(TileLayer::Body, tx, ty);
        if body_id != 0 {
            if let Some(rule) = self.terrain_rules.get(&body_id) {
                return rule.blocks_sight;
            }
            return true;
        }
        false
    }

    /// Computes a 4-neighbor cardinal Auto-Tile bitmask (`bit0=N, bit1=E, bit2=S, bit3=W`).
    pub fn auto_tile_mask4(&self, layer: TileLayer, tx: i32, ty: i32) -> u8 {
        let center = self.get_tile(layer, tx, ty);
        if center == 0 {
            return 0;
        }
        let mut mask = 0u8;
        if self.get_tile(layer, tx, ty - 1) == center {
            mask |= 1 << 0;
        }
        if self.get_tile(layer, tx + 1, ty) == center {
            mask |= 1 << 1;
        }
        if self.get_tile(layer, tx, ty + 1) == center {
            mask |= 1 << 2;
        }
        if self.get_tile(layer, tx - 1, ty) == center {
            mask |= 1 << 3;
        }
        mask
    }

    pub fn world_to_tile(&self, wx: f32, wy: f32) -> (i32, i32) {
        (
            (wx / self.tile_world_size).floor() as i32,
            (wy / self.tile_world_size).floor() as i32,
        )
    }

    pub fn tile_center_world(&self, tx: i32, ty: i32) -> [f32; 2] {
        [
            (tx as f32 + 0.5) * self.tile_world_size,
            (ty as f32 + 0.5) * self.tile_world_size,
        ]
    }
}
