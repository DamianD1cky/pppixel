use std::collections::HashMap;

use pppixel_core::{PaletteConfig, VoxelModel, DEFAULT_VRAM_BUDGET_BYTES};
use wgpu::util::DeviceExt;

use crate::greedy::{build_greedy_vox_mesh, GreedyQuad, VoxGreedyVertex, NORMAL_VECTORS};
use crate::Vertex;

#[derive(Debug, Clone)]
pub struct BakedFaceAtlas {
    pub width: u32,
    pub height: u32,
    /// `Rg8Unorm` texels: R = `ramp_id`, G = `cavity_ao`.
    pub rg8_bytes: Vec<u8>,
    pub opaque_vertices: Vec<VoxGreedyVertex>,
    pub glass_vertices: Vec<Vertex>,
    pub raw_exposed_faces: usize,
    pub merged_quad_count: usize,
}

impl BakedFaceAtlas {
    pub fn estimated_gpu_bytes(&self) -> usize {
        self.rg8_bytes.len()
            + self.opaque_vertices.len() * std::mem::size_of::<VoxGreedyVertex>()
            + self.glass_vertices.len() * std::mem::size_of::<Vertex>()
    }
}

/// Shelf-packs all greedy quad `Rg8Unorm` patches into a power-of-two 2D atlas
/// with a 1-texel clamped-edge border around every patch to prevent any bleeding.
pub fn bake_face_atlas(
    model: &VoxelModel,
    palette: &PaletteConfig,
    voxel_world_size: f32,
) -> BakedFaceAtlas {
    let greedy = build_greedy_vox_mesh(model, palette, voxel_world_size);
    let raw_exposed_faces = greedy.raw_exposed_faces;
    let merged_quad_count = greedy.total_merged_quads();

    // Glass quads go directly into translucent forward vertices (no face-atlas texels needed).
    let mut glass_vertices = Vec::with_capacity(greedy.glass_quads.len() * 6);
    for quad in &greedy.glass_quads {
        let n = NORMAL_VECTORS[quad.normal_idx as usize];
        let cm = [quad.avg_color[0], quad.avg_color[1], quad.avg_color[2], 0.42];
        let c = quad.corners;
        glass_vertices.push(Vertex { pos: c[0], normal: n, color_mat: cm });
        glass_vertices.push(Vertex { pos: c[1], normal: n, color_mat: cm });
        glass_vertices.push(Vertex { pos: c[2], normal: n, color_mat: cm });
        glass_vertices.push(Vertex { pos: c[0], normal: n, color_mat: cm });
        glass_vertices.push(Vertex { pos: c[2], normal: n, color_mat: cm });
        glass_vertices.push(Vertex { pos: c[3], normal: n, color_mat: cm });
    }

    if greedy.opaque_quads.is_empty() {
        return BakedFaceAtlas {
            width: 4,
            height: 4,
            rg8_bytes: vec![0u8; 4 * 4 * 2],
            opaque_vertices: Vec::new(),
            glass_vertices,
            raw_exposed_faces,
            merged_quad_count,
        };
    }

    let mut order: Vec<usize> = (0..greedy.opaque_quads.len()).collect();
    order.sort_by(|&a, &b| {
        let qa = &greedy.opaque_quads[a];
        let qb = &greedy.opaque_quads[b];
        qb.height_vox
            .cmp(&qa.height_vox)
            .then_with(|| qb.width_vox.cmp(&qa.width_vox))
    });

    let max_patch_w = greedy
        .opaque_quads
        .iter()
        .map(|q| q.width_vox as u32 + 2)
        .max()
        .unwrap_or(4);
    let mut atlas_w = max_patch_w.next_power_of_two().clamp(64, 4096);
    let mut atlas_h = 64u32;
    let mut placements: Vec<(usize, u32, u32)> = Vec::with_capacity(order.len());

    for attempt in 0..7 {
        placements.clear();
        let mut cursor_x = 0u32;
        let mut cursor_y = 0u32;
        let mut shelf_h = 0u32;
        let mut overflow = false;

        for &qidx in &order {
            let q = &greedy.opaque_quads[qidx];
            let pw = q.width_vox as u32 + 2;
            let ph = q.height_vox as u32 + 2;
            if pw > atlas_w {
                overflow = true;
                break;
            }
            if cursor_x + pw > atlas_w {
                cursor_x = 0;
                cursor_y += shelf_h;
                shelf_h = 0;
            }
            placements.push((qidx, cursor_x + 1, cursor_y + 1));
            cursor_x += pw;
            shelf_h = shelf_h.max(ph);
        }

        let needed_h = (cursor_y + shelf_h).next_power_of_two().clamp(64, 4096);
        if !overflow && (needed_h <= 4096 || attempt == 6) {
            atlas_h = needed_h;
            break;
        }
        atlas_w = (atlas_w * 2).min(4096);
    }

    let mut rg8_bytes = vec![0u8; (atlas_w * atlas_h * 2) as usize];
    let mut opaque_vertices = Vec::with_capacity(placements.len() * 6);

    let write_texel = |buf: &mut [u8], x: u32, y: u32, rg: [u8; 2]| {
        if x < atlas_w && y < atlas_h {
            let off = ((y * atlas_w + x) * 2) as usize;
            buf[off] = rg[0];
            buf[off + 1] = rg[1];
        }
    };

    for (qidx, ox, oy) in placements {
        let quad: &GreedyQuad = &greedy.opaque_quads[qidx];
        let w = quad.width_vox as u32;
        let h = quad.height_vox as u32;
        for y in 0..h {
            for x in 0..w {
                let rg = quad.texels_rg[(y * w + x) as usize];
                write_texel(&mut rg8_bytes, ox + x, oy + y, rg);
            }
        }
        // Replicate 1px clamped border so nearest-neighbor edge samples stay exact.
        for x in 0..w {
            let top_rg = quad.texels_rg[x as usize];
            let bot_rg = quad.texels_rg[((h - 1) * w + x) as usize];
            if oy > 0 {
                write_texel(&mut rg8_bytes, ox + x, oy - 1, top_rg);
            }
            write_texel(&mut rg8_bytes, ox + x, oy + h, bot_rg);
        }
        for y in 0..h {
            let left_rg = quad.texels_rg[(y * w) as usize];
            let right_rg = quad.texels_rg[(y * w + (w - 1)) as usize];
            if ox > 0 {
                write_texel(&mut rg8_bytes, ox - 1, oy + y, left_rg);
            }
            write_texel(&mut rg8_bytes, ox + w, oy + y, right_rg);
        }

        let u0 = ox as f32 / atlas_w as f32;
        let v0 = oy as f32 / atlas_h as f32;
        let u1 = (ox + w) as f32 / atlas_w as f32;
        let v1 = (oy + h) as f32 / atlas_h as f32;
        let meta = VoxGreedyVertex::pack_meta(
            quad.normal_idx,
            quad.material,
            quad.emissive_5b,
            quad.part_id,
            false,
        );
        let c = quad.corners;
        let v00 = VoxGreedyVertex { pos: c[0], atlas_uv: [u0, v0], packed_meta: meta };
        let v10 = VoxGreedyVertex { pos: c[1], atlas_uv: [u1, v0], packed_meta: meta };
        let v11 = VoxGreedyVertex { pos: c[2], atlas_uv: [u1, v1], packed_meta: meta };
        let v01 = VoxGreedyVertex { pos: c[3], atlas_uv: [u0, v1], packed_meta: meta };
        opaque_vertices.extend_from_slice(&[v00, v10, v11, v00, v11, v01]);
    }

    BakedFaceAtlas {
        width: atlas_w,
        height: atlas_h,
        rg8_bytes,
        opaque_vertices,
        glass_vertices,
        raw_exposed_faces,
        merged_quad_count,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FaceAtlasKey {
    pub asset_path: String,
    pub content_hash: String,
    pub voxel_size_bits: u32,
    pub palette_binding_version: String,
}

pub struct GpuVoxAtlasEntry {
    pub vbo: wgpu::Buffer,
    pub vertex_count: u32,
    pub glass_vertices: Vec<Vertex>,
    pub atlas_tex: wgpu::Texture,
    pub atlas_bind_group: wgpu::BindGroup,
    pub estimated_bytes: usize,
    pub last_used_tick: u64,
}

/// Content-addressed `(asset_path, content_hash)` VRAM LRU cache for Greedy + Face-Atlas meshes.
pub struct FaceAtlasCache {
    entries: HashMap<FaceAtlasKey, GpuVoxAtlasEntry>,
    budget_bytes: usize,
    total_bytes: usize,
    tick: u64,
}

impl FaceAtlasCache {
    pub fn new(budget_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            budget_bytes: budget_bytes.max(1024 * 1024),
            total_bytes: 0,
            tick: 0,
        }
    }

    pub fn default_budget() -> Self {
        Self::new(DEFAULT_VRAM_BUDGET_BYTES)
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.total_bytes = 0;
    }

    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, key: &FaceAtlasKey) -> Option<&GpuVoxAtlasEntry> {
        self.entries.get(key)
    }

    pub fn get_or_bake(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        atlas_bgl: &wgpu::BindGroupLayout,
        nearest_sampler: &wgpu::Sampler,
        key: FaceAtlasKey,
        model: &VoxelModel,
        palette: &PaletteConfig,
        voxel_world_size: f32,
    ) -> &GpuVoxAtlasEntry {
        self.tick = self.tick.wrapping_add(1);
        let now = self.tick;
        if self.entries.contains_key(&key) {
            if let Some(entry) = self.entries.get_mut(&key) {
                entry.last_used_tick = now;
            }
            return self.entries.get(&key).unwrap();
        }

        let baked = bake_face_atlas(model, palette, voxel_world_size);
        let estimated_bytes = baked.estimated_gpu_bytes().max(64);
        let vbo_bytes: &[u8] = if baked.opaque_vertices.is_empty() {
            bytemuck::bytes_of(&VoxGreedyVertex {
                pos: [0.0; 3],
                atlas_uv: [0.0; 2],
                packed_meta: 0,
            })
        } else {
            bytemuck::cast_slice(&baked.opaque_vertices)
        };
        let vbo = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("vox_greedy_vbo"),
            contents: vbo_bytes,
            usage: wgpu::BufferUsages::VERTEX,
        });

        let atlas_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("vox_face_atlas_rg8"),
            size: wgpu::Extent3d {
                width: baked.width.max(1),
                height: baked.height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rg8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &atlas_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &baked.rg8_bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(baked.width.max(1) * 2),
                rows_per_image: Some(baked.height.max(1)),
            },
            wgpu::Extent3d {
                width: baked.width.max(1),
                height: baked.height.max(1),
                depth_or_array_layers: 1,
            },
        );
        let atlas_view = atlas_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let atlas_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vox_face_atlas_bg"),
            layout: atlas_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&atlas_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(nearest_sampler),
                },
            ],
        });

        self.total_bytes = self.total_bytes.saturating_add(estimated_bytes);
        self.entries.insert(
            key.clone(),
            GpuVoxAtlasEntry {
                vbo,
                vertex_count: baked.opaque_vertices.len() as u32,
                glass_vertices: baked.glass_vertices,
                atlas_tex,
                atlas_bind_group,
                estimated_bytes,
                last_used_tick: now,
            },
        );
        self.evict_over_budget(&key);
        self.entries.get(&key).unwrap()
    }

    fn evict_over_budget(&mut self, keep_key: &FaceAtlasKey) {
        while self.total_bytes > self.budget_bytes && self.entries.len() > 1 {
            let oldest = self
                .entries
                .iter()
                .filter(|(k, _)| *k != keep_key)
                .min_by_key(|(_, v)| v.last_used_tick)
                .map(|(k, _)| k.clone());
            let Some(evict_key) = oldest else {
                break;
            };
            if let Some(removed) = self.entries.remove(&evict_key) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.estimated_bytes);
            }
        }
    }
}

/// Pure-CPU LRU tracker for deterministic unit testing without requiring a GPU device.
#[derive(Debug)]
pub struct CpuLruBudgetTracker {
    budget_bytes: usize,
    total_bytes: usize,
    tick: u64,
    entries: HashMap<FaceAtlasKey, (usize, u64)>,
}

impl CpuLruBudgetTracker {
    pub fn new(budget_bytes: usize) -> Self {
        Self {
            budget_bytes,
            total_bytes: 0,
            tick: 0,
            entries: HashMap::new(),
        }
    }

    pub fn insert_or_touch(&mut self, key: FaceAtlasKey, bytes: usize) -> Vec<FaceAtlasKey> {
        self.tick += 1;
        if let Some(slot) = self.entries.get_mut(&key) {
            slot.1 = self.tick;
            return Vec::new();
        }
        self.entries.insert(key.clone(), (bytes, self.tick));
        self.total_bytes += bytes;
        let mut evicted = Vec::new();
        while self.total_bytes > self.budget_bytes && self.entries.len() > 1 {
            let oldest = self
                .entries
                .iter()
                .filter(|(k, _)| *k != &key)
                .min_by_key(|(_, (_, t))| *t)
                .map(|(k, _)| k.clone());
            let Some(evict_key) = oldest else {
                break;
            };
            if let Some((sz, _)) = self.entries.remove(&evict_key) {
                self.total_bytes = self.total_bytes.saturating_sub(sz);
                evicted.push(evict_key);
            }
        }
        evicted
    }

    pub fn contains(&self, key: &FaceAtlasKey) -> bool {
        self.entries.contains_key(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn face_atlas_packs_rg8_texels_and_separates_glass() {
        let mut model = VoxelModel::sample_chest(101);
        model.set_voxel_with_material(
            2,
            6,
            2,
            [109, 196, 214, 255],
            pppixel_core::MaterialType::Glass,
            0,
        );
        let palette = PaletteConfig::default();
        let baked = bake_face_atlas(&model, &palette, 1.0 / 32.0);
        assert!(baked.width.is_power_of_two() && baked.height.is_power_of_two());
        assert_eq!(baked.rg8_bytes.len(), (baked.width * baked.height * 2) as usize);
        assert!(!baked.opaque_vertices.is_empty());
        assert!(!baked.glass_vertices.is_empty());
        assert!(baked.merged_quad_count < baked.raw_exposed_faces);
    }

    #[test]
    fn lru_tracker_evicts_oldest_when_over_budget() {
        let mut lru = CpuLruBudgetTracker::new(100);
        let k1 = FaceAtlasKey {
            asset_path: "a.vox".into(),
            content_hash: "h1".into(),
            voxel_size_bits: 1,
            palette_binding_version: "p1".into(),
        };
        let k2 = FaceAtlasKey {
            asset_path: "b.vox".into(),
            content_hash: "h2".into(),
            voxel_size_bits: 1,
            palette_binding_version: "p1".into(),
        };
        let k3 = FaceAtlasKey {
            asset_path: "c.vox".into(),
            content_hash: "h3".into(),
            voxel_size_bits: 1,
            palette_binding_version: "p1".into(),
        };
        assert!(lru.insert_or_touch(k1.clone(), 60).is_empty());
        let ev1 = lru.insert_or_touch(k2.clone(), 60);
        assert_eq!(ev1, vec![k1.clone()]);
        assert!(!lru.contains(&k1));
        assert!(lru.contains(&k2));
        let ev2 = lru.insert_or_touch(k3.clone(), 60);
        assert_eq!(ev2, vec![k2.clone()]);
        assert!(lru.contains(&k3));
    }
}
