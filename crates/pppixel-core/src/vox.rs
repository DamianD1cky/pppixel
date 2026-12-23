use std::collections::{BTreeMap, HashMap, HashSet};
use serde::{Deserialize, Serialize};

use crate::project::sha256_hex;
use crate::style::{MaterialType, PaletteConfig};

pub const MAX_VOX_DIM: u16 = 256;
pub const MAX_VOX_NON_EMPTY: usize = 500_000;
pub const MAX_SCENE_TREE_DEPTH: usize = 32;
pub const DEFAULT_VRAM_BUDGET_BYTES: usize = 512 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoxelCell {
    pub x: u16,
    pub y: u16,
    pub z: u16,
    pub color: [u8; 4],
    #[serde(default)]
    pub ramp_id: u8,
    #[serde(default)]
    pub material: MaterialType,
    #[serde(default)]
    pub emissive: u8,
    #[serde(default)]
    pub part_id: u16,
}

impl VoxelCell {
    pub fn new(x: u16, y: u16, z: u16, color: [u8; 4]) -> Self {
        Self {
            x,
            y,
            z,
            color,
            ramp_id: 0,
            material: MaterialType::Matte,
            emissive: 0,
            part_id: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoxelModel {
    pub id: u32,
    pub name: String,
    /// PPPixel Y-up dimensions: [width_x, height_y, depth_z], each in 1..=256.
    pub size: [u16; 3],
    pub voxels: Vec<VoxelCell>,
    /// Local pivot in voxel units; defaults to bottom center (cx, min_y, cz).
    #[serde(default)]
    pub pivot: [f32; 3],
    #[serde(default)]
    pub content_hash: String,
}

impl VoxelModel {
    pub fn bottom_center_pivot(size: [u16; 3]) -> [f32; 3] {
        [size[0] as f32 * 0.5, 0.0, size[2] as f32 * 0.5]
    }

    pub fn new_empty(id: u32, name: impl Into<String>, sx: u16, sy: u16, sz: u16) -> Self {
        let size = [
            sx.clamp(1, MAX_VOX_DIM),
            sy.clamp(1, MAX_VOX_DIM),
            sz.clamp(1, MAX_VOX_DIM),
        ];
        let mut model = Self {
            id,
            name: name.into(),
            size,
            voxels: Vec::new(),
            pivot: Self::bottom_center_pivot(size),
            content_hash: String::new(),
        };
        model.recompute_content_hash();
        model
    }

    pub fn set_voxel(&mut self, x: u16, y: u16, z: u16, color: [u8; 4]) {
        self.set_voxel_with_material(x, y, z, color, MaterialType::Matte, 0);
    }

    pub fn set_voxel_with_material(
        &mut self,
        x: u16,
        y: u16,
        z: u16,
        color: [u8; 4],
        material: MaterialType,
        emissive: u8,
    ) {
        if x >= self.size[0] || y >= self.size[1] || z >= self.size[2] {
            return;
        }
        let emissive_val = if material == MaterialType::Emissive {
            emissive.max(128)
        } else {
            emissive
        };
        if let Some(idx) = self.voxels.iter().position(|v| v.x == x && v.y == y && v.z == z) {
            if color[3] == 0 {
                self.voxels.swap_remove(idx);
            } else {
                self.voxels[idx].color = color;
                self.voxels[idx].material = material;
                self.voxels[idx].emissive = emissive_val;
            }
        } else if color[3] > 0 {
            self.voxels.push(VoxelCell {
                x,
                y,
                z,
                color,
                ramp_id: 0,
                material,
                emissive: emissive_val,
                part_id: 0,
            });
        }
    }

    pub fn get_voxel(&self, x: u16, y: u16, z: u16) -> Option<[u8; 4]> {
        self.voxels
            .iter()
            .find(|v| v.x == x && v.y == y && v.z == z)
            .map(|v| v.color)
    }

    pub fn get_voxel_cell(&self, x: u16, y: u16, z: u16) -> Option<VoxelCell> {
        self.voxels
            .iter()
            .find(|v| v.x == x && v.y == y && v.z == z)
            .copied()
    }

    pub fn bind_to_palette(&mut self, palette: &PaletteConfig) {
        for cell in &mut self.voxels {
            let rgb = [cell.color[0], cell.color[1], cell.color[2]];
            if let Some(ramp_id) = palette.quantize_to_ramp(rgb, Some(cell.material)) {
                cell.ramp_id = ramp_id;
            }
        }
        self.recompute_content_hash();
    }

    pub fn recompute_content_hash(&mut self) -> &str {
        let mut sorted: Vec<(u16, u16, u16, [u8; 4], u8, u8, u8, u16)> = self
            .voxels
            .iter()
            .map(|v| {
                (
                    v.x,
                    v.y,
                    v.z,
                    v.color,
                    v.ramp_id,
                    v.material.as_u8(),
                    v.emissive,
                    v.part_id,
                )
            })
            .collect();
        sorted.sort_unstable_by_key(|item| (item.0, item.1, item.2));

        let mut buf = Vec::with_capacity(6 + sorted.len() * 15);
        for dim in self.size {
            buf.extend_from_slice(&dim.to_le_bytes());
        }
        for (x, y, z, col, ramp_id, mat, em, part_id) in sorted {
            buf.extend_from_slice(&x.to_le_bytes());
            buf.extend_from_slice(&y.to_le_bytes());
            buf.extend_from_slice(&z.to_le_bytes());
            buf.extend_from_slice(&col);
            buf.push(ramp_id);
            buf.push(mat);
            buf.push(em);
            buf.extend_from_slice(&part_id.to_le_bytes());
        }
        self.content_hash = format!("sha256:{}", sha256_hex(&buf));
        &self.content_hash
    }

    pub fn estimated_memory_bytes(&self) -> usize {
        std::mem::size_of::<Self>() + self.voxels.len() * std::mem::size_of::<VoxelCell>()
    }

    /// Built-in sample editable 3D voxel model: Golden Treasure Chest (12x10x10 Y-up)
    pub fn sample_chest(id: u32) -> Self {
        let mut m = Self::new_empty(id, "Chest.vox", 12, 10, 10);
        let wood = [148, 92, 46, 255];
        let wood_dark = [104, 62, 30, 255];
        let gold = [244, 201, 107, 255];
        let clasp = [255, 238, 168, 255];
        for y in 0..8u16 {
            for z in 1..9u16 {
                for x in 1..11u16 {
                    let is_shell = x == 1 || x == 10 || z == 1 || z == 8 || y == 0 || y == 7;
                    if !is_shell {
                        continue;
                    }
                    let is_trim = x == 1 || x == 10 || y == 4 || (y == 7 && (z == 1 || z == 8));
                    let is_lock = z == 8 && (x == 5 || x == 6) && (y == 3 || y == 4 || y == 5);
                    let (col, mat) = if is_lock {
                        (clasp, MaterialType::Metal)
                    } else if is_trim {
                        (gold, MaterialType::Metal)
                    } else if (x + y) % 2 == 0 {
                        (wood, MaterialType::Matte)
                    } else {
                        (wood_dark, MaterialType::Matte)
                    };
                    m.set_voxel_with_material(x, y, z, col, mat, 0);
                }
            }
        }
        for z in 2..8u16 {
            for x in 2..10u16 {
                let (col, mat) = if x == 2 || x == 9 {
                    (gold, MaterialType::Metal)
                } else {
                    (wood, MaterialType::Matte)
                };
                m.set_voxel_with_material(x, 8, z, col, mat, 0);
            }
        }
        m.recompute_content_hash();
        m
    }

    /// Built-in sample editable 3D voxel model: Mini Cutter Ship (14x14x10 Y-up)
    pub fn sample_cutter(id: u32) -> Self {
        let mut m = Self::new_empty(id, "Cutter.vox", 14, 14, 10);
        let hull = [126, 76, 44, 255];
        let trim = [235, 190, 96, 255];
        let deck = [176, 134, 88, 255];
        let mast = [88, 54, 30, 255];
        let sail = [244, 236, 218, 255];
        let flag = [226, 86, 74, 255];
        for y in 0..4u16 {
            let half_w = if y == 0 { 2i32 } else { 3i32 };
            for x in 1..13u16 {
                let bow_taper = if x >= 10 {
                    (x - 9) as i32
                } else if x <= 2 {
                    (3 - x) as i32
                } else {
                    0
                };
                let span = (half_w - bow_taper).max(0);
                for dz in -span..=span {
                    let z = (5 + dz) as u16;
                    let is_edge = dz.abs() == span || x == 1 || x == 12;
                    let col = if y == 3 && is_edge {
                        trim
                    } else if y == 2 && !is_edge {
                        deck
                    } else if y < 3 || is_edge {
                        hull
                    } else {
                        continue;
                    };
                    m.set_voxel(x, y, z, col);
                }
            }
        }
        for y in 3..13u16 {
            m.set_voxel(7, y, 5, mast);
        }
        for y in 5..11u16 {
            for z in 2..9u16 {
                let curve = if z == 2 || z == 8 { 8 } else { 9 };
                m.set_voxel(curve, y, z, sail);
            }
        }
        m.set_voxel(6, 12, 5, flag);
        m.set_voxel(5, 12, 5, flag);
        m.recompute_content_hash();
        m
    }

    /// Parses a full MagicaVoxel `.vox` binary file (`PACK`, `SIZE`, `XYZI`, `RGBA`, `MATL`,
    /// `nTRN`, `nGRP`, `nSHP`) with strict quotas (`<= 256^3`, `<= 500_000` voxels, depth `<= 32`,
    /// DAG cycle detection) and deterministic MagicaVoxel Z-up -> PPPixel Y-up mapping.
    pub fn from_vox_bytes(id: u32, name: impl Into<String>, bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < 20 || &bytes[0..4] != b"VOX " {
            return Err("Invalid MagicaVoxel .vox header (missing 'VOX ')".to_string());
        }
        let mut cursor = 8usize;
        if bytes.get(cursor..cursor + 4) != Some(b"MAIN") {
            return Err("Invalid MagicaVoxel .vox file (missing MAIN chunk)".to_string());
        }
        let main_content = read_u32(bytes, cursor + 4)
            .ok_or_else(|| "Truncated MAIN chunk header".to_string())? as usize;
        let main_children = read_u32(bytes, cursor + 8)
            .ok_or_else(|| "Truncated MAIN chunk children size".to_string())? as usize;
        cursor += 12;
        let children_start = cursor
            .checked_add(main_content)
            .ok_or_else(|| "MAIN content offset overflow".to_string())?;
        let children_end = children_start
            .checked_add(main_children)
            .unwrap_or(bytes.len())
            .min(bytes.len());
        cursor = children_start;

        let mut raw_models: Vec<RawVoxModel> = Vec::new();
        let mut pending_size: Option<[u16; 3]> = None;
        let mut palette = default_magicavoxel_palette();
        let mut materials = [VoxMaterialProps::default(); 256];
        let mut scene_nodes: BTreeMap<i32, VoxSceneNode> = BTreeMap::new();
        let mut total_raw_voxels = 0usize;

        while cursor + 12 <= children_end {
            let tag = &bytes[cursor..cursor + 4];
            let content_size = read_u32(bytes, cursor + 4).unwrap_or(0) as usize;
            let children_size = read_u32(bytes, cursor + 8).unwrap_or(0) as usize;
            cursor += 12;
            let content_end = cursor
                .checked_add(content_size)
                .ok_or_else(|| "Chunk content size overflow".to_string())?;
            if content_end > bytes.len() {
                return Err(format!(
                    "Truncated .vox chunk '{}' (needed {} bytes, have {})",
                    String::from_utf8_lossy(tag),
                    content_size,
                    bytes.len().saturating_sub(cursor)
                ));
            }
            let content = &bytes[cursor..content_end];

            match tag {
                b"PACK" => {}
                b"SIZE" => {
                    if content.len() < 12 {
                        return Err("Truncated SIZE chunk".to_string());
                    }
                    let sx = read_u32(content, 0).unwrap_or(0);
                    let sy = read_u32(content, 4).unwrap_or(0);
                    let sz = read_u32(content, 8).unwrap_or(0);
                    if sx == 0
                        || sy == 0
                        || sz == 0
                        || sx > MAX_VOX_DIM as u32
                        || sy > MAX_VOX_DIM as u32
                        || sz > MAX_VOX_DIM as u32
                    {
                        return Err(format!(
                            "SIZE dimensions [{sx}, {sy}, {sz}] violate quota 1..={MAX_VOX_DIM}"
                        ));
                    }
                    pending_size = Some([sx as u16, sy as u16, sz as u16]);
                }
                b"XYZI" => {
                    if content.len() < 4 {
                        return Err("Truncated XYZI chunk".to_string());
                    }
                    let size = pending_size
                        .take()
                        .ok_or_else(|| "XYZI chunk appeared without preceding SIZE".to_string())?;
                    let count = read_u32(content, 0).unwrap_or(0) as usize;
                    let needed = count
                        .checked_mul(4)
                        .and_then(|v| v.checked_add(4))
                        .ok_or_else(|| "XYZI voxel count overflow".to_string())?;
                    if needed > content.len() {
                        return Err(format!(
                            "XYZI claims {count} voxels ({needed}B) but chunk is only {}B",
                            content.len()
                        ));
                    }
                    total_raw_voxels = total_raw_voxels.saturating_add(count);
                    if total_raw_voxels > MAX_VOX_NON_EMPTY {
                        return Err(format!(
                            "Voxel count {total_raw_voxels} exceeds quota {MAX_VOX_NON_EMPTY}"
                        ));
                    }
                    let mut voxels = Vec::with_capacity(count);
                    for idx in 0..count {
                        let base = 4 + idx * 4;
                        let vx = content[base] as u16;
                        let vy = content[base + 1] as u16;
                        let vz = content[base + 2] as u16;
                        let ci = content[base + 3];
                        if vx < size[0] && vy < size[1] && vz < size[2] && ci != 0 {
                            voxels.push((vx, vy, vz, ci));
                        }
                    }
                    raw_models.push(RawVoxModel { size, voxels });
                }
                b"RGBA" => {
                    if content.len() < 1024 {
                        return Err("Truncated RGBA palette chunk".to_string());
                    }
                    for idx in 0..255usize {
                        let base = idx * 4;
                        palette[idx + 1] = [
                            content[base],
                            content[base + 1],
                            content[base + 2],
                            content[base + 3].max(1),
                        ];
                    }
                }
                b"MATL" => {
                    let (mat_id, props) = parse_matl_chunk(content)?;
                    if (1..=255).contains(&mat_id) {
                        materials[mat_id as usize] = props;
                    }
                }
                b"nTRN" => {
                    let (node_id, trn) = parse_ntrn_chunk(content)?;
                    scene_nodes.insert(node_id, VoxSceneNode::Transform(trn));
                }
                b"nGRP" => {
                    let (node_id, grp) = parse_ngrp_chunk(content)?;
                    scene_nodes.insert(node_id, VoxSceneNode::Group(grp));
                }
                b"nSHP" => {
                    let (node_id, shp) = parse_nshp_chunk(content)?;
                    scene_nodes.insert(node_id, VoxSceneNode::Shape(shp));
                }
                _ => {}
            }

            cursor = content_end
                .checked_add(children_size)
                .ok_or_else(|| "Chunk children offset overflow".to_string())?;
        }

        if raw_models.is_empty() {
            return Err("No voxel models (XYZI) found in .vox file".to_string());
        }

        let mut model = if scene_nodes.is_empty() {
            build_single_model_y_up(id, name, &raw_models[0], &palette, &materials)?
        } else {
            build_scene_graph_model_y_up(
                id,
                name,
                &raw_models,
                &scene_nodes,
                &palette,
                &materials,
            )?
        };
        model.recompute_content_hash();
        Ok(model)
    }

    /// Exports to standard MagicaVoxel `.vox` binary bytes (converting Y-up back to MagicaVoxel Z-up
    /// and emitting `MATL` chunks for non-default materials, plus `nTRN`/`nGRP`/`nSHP` scene graph
    /// nodes when multiple `part_id` groups are present).
    pub fn to_vox_bytes(&self) -> Vec<u8> {
        let mut pal: Vec<([u8; 4], MaterialType, u8)> = Vec::new();
        let mut part_groups: BTreeMap<u16, Vec<[u8; 4]>> = BTreeMap::new();

        let sz = self.size[2].max(1);
        for v in &self.voxels {
            if v.x >= MAX_VOX_DIM || v.y >= MAX_VOX_DIM || v.z >= MAX_VOX_DIM {
                continue;
            }
            let key = ([v.color[0], v.color[1], v.color[2], 255], v.material, v.emissive);
            let idx = if let Some(pos) = pal.iter().position(|entry| *entry == key) {
                (pos + 1) as u8
            } else if pal.len() < 255 {
                pal.push(key);
                pal.len() as u8
            } else {
                255u8
            };
            let vx = v.x as u8;
            let vy = sz.saturating_sub(1).saturating_sub(v.z) as u8;
            let vz = v.y as u8;
            part_groups
                .entry(v.part_id)
                .or_default()
                .push([vx, vy, vz, idx]);
        }

        let append_chunk = |dst: &mut Vec<u8>, tag: &[u8; 4], body: &[u8]| {
            dst.extend_from_slice(tag);
            dst.extend_from_slice(&(body.len() as u32).to_le_bytes());
            dst.extend_from_slice(&0u32.to_le_bytes());
            dst.extend_from_slice(body);
        };

        let mut size_body = Vec::with_capacity(12);
        size_body.extend_from_slice(&(self.size[0] as u32).to_le_bytes());
        size_body.extend_from_slice(&(self.size[2] as u32).to_le_bytes());
        size_body.extend_from_slice(&(self.size[1] as u32).to_le_bytes());

        let mut model_chunks = Vec::new();
        let mut scene_chunks = Vec::new();
        if part_groups.len() <= 1 {
            append_chunk(&mut model_chunks, b"SIZE", &size_body);
            let entries = part_groups.values().next().map(Vec::as_slice).unwrap_or(&[]);
            let mut xyzi_body = Vec::with_capacity(4 + entries.len() * 4);
            xyzi_body.extend_from_slice(&(entries.len() as u32).to_le_bytes());
            for e in entries {
                xyzi_body.extend_from_slice(e);
            }
            append_chunk(&mut model_chunks, b"XYZI", &xyzi_body);
        } else {
            let num_parts = part_groups.len();
            for entries in part_groups.values() {
                append_chunk(&mut model_chunks, b"SIZE", &size_body);
                let mut xyzi_body = Vec::with_capacity(4 + entries.len() * 4);
                xyzi_body.extend_from_slice(&(entries.len() as u32).to_le_bytes());
                for e in entries {
                    xyzi_body.extend_from_slice(e);
                }
                append_chunk(&mut model_chunks, b"XYZI", &xyzi_body);
            }

            // Root nTRN (node 0 -> child group 1)
            let mut root_trn = Vec::new();
            root_trn.extend_from_slice(&0i32.to_le_bytes());
            write_vox_dict(&mut root_trn, &[]);
            root_trn.extend_from_slice(&1i32.to_le_bytes());
            root_trn.extend_from_slice(&(-1i32).to_le_bytes());
            root_trn.extend_from_slice(&0i32.to_le_bytes());
            root_trn.extend_from_slice(&1i32.to_le_bytes());
            write_vox_dict(&mut root_trn, &[]);
            append_chunk(&mut scene_chunks, b"nTRN", &root_trn);

            // Group nGRP (node 1 -> per-part nTRN nodes 2, 4, 6, ...)
            let mut grp = Vec::new();
            grp.extend_from_slice(&1i32.to_le_bytes());
            write_vox_dict(&mut grp, &[]);
            grp.extend_from_slice(&(num_parts as i32).to_le_bytes());
            for idx in 0..num_parts {
                let trn_id = (2 + idx * 2) as i32;
                grp.extend_from_slice(&trn_id.to_le_bytes());
            }
            append_chunk(&mut scene_chunks, b"nGRP", &grp);

            for idx in 0..num_parts {
                let trn_id = (2 + idx * 2) as i32;
                let shp_id = trn_id + 1;

                let mut trn = Vec::new();
                trn.extend_from_slice(&trn_id.to_le_bytes());
                write_vox_dict(&mut trn, &[]);
                trn.extend_from_slice(&shp_id.to_le_bytes());
                trn.extend_from_slice(&(-1i32).to_le_bytes());
                trn.extend_from_slice(&0i32.to_le_bytes());
                trn.extend_from_slice(&1i32.to_le_bytes());
                write_vox_dict(&mut trn, &[]);
                append_chunk(&mut scene_chunks, b"nTRN", &trn);

                let mut shp = Vec::new();
                shp.extend_from_slice(&shp_id.to_le_bytes());
                write_vox_dict(&mut shp, &[]);
                shp.extend_from_slice(&1i32.to_le_bytes());
                shp.extend_from_slice(&(idx as i32).to_le_bytes());
                write_vox_dict(&mut shp, &[]);
                append_chunk(&mut scene_chunks, b"nSHP", &shp);
            }
        }

        let mut rgba_chunk = Vec::new();
        rgba_chunk.extend_from_slice(b"RGBA");
        rgba_chunk.extend_from_slice(&1024u32.to_le_bytes());
        rgba_chunk.extend_from_slice(&0u32.to_le_bytes());
        for i in 0..256usize {
            let c = pal.get(i).map(|e| e.0).unwrap_or([255, 255, 255, 255]);
            rgba_chunk.extend_from_slice(&c);
        }

        let mut matl_chunks = Vec::new();
        for (idx, &(_, mat, emissive)) in pal.iter().enumerate() {
            if mat == MaterialType::Matte && emissive == 0 {
                continue;
            }
            let mat_id = (idx + 1) as i32;
            let mut pairs: Vec<(&str, String)> = Vec::new();
            match mat {
                MaterialType::Metal => {
                    pairs.push(("_type", "_metal".to_string()));
                    pairs.push(("_metal", "0.85".to_string()));
                    pairs.push(("_rough", "0.3".to_string()));
                }
                MaterialType::Glass => {
                    pairs.push(("_type", "_glass".to_string()));
                    pairs.push(("_alpha", "0.5".to_string()));
                }
                MaterialType::Emissive => {
                    pairs.push(("_type", "_emit".to_string()));
                    let emit_norm = (emissive.max(1) as f32) / 255.0;
                    pairs.push(("_emit", format!("{emit_norm:.3}")));
                }
                MaterialType::Matte => {
                    pairs.push(("_type", "_diffuse".to_string()));
                }
            }
            let mut body = Vec::new();
            body.extend_from_slice(&mat_id.to_le_bytes());
            write_vox_dict(&mut body, &pairs);
            matl_chunks.extend_from_slice(b"MATL");
            matl_chunks.extend_from_slice(&(body.len() as u32).to_le_bytes());
            matl_chunks.extend_from_slice(&0u32.to_le_bytes());
            matl_chunks.extend_from_slice(&body);
        }

        let children_len = (model_chunks.len()
            + scene_chunks.len()
            + rgba_chunk.len()
            + matl_chunks.len()) as u32;
        let mut out = Vec::with_capacity(20 + children_len as usize);
        out.extend_from_slice(b"VOX ");
        out.extend_from_slice(&150u32.to_le_bytes());
        out.extend_from_slice(b"MAIN");
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&children_len.to_le_bytes());
        out.extend_from_slice(&model_chunks);
        out.extend_from_slice(&scene_chunks);
        out.extend_from_slice(&rgba_chunk);
        out.extend_from_slice(&matl_chunks);
        out
    }
}

/// Content-addressed voxel asset registry with LRU eviction budget.
#[derive(Debug, Clone)]
pub struct VoxAssetRegistry {
    assets: HashMap<String, VoxelModel>,
    lru_order: Vec<String>,
    budget_bytes: usize,
}

impl Default for VoxAssetRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl VoxAssetRegistry {
    pub fn new() -> Self {
        Self::with_budget_bytes(DEFAULT_VRAM_BUDGET_BYTES)
    }

    pub fn with_budget_bytes(budget_bytes: usize) -> Self {
        Self {
            assets: HashMap::new(),
            lru_order: Vec::new(),
            budget_bytes: budget_bytes.max(1024),
        }
    }

    pub fn register_model(&mut self, path: impl Into<String>, mut model: VoxelModel) -> String {
        let key = path.into();
        if model.content_hash.is_empty() {
            model.recompute_content_hash();
        }
        let hash = model.content_hash.clone();
        self.assets.insert(key.clone(), model);
        self.touch(&key);
        hash
    }

    pub fn register_embedded(&mut self, model: VoxelModel) -> String {
        let path = format!("embedded://{}", model.id);
        self.register_model(path.clone(), model);
        path
    }

    pub fn register_from_vox_bytes(
        &mut self,
        path: impl Into<String>,
        id: u32,
        bytes: &[u8],
    ) -> Result<String, String> {
        let key = path.into();
        let model = VoxelModel::from_vox_bytes(id, key.clone(), bytes)?;
        Ok(self.register_model(key, model))
    }

    pub fn get(&self, path: &str) -> Option<&VoxelModel> {
        self.assets.get(path)
    }

    pub fn get_mut(&mut self, path: &str) -> Option<&mut VoxelModel> {
        self.assets.get_mut(path)
    }

    pub fn contains(&self, path: &str) -> bool {
        self.assets.contains_key(path)
    }

    pub fn len(&self) -> usize {
        self.assets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.assets.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &VoxelModel)> {
        self.assets.iter()
    }

    pub fn touch(&mut self, path: &str) {
        if !self.assets.contains_key(path) {
            return;
        }
        if let Some(pos) = self.lru_order.iter().position(|item| item == path) {
            self.lru_order.remove(pos);
        }
        self.lru_order.push(path.to_string());
    }

    pub fn estimated_bytes(&self) -> usize {
        self.assets.values().map(VoxelModel::estimated_memory_bytes).sum()
    }

    pub fn evict_over_budget(&mut self) -> Vec<String> {
        let mut evicted = Vec::new();
        while self.estimated_bytes() > self.budget_bytes && !self.lru_order.is_empty() {
            let oldest = self.lru_order.remove(0);
            if self.assets.remove(&oldest).is_some() {
                evicted.push(oldest);
            }
        }
        evicted
    }
}

/// Maps a MagicaVoxel Z-up vector `(vx, vy, vz)` into PPPixel Y-up `(vx, vz, -vy)`.
#[inline]
pub fn mv_vec_to_engine_vec(v: [i32; 3]) -> [i32; 3] {
    [v[0], v[2], -v[1]]
}

/// Decodes MagicaVoxel's 1-byte compressed 3x3 signed orthogonal rotation matrix `_r`.
pub fn decode_mv_rotation(byte: u8) -> Result<[[i8; 3]; 3], String> {
    let r0_idx = (byte & 0x03) as usize;
    let r1_idx = ((byte >> 2) & 0x03) as usize;
    if r0_idx >= 3 || r1_idx >= 3 || r0_idx == r1_idx {
        return Err(format!("Invalid MagicaVoxel _r rotation byte: {byte}"));
    }
    let r2_idx = 3 - r0_idx - r1_idx;
    let s0 = if (byte & (1 << 4)) != 0 { -1i8 } else { 1i8 };
    let s1 = if (byte & (1 << 5)) != 0 { -1i8 } else { 1i8 };
    let s2 = if (byte & (1 << 6)) != 0 { -1i8 } else { 1i8 };
    let mut mat = [[0i8; 3]; 3];
    mat[0][r0_idx] = s0;
    mat[1][r1_idx] = s1;
    mat[2][r2_idx] = s2;
    Ok(mat)
}

/// Applies basis change `R_eng = B * R_mv * B^-1` where `B = [[1,0,0],[0,0,1],[0,-1,0]]`.
pub fn mv_rot_to_engine_rot(r_mv: [[i8; 3]; 3]) -> [[i8; 3]; 3] {
    const B: [[i8; 3]; 3] = [[1, 0, 0], [0, 0, 1], [0, -1, 0]];
    const B_INV: [[i8; 3]; 3] = [[1, 0, 0], [0, 0, -1], [0, 1, 0]];
    mat3_mul(mat3_mul(B, r_mv), B_INV)
}

#[inline]
fn mat3_identity() -> [[i8; 3]; 3] {
    [[1, 0, 0], [0, 1, 0], [0, 0, 1]]
}

#[inline]
fn mat3_mul(a: [[i8; 3]; 3], b: [[i8; 3]; 3]) -> [[i8; 3]; 3] {
    let mut out = [[0i8; 3]; 3];
    for row in 0..3 {
        for col in 0..3 {
            let sum = (a[row][0] as i32) * (b[0][col] as i32)
                + (a[row][1] as i32) * (b[1][col] as i32)
                + (a[row][2] as i32) * (b[2][col] as i32);
            out[row][col] = sum as i8;
        }
    }
    out
}

#[inline]
fn mat3_mul_vec(m: [[i8; 3]; 3], v: [i32; 3]) -> [i32; 3] {
    [
        (m[0][0] as i32) * v[0] + (m[0][1] as i32) * v[1] + (m[0][2] as i32) * v[2],
        (m[1][0] as i32) * v[0] + (m[1][1] as i32) * v[1] + (m[1][2] as i32) * v[2],
        (m[2][0] as i32) * v[0] + (m[2][1] as i32) * v[1] + (m[2][2] as i32) * v[2],
    ]
}

#[derive(Clone, Copy)]
struct VoxMaterialProps {
    material: MaterialType,
    emissive: u8,
}

impl Default for VoxMaterialProps {
    fn default() -> Self {
        Self {
            material: MaterialType::Matte,
            emissive: 0,
        }
    }
}

struct RawVoxModel {
    size: [u16; 3],
    voxels: Vec<(u16, u16, u16, u8)>,
}

struct VoxTransformNode {
    child_id: i32,
    rot_eng: [[i8; 3]; 3],
    trans_eng: [i32; 3],
}

struct VoxGroupNode {
    children: Vec<i32>,
}

struct VoxShapeNode {
    model_ids: Vec<usize>,
}

enum VoxSceneNode {
    Transform(VoxTransformNode),
    Group(VoxGroupNode),
    Shape(VoxShapeNode),
}

fn read_u32(bytes: &[u8], off: usize) -> Option<u32> {
    let slice = bytes.get(off..off + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_i32(bytes: &[u8], off: usize) -> Option<i32> {
    let slice = bytes.get(off..off + 4)?;
    Some(i32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_vox_string(bytes: &[u8], cursor: &mut usize) -> Result<String, String> {
    let len = read_i32(bytes, *cursor).ok_or_else(|| "Truncated .vox string length".to_string())?;
    if len < 0 {
        return Err(format!("Negative .vox string length: {len}"));
    }
    *cursor += 4;
    let len = len as usize;
    let end = cursor
        .checked_add(len)
        .ok_or_else(|| "String length overflow in .vox".to_string())?;
    let slice = bytes
        .get(*cursor..end)
        .ok_or_else(|| "Truncated .vox string payload".to_string())?;
    *cursor = end;
    Ok(String::from_utf8_lossy(slice).into_owned())
}

fn read_vox_dict(bytes: &[u8], cursor: &mut usize) -> Result<HashMap<String, String>, String> {
    let count = read_i32(bytes, *cursor).ok_or_else(|| "Truncated .vox DICT count".to_string())?;
    if count < 0 || count > 4096 {
        return Err(format!("Invalid .vox DICT pair count: {count}"));
    }
    *cursor += 4;
    let mut map = HashMap::with_capacity(count as usize);
    for _ in 0..count {
        let key = read_vox_string(bytes, cursor)?;
        let val = read_vox_string(bytes, cursor)?;
        map.insert(key, val);
    }
    Ok(map)
}

fn write_vox_dict(out: &mut Vec<u8>, pairs: &[(&str, String)]) {
    out.extend_from_slice(&(pairs.len() as i32).to_le_bytes());
    for (key, val) in pairs {
        let kb = key.as_bytes();
        let vb = val.as_bytes();
        out.extend_from_slice(&(kb.len() as i32).to_le_bytes());
        out.extend_from_slice(kb);
        out.extend_from_slice(&(vb.len() as i32).to_le_bytes());
        out.extend_from_slice(vb);
    }
}

fn parse_matl_chunk(content: &[u8]) -> Result<(i32, VoxMaterialProps), String> {
    let mut cursor = 0usize;
    let mat_id = read_i32(content, cursor).ok_or_else(|| "Truncated MATL id".to_string())?;
    cursor += 4;
    let dict = read_vox_dict(content, &mut cursor)?;
    let mat_type = match dict.get("_type").map(String::as_str) {
        Some("_metal") => MaterialType::Metal,
        Some("_glass") => MaterialType::Glass,
        Some("_emit") => MaterialType::Emissive,
        _ => MaterialType::Matte,
    };
    let emit_f = dict
        .get("_emit")
        .and_then(|s| s.parse::<f32>().ok())
        .unwrap_or(if mat_type == MaterialType::Emissive { 1.0 } else { 0.0 });
    let emissive = if mat_type == MaterialType::Emissive {
        ((emit_f.clamp(0.0, 1.0) * 255.0).round() as u8).max(1)
    } else {
        0
    };
    Ok((
        mat_id,
        VoxMaterialProps {
            material: mat_type,
            emissive,
        },
    ))
}

fn parse_ntrn_chunk(content: &[u8]) -> Result<(i32, VoxTransformNode), String> {
    let mut cursor = 0usize;
    let node_id = read_i32(content, cursor).ok_or_else(|| "Truncated nTRN node_id".to_string())?;
    cursor += 4;
    let _node_attrs = read_vox_dict(content, &mut cursor)?;
    let child_id = read_i32(content, cursor).ok_or_else(|| "Truncated nTRN child_id".to_string())?;
    cursor += 4;
    let _reserved = read_i32(content, cursor).ok_or_else(|| "Truncated nTRN reserved".to_string())?;
    cursor += 4;
    let _layer_id = read_i32(content, cursor).ok_or_else(|| "Truncated nTRN layer_id".to_string())?;
    cursor += 4;
    let num_frames = read_i32(content, cursor).ok_or_else(|| "Truncated nTRN num_frames".to_string())?;
    cursor += 4;
    if num_frames < 0 || num_frames > 1024 {
        return Err(format!("Invalid nTRN num_frames: {num_frames}"));
    }
    let mut rot_eng = mat3_identity();
    let mut trans_eng = [0i32; 3];
    for frame_idx in 0..num_frames {
        let frame_dict = read_vox_dict(content, &mut cursor)?;
        if frame_idx == 0 {
            if let Some(r_str) = frame_dict.get("_r") {
                let r_byte = r_str
                    .trim()
                    .parse::<u8>()
                    .map_err(|_| format!("Invalid nTRN _r value '{r_str}'"))?;
                let r_mv = decode_mv_rotation(r_byte)?;
                rot_eng = mv_rot_to_engine_rot(r_mv);
            }
            if let Some(t_str) = frame_dict.get("_t") {
                let parts: Vec<i32> = t_str
                    .split_whitespace()
                    .map(|p| p.parse::<i32>())
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|_| format!("Invalid nTRN _t value '{t_str}'"))?;
                if parts.len() == 3 {
                    trans_eng = mv_vec_to_engine_vec([parts[0], parts[1], parts[2]]);
                }
            }
        }
    }
    Ok((
        node_id,
        VoxTransformNode {
            child_id,
            rot_eng,
            trans_eng,
        },
    ))
}

fn parse_ngrp_chunk(content: &[u8]) -> Result<(i32, VoxGroupNode), String> {
    let mut cursor = 0usize;
    let node_id = read_i32(content, cursor).ok_or_else(|| "Truncated nGRP node_id".to_string())?;
    cursor += 4;
    let _node_attrs = read_vox_dict(content, &mut cursor)?;
    let num_children =
        read_i32(content, cursor).ok_or_else(|| "Truncated nGRP num_children".to_string())?;
    cursor += 4;
    if num_children < 0 || num_children > 4096 {
        return Err(format!("Invalid nGRP num_children: {num_children}"));
    }
    let mut children = Vec::with_capacity(num_children as usize);
    for _ in 0..num_children {
        let cid = read_i32(content, cursor).ok_or_else(|| "Truncated nGRP child_id".to_string())?;
        cursor += 4;
        children.push(cid);
    }
    Ok((node_id, VoxGroupNode { children }))
}

fn parse_nshp_chunk(content: &[u8]) -> Result<(i32, VoxShapeNode), String> {
    let mut cursor = 0usize;
    let node_id = read_i32(content, cursor).ok_or_else(|| "Truncated nSHP node_id".to_string())?;
    cursor += 4;
    let _node_attrs = read_vox_dict(content, &mut cursor)?;
    let num_models =
        read_i32(content, cursor).ok_or_else(|| "Truncated nSHP num_models".to_string())?;
    cursor += 4;
    if num_models < 0 || num_models > 1024 {
        return Err(format!("Invalid nSHP num_models: {num_models}"));
    }
    let mut model_ids = Vec::with_capacity(num_models as usize);
    for _ in 0..num_models {
        let mid = read_i32(content, cursor).ok_or_else(|| "Truncated nSHP model_id".to_string())?;
        cursor += 4;
        let _model_attrs = read_vox_dict(content, &mut cursor)?;
        if mid >= 0 {
            model_ids.push(mid as usize);
        }
    }
    Ok((node_id, VoxShapeNode { model_ids }))
}

fn build_single_model_y_up(
    id: u32,
    name: impl Into<String>,
    raw: &RawVoxModel,
    palette: &[[u8; 4]; 256],
    materials: &[VoxMaterialProps; 256],
) -> Result<VoxelModel, String> {
    let size = [raw.size[0], raw.size[2], raw.size[1]];
    let mut voxels = Vec::with_capacity(raw.voxels.len());
    let mut seen: HashSet<(u16, u16, u16)> = HashSet::with_capacity(raw.voxels.len());
    let max_vy = raw.size[1].saturating_sub(1);

    for &(vx, vy, vz, ci) in &raw.voxels {
        let x = vx;
        let y = vz;
        let z = max_vy.saturating_sub(vy);
        if seen.insert((x, y, z)) {
            let col = palette[ci as usize];
            let mat = materials[ci as usize];
            voxels.push(VoxelCell {
                x,
                y,
                z,
                color: [col[0], col[1], col[2], 255],
                ramp_id: 0,
                material: mat.material,
                emissive: mat.emissive,
                part_id: 0,
            });
        }
    }
    Ok(VoxelModel {
        id,
        name: name.into(),
        size,
        voxels,
        pivot: VoxelModel::bottom_center_pivot(size),
        content_hash: String::new(),
    })
}

struct PlacedVoxel {
    pos: [i32; 3],
    color_index: u8,
    part_id: u16,
}

fn traverse_scene_node(
    node_id: i32,
    rot_acc: [[i8; 3]; 3],
    trans_acc: [i32; 3],
    depth: usize,
    visiting: &mut HashSet<i32>,
    scene_nodes: &BTreeMap<i32, VoxSceneNode>,
    raw_models: &[RawVoxModel],
    placed: &mut Vec<PlacedVoxel>,
    next_part_id: &mut u16,
) -> Result<(), String> {
    if depth > MAX_SCENE_TREE_DEPTH {
        return Err(format!(
            "Scene graph depth exceeds safety quota {MAX_SCENE_TREE_DEPTH} at node {node_id}"
        ));
    }
    if !visiting.insert(node_id) {
        return Err(format!("DAG cycle detected in .vox scene graph at node {node_id}"));
    }

    if let Some(node) = scene_nodes.get(&node_id) {
        match node {
            VoxSceneNode::Transform(trn) => {
                let next_rot = mat3_mul(rot_acc, trn.rot_eng);
                let rot_t = mat3_mul_vec(rot_acc, trn.trans_eng);
                let next_trans = [
                    trans_acc[0].saturating_add(rot_t[0]),
                    trans_acc[1].saturating_add(rot_t[1]),
                    trans_acc[2].saturating_add(rot_t[2]),
                ];
                traverse_scene_node(
                    trn.child_id,
                    next_rot,
                    next_trans,
                    depth + 1,
                    visiting,
                    scene_nodes,
                    raw_models,
                    placed,
                    next_part_id,
                )?;
            }
            VoxSceneNode::Group(grp) => {
                for &cid in &grp.children {
                    traverse_scene_node(
                        cid,
                        rot_acc,
                        trans_acc,
                        depth + 1,
                        visiting,
                        scene_nodes,
                        raw_models,
                        placed,
                        next_part_id,
                    )?;
                }
            }
            VoxSceneNode::Shape(shp) => {
                if let Some(&model_id) = shp.model_ids.first() {
                    let Some(raw) = raw_models.get(model_id) else {
                        visiting.remove(&node_id);
                        return Err(format!("nSHP references missing model_id {model_id}"));
                    };
                    let part_id = *next_part_id;
                    *next_part_id = next_part_id.saturating_add(1);
                    let sx = raw.size[0] as i32;
                    let sy = raw.size[1] as i32;
                    let sz = raw.size[2] as i32;
                    for &(vx, vy, vz, ci) in &raw.voxels {
                        if placed.len() >= MAX_VOX_NON_EMPTY {
                            visiting.remove(&node_id);
                            return Err(format!(
                                "Assembled voxel count exceeds quota {MAX_VOX_NON_EMPTY}"
                            ));
                        }
                        let c2_mv = [
                            2 * (vx as i32) + 1 - sx,
                            2 * (vy as i32) + 1 - sy,
                            2 * (vz as i32) + 1 - sz,
                        ];
                        let c2_eng = mv_vec_to_engine_vec(c2_mv);
                        let r2 = mat3_mul_vec(rot_acc, c2_eng);
                        let world_pos = [
                            r2[0].div_euclid(2).saturating_add(trans_acc[0]),
                            r2[1].div_euclid(2).saturating_add(trans_acc[1]),
                            r2[2].div_euclid(2).saturating_add(trans_acc[2]),
                        ];
                        placed.push(PlacedVoxel {
                            pos: world_pos,
                            color_index: ci,
                            part_id,
                        });
                    }
                }
            }
        }
    }

    visiting.remove(&node_id);
    Ok(())
}

fn build_scene_graph_model_y_up(
    id: u32,
    name: impl Into<String>,
    raw_models: &[RawVoxModel],
    scene_nodes: &BTreeMap<i32, VoxSceneNode>,
    palette: &[[u8; 4]; 256],
    materials: &[VoxMaterialProps; 256],
) -> Result<VoxelModel, String> {
    let mut child_refs: HashSet<i32> = HashSet::new();
    for node in scene_nodes.values() {
        match node {
            VoxSceneNode::Transform(trn) => {
                child_refs.insert(trn.child_id);
            }
            VoxSceneNode::Group(grp) => {
                for &cid in &grp.children {
                    child_refs.insert(cid);
                }
            }
            VoxSceneNode::Shape(_) => {}
        }
    }

    let roots: Vec<i32> = if scene_nodes.contains_key(&0) {
        vec![0]
    } else {
        let mut found: Vec<i32> = scene_nodes
            .keys()
            .copied()
            .filter(|nid| !child_refs.contains(nid))
            .collect();
        if found.is_empty() {
            if let Some(&first_id) = scene_nodes.keys().next() {
                found.push(first_id);
            }
        }
        found
    };

    let mut placed = Vec::new();
    let mut visiting = HashSet::new();
    let mut next_part_id = 0u16;
    for root_id in roots {
        traverse_scene_node(
            root_id,
            mat3_identity(),
            [0, 0, 0],
            0,
            &mut visiting,
            scene_nodes,
            raw_models,
            &mut placed,
            &mut next_part_id,
        )?;
    }

    if placed.is_empty() {
        return build_single_model_y_up(id, name, &raw_models[0], palette, materials);
    }

    let mut min_p = [i32::MAX; 3];
    let mut max_p = [i32::MIN; 3];
    for v in &placed {
        for axis in 0..3 {
            min_p[axis] = min_p[axis].min(v.pos[axis]);
            max_p[axis] = max_p[axis].max(v.pos[axis]);
        }
    }

    let mut size = [1u16; 3];
    for axis in 0..3 {
        let extent = (max_p[axis] as i64) - (min_p[axis] as i64) + 1;
        if extent <= 0 || extent > MAX_VOX_DIM as i64 {
            return Err(format!(
                "Assembled scene extent {extent} on axis {axis} exceeds quota 1..={MAX_VOX_DIM}"
            ));
        }
        size[axis] = extent as u16;
    }

    let mut cell_map: HashMap<(u16, u16, u16), VoxelCell> = HashMap::with_capacity(placed.len());
    for v in placed {
        let x = (v.pos[0] - min_p[0]) as u16;
        let y = (v.pos[1] - min_p[1]) as u16;
        let z = (v.pos[2] - min_p[2]) as u16;
        let col = palette[v.color_index as usize];
        let mat = materials[v.color_index as usize];
        cell_map.insert(
            (x, y, z),
            VoxelCell {
                x,
                y,
                z,
                color: [col[0], col[1], col[2], 255],
                ramp_id: 0,
                material: mat.material,
                emissive: mat.emissive,
                part_id: v.part_id,
            },
        );
    }

    let mut voxels: Vec<VoxelCell> = cell_map.into_values().collect();
    voxels.sort_unstable_by_key(|c| (c.y, c.z, c.x));

    Ok(VoxelModel {
        id,
        name: name.into(),
        size,
        voxels,
        pivot: VoxelModel::bottom_center_pivot(size),
        content_hash: String::new(),
    })
}

fn default_magicavoxel_palette() -> [[u8; 4]; 256] {
    let mut pal = [[220u8, 220, 220, 255]; 256];
    for i in 1..256usize {
        let r = (((i * 73) % 216) + 32) as u8;
        let g = (((i * 137) % 216) + 32) as u8;
        let b = (((i * 199) % 216) + 32) as u8;
        pal[i] = [r, g, b, 255];
    }
    pal
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(tag: &[u8; 4], content: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(12 + content.len());
        out.extend_from_slice(tag);
        out.extend_from_slice(&(content.len() as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(content);
        out
    }

    fn wrap_vox(children: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(20 + children.len());
        out.extend_from_slice(b"VOX ");
        out.extend_from_slice(&150u32.to_le_bytes());
        out.extend_from_slice(b"MAIN");
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(children.len() as u32).to_le_bytes());
        out.extend_from_slice(children);
        out
    }

    #[test]
    fn high_res_256_vox_does_not_downsample_and_preserves_matl() {
        let mut model = VoxelModel::new_empty(1, "Tower256", 256, 200, 128);
        model.set_voxel_with_material(0, 0, 0, [100, 90, 80, 255], MaterialType::Matte, 0);
        model.set_voxel_with_material(
            255,
            199,
            127,
            [255, 220, 110, 255],
            MaterialType::Emissive,
            240,
        );
        model.set_voxel_with_material(120, 50, 60, [210, 180, 90, 255], MaterialType::Metal, 0);
        model.set_voxel_with_material(10, 10, 10, [110, 200, 230, 255], MaterialType::Glass, 0);

        let bytes = model.to_vox_bytes();
        let parsed = VoxelModel::from_vox_bytes(2, "Tower256_parsed", &bytes).unwrap();
        assert_eq!(parsed.size, [256, 200, 128]);
        assert_eq!(parsed.voxels.len(), 4);

        let lamp = parsed.get_voxel_cell(255, 199, 127).unwrap();
        assert_eq!(lamp.material, MaterialType::Emissive);
        assert!(lamp.emissive >= 230);
        assert_eq!(
            parsed.get_voxel_cell(120, 50, 60).unwrap().material,
            MaterialType::Metal
        );
        assert_eq!(
            parsed.get_voxel_cell(10, 10, 10).unwrap().material,
            MaterialType::Glass
        );
    }

    #[test]
    fn multi_node_scene_graph_applies_z_up_to_y_up_rotation_and_translation() {
        let mut children = Vec::new();
        let mut sz0 = Vec::new();
        sz0.extend_from_slice(&3u32.to_le_bytes());
        sz0.extend_from_slice(&1u32.to_le_bytes());
        sz0.extend_from_slice(&1u32.to_le_bytes());
        children.extend_from_slice(&chunk(b"SIZE", &sz0));
        let mut xyzi0 = Vec::new();
        xyzi0.extend_from_slice(&3u32.to_le_bytes());
        for vx in 0..3u8 {
            xyzi0.extend_from_slice(&[vx, 0, 0, 1]);
        }
        children.extend_from_slice(&chunk(b"XYZI", &xyzi0));

        let mut sz1 = Vec::new();
        sz1.extend_from_slice(&1u32.to_le_bytes());
        sz1.extend_from_slice(&1u32.to_le_bytes());
        sz1.extend_from_slice(&1u32.to_le_bytes());
        children.extend_from_slice(&chunk(b"SIZE", &sz1));
        let mut xyzi1 = Vec::new();
        xyzi1.extend_from_slice(&1u32.to_le_bytes());
        xyzi1.extend_from_slice(&[0, 0, 0, 2]);
        children.extend_from_slice(&chunk(b"XYZI", &xyzi1));

        let mut n0 = Vec::new();
        n0.extend_from_slice(&0i32.to_le_bytes());
        write_vox_dict(&mut n0, &[]);
        n0.extend_from_slice(&1i32.to_le_bytes());
        n0.extend_from_slice(&(-1i32).to_le_bytes());
        n0.extend_from_slice(&(-1i32).to_le_bytes());
        n0.extend_from_slice(&1i32.to_le_bytes());
        write_vox_dict(&mut n0, &[]);
        children.extend_from_slice(&chunk(b"nTRN", &n0));

        let mut n1 = Vec::new();
        n1.extend_from_slice(&1i32.to_le_bytes());
        write_vox_dict(&mut n1, &[]);
        n1.extend_from_slice(&2i32.to_le_bytes());
        n1.extend_from_slice(&2i32.to_le_bytes());
        n1.extend_from_slice(&4i32.to_le_bytes());
        children.extend_from_slice(&chunk(b"nGRP", &n1));

        let mut n2 = Vec::new();
        n2.extend_from_slice(&2i32.to_le_bytes());
        write_vox_dict(&mut n2, &[]);
        n2.extend_from_slice(&3i32.to_le_bytes());
        n2.extend_from_slice(&(-1i32).to_le_bytes());
        n2.extend_from_slice(&0i32.to_le_bytes());
        n2.extend_from_slice(&1i32.to_le_bytes());
        write_vox_dict(&mut n2, &[("_r", "17".to_string()), ("_t", "0 0 0".to_string())]);
        children.extend_from_slice(&chunk(b"nTRN", &n2));

        let mut n3 = Vec::new();
        n3.extend_from_slice(&3i32.to_le_bytes());
        write_vox_dict(&mut n3, &[]);
        n3.extend_from_slice(&1i32.to_le_bytes());
        n3.extend_from_slice(&0i32.to_le_bytes());
        write_vox_dict(&mut n3, &[]);
        children.extend_from_slice(&chunk(b"nSHP", &n3));

        let mut n4 = Vec::new();
        n4.extend_from_slice(&4i32.to_le_bytes());
        write_vox_dict(&mut n4, &[]);
        n4.extend_from_slice(&5i32.to_le_bytes());
        n4.extend_from_slice(&(-1i32).to_le_bytes());
        n4.extend_from_slice(&0i32.to_le_bytes());
        n4.extend_from_slice(&1i32.to_le_bytes());
        write_vox_dict(&mut n4, &[("_t", "0 0 5".to_string())]);
        children.extend_from_slice(&chunk(b"nTRN", &n4));

        let mut n5 = Vec::new();
        n5.extend_from_slice(&5i32.to_le_bytes());
        write_vox_dict(&mut n5, &[]);
        n5.extend_from_slice(&1i32.to_le_bytes());
        n5.extend_from_slice(&1i32.to_le_bytes());
        write_vox_dict(&mut n5, &[]);
        children.extend_from_slice(&chunk(b"nSHP", &n5));

        let mut matl = Vec::new();
        matl.extend_from_slice(&2i32.to_le_bytes());
        write_vox_dict(&mut matl, &[("_type", "_emit".to_string()), ("_emit", "0.9".to_string())]);
        children.extend_from_slice(&chunk(b"MATL", &matl));

        let bytes = wrap_vox(&children);
        let parsed = VoxelModel::from_vox_bytes(9, "multi", &bytes).unwrap();
        assert_eq!(parsed.voxels.len(), 4);
        assert_eq!(parsed.size, [1, 6, 3]);
        assert!(parsed.voxels.iter().any(|v| v.material == MaterialType::Emissive && v.y == 5));
    }

    #[test]
    fn vox_parser_rejects_oversized_dim_and_dag_cycle() {
        let mut sz = Vec::new();
        sz.extend_from_slice(&300u32.to_le_bytes());
        sz.extend_from_slice(&10u32.to_le_bytes());
        sz.extend_from_slice(&10u32.to_le_bytes());
        let bad_size = wrap_vox(&chunk(b"SIZE", &sz));
        assert!(VoxelModel::from_vox_bytes(1, "bad", &bad_size).unwrap_err().contains("quota"));

        let mut children = Vec::new();
        let mut sz0 = Vec::new();
        sz0.extend_from_slice(&1u32.to_le_bytes());
        sz0.extend_from_slice(&1u32.to_le_bytes());
        sz0.extend_from_slice(&1u32.to_le_bytes());
        children.extend_from_slice(&chunk(b"SIZE", &sz0));
        let mut xyzi = Vec::new();
        xyzi.extend_from_slice(&1u32.to_le_bytes());
        xyzi.extend_from_slice(&[0, 0, 0, 1]);
        children.extend_from_slice(&chunk(b"XYZI", &xyzi));

        let mut n0 = Vec::new();
        n0.extend_from_slice(&0i32.to_le_bytes());
        write_vox_dict(&mut n0, &[]);
        n0.extend_from_slice(&1i32.to_le_bytes());
        n0.extend_from_slice(&(-1i32).to_le_bytes());
        n0.extend_from_slice(&0i32.to_le_bytes());
        n0.extend_from_slice(&1i32.to_le_bytes());
        write_vox_dict(&mut n0, &[]);
        children.extend_from_slice(&chunk(b"nTRN", &n0));

        let mut n1 = Vec::new();
        n1.extend_from_slice(&1i32.to_le_bytes());
        write_vox_dict(&mut n1, &[]);
        n1.extend_from_slice(&1i32.to_le_bytes());
        n1.extend_from_slice(&0i32.to_le_bytes());
        children.extend_from_slice(&chunk(b"nGRP", &n1));

        let cyclic = wrap_vox(&children);
        let err = VoxelModel::from_vox_bytes(1, "cyclic", &cyclic).unwrap_err();
        assert!(err.contains("cycle"), "expected DAG cycle error, got: {err}");
    }

    #[test]
    fn vox_registry_evicts_lru_when_over_budget() {
        let mut reg = VoxAssetRegistry::with_budget_bytes(4096);
        reg.register_model("assets/vox/a.vox", VoxelModel::sample_chest(1));
        reg.register_model("assets/vox/b.vox", VoxelModel::sample_cutter(2));
        assert!(reg.estimated_bytes() > 4096);
        let evicted = reg.evict_over_budget();
        assert!(!evicted.is_empty());
        assert_eq!(evicted[0], "assets/vox/a.vox");
    }
}
