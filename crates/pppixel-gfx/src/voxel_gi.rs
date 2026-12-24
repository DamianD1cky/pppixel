use std::collections::BTreeMap;

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use pppixel_core::{MaterialType, VoxelGiConfig, World, WorldTransform};
use wgpu::util::DeviceExt;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct VoxelGiUniforms {
    pub grid_dims_steps: [u32; 4],
    pub origin_voxel_size: [f32; 4],
    pub sun_dir_shadow: [f32; 4],
    pub sky_ambient_intensity: [f32; 4],
    pub params: [f32; 4],
}

/// CPU-side 3D voxel occupancy & HDR emissive/albedo volume uploaded to Pass 0 Compute Voxel GI.
pub struct VoxelGiCpuGrid {
    pub dims: [u32; 3],
    pub origin: [f32; 3],
    pub voxel_size: f32,
    /// `0` = empty air, `1` = solid diffuse occluder, `2` = emissive light source.
    pub occ: Vec<u32>,
    /// For `occ == 2`: HDR emissive RGB; for `occ == 1`: surface albedo RGB (used for bounce tint).
    pub color_rgb: Vec<[f32; 3]>,
}

impl VoxelGiCpuGrid {
    pub fn new(dims: [u32; 3], origin: [f32; 3], voxel_size: f32) -> Self {
        let clamped = [
            dims[0].clamp(8, 128),
            dims[1].clamp(8, 64),
            dims[2].clamp(8, 128),
        ];
        let total = (clamped[0] * clamped[1] * clamped[2]) as usize;
        Self {
            dims: clamped,
            origin,
            voxel_size: voxel_size.max(0.05),
            occ: vec![0u32; total],
            color_rgb: vec![[0.0; 3]; total],
        }
    }

    pub fn clear(&mut self) {
        self.occ.fill(0);
        self.color_rgb.fill([0.0; 3]);
    }

    #[inline]
    pub fn index(&self, x: i32, y: i32, z: i32) -> Option<usize> {
        if x < 0 || y < 0 || z < 0 {
            return None;
        }
        let (ux, uy, uz) = (x as u32, y as u32, z as u32);
        if ux >= self.dims[0] || uy >= self.dims[1] || uz >= self.dims[2] {
            return None;
        }
        Some(((uz * self.dims[1] + uy) * self.dims[0] + ux) as usize)
    }

    pub fn world_to_cell(&self, wx: f32, wy: f32, wz: f32) -> [i32; 3] {
        [
            ((wx - self.origin[0]) / self.voxel_size).floor() as i32,
            ((wy - self.origin[1]) / self.voxel_size).floor() as i32,
            ((wz - self.origin[2]) / self.voxel_size).floor() as i32,
        ]
    }

    pub fn stamp_cell(&mut self, cx: i32, cy: i32, cz: i32, occ: u32, rgb: [f32; 3]) {
        let Some(idx) = self.index(cx, cy, cz) else {
            return;
        };
        if occ == 2 {
            self.occ[idx] = 2;
            self.color_rgb[idx] = [
                self.color_rgb[idx][0].max(rgb[0]),
                self.color_rgb[idx][1].max(rgb[1]),
                self.color_rgb[idx][2].max(rgb[2]),
            ];
        } else if self.occ[idx] == 0 {
            self.occ[idx] = occ;
            self.color_rgb[idx] = rgb;
        }
    }

    pub fn stamp_world_box(
        &mut self,
        min_w: [f32; 3],
        max_w: [f32; 3],
        occ: u32,
        rgb: [f32; 3],
    ) {
        let c0 = self.world_to_cell(min_w[0], min_w[1], min_w[2]);
        let c1 = self.world_to_cell(max_w[0], max_w[1], max_w[2]);
        let x0 = c0[0].max(0);
        let y0 = c0[1].max(0);
        let z0 = c0[2].max(0);
        let x1 = c1[0].min(self.dims[0] as i32 - 1);
        let y1 = c1[1].min(self.dims[1] as i32 - 1);
        let z1 = c1[2].min(self.dims[2] as i32 - 1);
        for z in z0..=z1 {
            for y in y0..=y1 {
                for x in x0..=x1 {
                    self.stamp_cell(x, y, z, occ, rgb);
                }
            }
        }
    }

    /// Voxelizes the active `World` (tilemap + entities + `.vox` models + point lights) into the 3D GI grid.
    pub fn voxelize_world(&mut self, world: &World, xforms: &BTreeMap<u32, WorldTransform>) {
        self.clear();
        let cfg = &world.style.voxel_gi;
        let em_boost = cfg.emissive_boost.clamp(0.1, 16.0);
        let vox_size_m = world.style.scale.voxel_world_size();

        // 1. Tilemap occupancy & lava emission
        let tm = &world.tilemap;
        for gy in 0..tm.height {
            for gx in 0..tm.width {
                let idx = (gy * tm.width + gx) as usize;
                let tile = tm.tiles[idx];
                if tile == 0 {
                    continue;
                }
                let h = if tile == 4 || tile == 6 {
                    0.16
                } else {
                    (tm.heights[idx].max(1) as f32) * 0.35
                };
                let (occ, rgb) = match tile {
                    1 => (1, [0.44, 0.48, 0.54]),
                    2 => (1, [0.26, 0.54, 0.31]),
                    3 => (1, [0.58, 0.40, 0.24]),
                    4 => (1, [0.14, 0.44, 0.62]),
                    5 => (1, [0.34, 0.37, 0.45]),
                    6 => (2, [0.95 * em_boost, 0.38 * em_boost, 0.12 * em_boost]),
                    7 => (1, [0.78, 0.70, 0.49]),
                    _ => (1, [0.5, 0.5, 0.5]),
                };
                self.stamp_world_box(
                    [gx as f32, 0.0, gy as f32],
                    [gx as f32 + 0.99, h, gy as f32 + 0.99],
                    occ,
                    rgb,
                );
            }
        }

        // 2. Entities (custom `.vox` models or prefab volumes)
        for ent in &world.entities {
            if !ent.active {
                continue;
            }
            let wt = xforms
                .get(&ent.id)
                .copied()
                .unwrap_or_else(|| WorldTransform::from_entity(ent));
            let scale = wt.scale.clamp(0.3, 3.0);
            if let Some(model) = world.resolve_entity_vox(ent) {
                let rot = wt.quat();
                let step = (model.voxels.len() / 2048).max(1);
                let cell_m = vox_size_m * scale;
                for v in model.voxels.iter().step_by(step) {
                    if v.color[3] == 0 || v.material == MaterialType::Glass {
                        continue;
                    }
                    let local = Vec3::new(
                        (v.x as f32 + 0.5 - model.pivot[0]) * cell_m,
                        (v.y as f32 + 0.5 - model.pivot[1]) * cell_m,
                        (v.z as f32 + 0.5 - model.pivot[2]) * cell_m,
                    );
                    let wp = Vec3::from_array(wt.pos) + rot * local;
                    let c = self.world_to_cell(wp.x, wp.y, wp.z);
                    let is_em = v.material == MaterialType::Emissive || v.emissive > 0;
                    let base = [
                        v.color[0] as f32 / 255.0,
                        v.color[1] as f32 / 255.0,
                        v.color[2] as f32 / 255.0,
                    ];
                    if is_em {
                        let e_scale = em_boost * (0.5 + (v.emissive.max(128) as f32 / 255.0));
                        self.stamp_cell(
                            c[0],
                            c[1],
                            c[2],
                            2,
                            [base[0] * e_scale, base[1] * e_scale, base[2] * e_scale],
                        );
                    } else {
                        self.stamp_cell(c[0], c[1], c[2], 1, base);
                    }
                }
            } else {
                let r = ent.radius.max(0.32) * scale;
                let h = 1.2 * scale;
                let occ = if ent.emissive > 0.35 { 2 } else { 1 };
                let rgb = if occ == 2 {
                    [
                        ent.color[0] * em_boost,
                        ent.color[1] * em_boost,
                        ent.color[2] * em_boost,
                    ]
                } else {
                    ent.color
                };
                self.stamp_world_box(
                    [wt.pos[0] - r, wt.pos[1], wt.pos[2] - r],
                    [wt.pos[0] + r, wt.pos[1] + h, wt.pos[2] + r],
                    occ,
                    rgb,
                );
            }
        }

        // 3. Point lights as emissive lantern voxels
        for light in &world.lights {
            let c = self.world_to_cell(light.pos[0], light.pos[1], light.pos[2]);
            let boost = light.intensity.max(0.2) * em_boost;
            self.stamp_cell(
                c[0],
                c[1],
                c[2],
                2,
                [
                    light.color[0] * boost,
                    light.color[1] * boost,
                    light.color[2] * boost,
                ],
            );
        }
    }

    pub fn pack_emissive_rgba16f(&self, out: &mut Vec<u16>) {
        out.resize(self.color_rgb.len() * 4, 0);
        for (i, rgb) in self.color_rgb.iter().enumerate() {
            let off = i * 4;
            out[off] = f32_to_f16(rgb[0]);
            out[off + 1] = f32_to_f16(rgb[1]);
            out[off + 2] = f32_to_f16(rgb[2]);
            out[off + 3] = f32_to_f16(if self.occ[i] > 0 { 1.0 } else { 0.0 });
        }
    }
}

/// IEEE-754 binary32 -> binary16 conversion for uploading `Rgba16Float` 3D textures.
pub fn f32_to_f16(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xFF) as i32;
    let frac = bits & 0x007F_FFFF;
    if exp == 255 {
        return sign | 0x7C00 | if frac != 0 { 1 } else { 0 };
    }
    let new_exp = exp - 127 + 15;
    if new_exp >= 31 {
        return sign | 0x7C00;
    }
    if new_exp <= 0 {
        if new_exp < -10 {
            return sign;
        }
        let mant = (frac | 0x0080_0000) >> (14 - new_exp);
        return sign | ((mant + 1) >> 1) as u16;
    }
    sign | ((new_exp as u16) << 10) | ((frac + 0x1000) >> 13) as u16
}

fn gi_ray_dir_cpu(idx: u32) -> Vec3 {
    let v = match idx % 14 {
        0 => Vec3::new(1.0, 0.35, 0.0),
        1 => Vec3::new(-1.0, 0.35, 0.0),
        2 => Vec3::new(0.0, 0.35, 1.0),
        3 => Vec3::new(0.0, 0.35, -1.0),
        4 => Vec3::new(0.7, 0.65, 0.7),
        5 => Vec3::new(-0.7, 0.65, 0.7),
        6 => Vec3::new(0.7, 0.65, -0.7),
        7 => Vec3::new(-0.7, 0.65, -0.7),
        8 => Vec3::new(0.0, 1.0, 0.0),
        9 => Vec3::new(0.85, -0.25, 0.45),
        10 => Vec3::new(-0.85, -0.25, 0.45),
        11 => Vec3::new(0.45, -0.25, -0.85),
        12 => Vec3::new(-0.45, -0.25, -0.85),
        _ => Vec3::new(0.0, -0.95, 0.3),
    };
    v.normalize()
}

fn trace_voxel_dda_cpu(
    grid: &VoxelGiCpuGrid,
    origin: [i32; 3],
    dir: Vec3,
    max_steps: u32,
) -> Option<(u32, [i32; 3], f32)> {
    let eps = 1e-5f32;
    let sx = if dir.x.abs() < eps { eps } else { dir.x };
    let sy = if dir.y.abs() < eps { eps } else { dir.y };
    let sz = if dir.z.abs() < eps { eps } else { dir.z };

    let step = [
        if sx > 0.0 { 1 } else { -1 },
        if sy > 0.0 { 1 } else { -1 },
        if sz > 0.0 { 1 } else { -1 },
    ];
    let t_delta = [(1.0 / sx).abs(), (1.0 / sy).abs(), (1.0 / sz).abs()];
    let mut t_max = [t_delta[0] * 0.5, t_delta[1] * 0.5, t_delta[2] * 0.5];
    let mut cell = origin;

    for _ in 0..max_steps {
        let dist;
        if t_max[0] <= t_max[1] && t_max[0] <= t_max[2] {
            dist = t_max[0];
            t_max[0] += t_delta[0];
            cell[0] += step[0];
        } else if t_max[1] <= t_max[2] {
            dist = t_max[1];
            t_max[1] += t_delta[1];
            cell[1] += step[1];
        } else {
            dist = t_max[2];
            t_max[2] += t_delta[2];
            cell[2] += step[2];
        }
        let idx = grid.index(cell[0], cell[1], cell[2])?;
        let occ = grid.occ[idx];
        if occ > 0 {
            return Some((occ, cell, dist.max(0.5)));
        }
    }
    None
}

/// Exact CPU reference of `cs_voxel_gi` (returns `[r, g, b, sun_vis]`) for deterministic tests.
pub fn eval_voxel_gi_cell_cpu(
    grid: &VoxelGiCpuGrid,
    cfg: &VoxelGiConfig,
    sun_dir: Vec3,
    night: f32,
    cell: [i32; 3],
) -> [f32; 4] {
    let Some(idx) = grid.index(cell[0], cell[1], cell[2]) else {
        return [0.0, 0.0, 0.0, 1.0];
    };
    if grid.occ[idx] == 2 {
        let c = grid.color_rgb[idx];
        return [c[0], c[1], c[2], 1.0];
    }
    let max_steps = (cfg.max_ray_steps as u32).max(4);
    let ray_count = (cfg.ray_count as u32).clamp(4, 14);
    let sun_dir = sun_dir.normalize_or_zero();
    let shadow_strength = cfg.soft_shadow_strength.clamp(0.0, 1.0);

    let mut sun_vis = 1.0f32;
    if let Some((occ, _, dist_vox)) = trace_voxel_dda_cpu(grid, cell, sun_dir, max_steps) {
        if occ == 1 {
            let penumbra = (dist_vox / max_steps as f32).clamp(0.0, 0.45);
            sun_vis = (1.0 - shadow_strength) * (1.0 - penumbra * 0.35) + penumbra * 0.35;
        }
    }

    let sky_scale = 1.0 - night * 0.72;
    let sky = Vec3::from_array(cfg.sky_ambient) * sky_scale;
    let mut accum = Vec3::ZERO;
    for r in 0..ray_count {
        let rdir = gi_ray_dir_cpu(r);
        if let Some((occ, hit_cell, dist_vox)) = trace_voxel_dda_cpu(grid, cell, rdir, max_steps) {
            let wd = dist_vox * grid.voxel_size;
            let atten = 1.0 / (1.0 + wd * wd * 0.45);
            if occ == 2 {
                if let Some(hidx) = grid.index(hit_cell[0], hit_cell[1], hit_cell[2]) {
                    accum += Vec3::from_array(grid.color_rgb[hidx]) * atten * 2.2;
                }
            }
        } else {
            let sky_w = (rdir.y * 0.65 + 0.35).max(0.0);
            accum += sky * sky_w;
        }
    }
    let avg = (accum / ray_count as f32) * cfg.gi_intensity;
    [avg.x, avg.y, avg.z, sun_vis]
}

/// GPU resources & Compute dispatch for Pass 0 Voxel GI.
pub struct VoxelGiPass {
    pipeline: wgpu::ComputePipeline,
    bgl: wgpu::BindGroupLayout,
    uniform_buf_b0: wgpu::Buffer,
    uniform_buf_b1: wgpu::Buffer,
    occ_tex: wgpu::Texture,
    pub(crate) occ_view: wgpu::TextureView,
    emissive_tex: wgpu::Texture,
    radiance_a: wgpu::Texture,
    radiance_b: wgpu::Texture,
    pub radiance_view: wgpu::TextureView,
    bg_bounce0: wgpu::BindGroup,
    bg_bounce1: wgpu::BindGroup,
    cpu_grid: VoxelGiCpuGrid,
    emissive_f16_scratch: Vec<u16>,
    last_origin: [f32; 3],
    last_voxel_size: f32,
    active_dims: [u32; 3],
    last_gi_signature: Option<u64>,
}

impl VoxelGiPass {
    pub fn new(device: &wgpu::Device, initial_dims: [u32; 3], voxel_size: f32) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pppixel_voxel_gi_cs"),
            source: wgpu::ShaderSource::Wgsl(include_str!("voxel_gi.wgsl").into()),
        });
        let bgl = create_gi_bgl(device);
        let pipeline = create_gi_pipeline(device, &bgl, &shader);
        let uniform_buf_b0 = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("voxel_gi_uniforms_b0"),
            contents: bytemuck::bytes_of(&VoxelGiUniforms::zeroed()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let uniform_buf_b1 = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("voxel_gi_uniforms_b1"),
            contents: bytemuck::bytes_of(&VoxelGiUniforms::zeroed()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let dims = clamp_gi_dims(initial_dims);
        let (occ_tex, emissive_tex, radiance_a, radiance_b, radiance_view, bg_bounce0, bg_bounce1) =
            create_gi_textures_and_bgs(device, &bgl, &uniform_buf_b0, &uniform_buf_b1, dims);
        let occ_view = occ_tex.create_view(&Default::default());
        let cpu_grid = VoxelGiCpuGrid::new(dims, [0.0; 3], voxel_size);

        Self {
            pipeline,
            bgl,
            uniform_buf_b0,
            uniform_buf_b1,
            occ_tex,
            occ_view,
            emissive_tex,
            radiance_a,
            radiance_b,
            radiance_view,
            bg_bounce0,
            bg_bounce1,
            cpu_grid,
            emissive_f16_scratch: Vec::new(),
            last_origin: [0.0; 3],
            last_voxel_size: voxel_size.max(0.05),
            active_dims: dims,
            last_gi_signature: None,
        }
    }

    pub fn reload_shader(&mut self, device: &wgpu::Device, wgsl_src: &str) -> Result<(), String> {
        crate::validate_wgsl_source("voxel_gi.wgsl", wgsl_src)?;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pppixel_voxel_gi_cs_reloaded"),
            source: wgpu::ShaderSource::Wgsl(wgsl_src.into()),
        });
        self.pipeline = create_gi_pipeline(device, &self.bgl, &shader);
        self.last_gi_signature = None;
        Ok(())
    }

    pub fn grid_origin_and_size(&self) -> ([f32; 3], f32, [u32; 3]) {
        (self.last_origin, self.last_voxel_size, self.active_dims)
    }

    /// Updates the 3D scene voxel volume and encodes Pass 0 Compute dispatch (1-2 bounces).
    /// Returns `true` if the underlying 3D textures were recreated (so Resolve bind group must rebind).
    pub fn execute(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        world: &World,
        xforms: &BTreeMap<u32, WorldTransform>,
        sun_dir: Vec3,
    ) -> bool {
        let cfg = &world.style.voxel_gi;
        // Keep interactive compute budget crisp: cap grid dims to 64x32x64 for real-time 60Hz dispatch
        // while honoring smaller user-specified dims.
        let target_dims = [
            cfg.grid_dims[0].clamp(16, 64),
            cfg.grid_dims[1].clamp(16, 32),
            cfg.grid_dims[2].clamp(16, 64),
        ];
        let voxel_size = cfg.voxel_size_meters.clamp(0.1, 2.0);
        let mut resized = false;
        if self.active_dims != target_dims {
            let (occ, em, ra, rb, rv, bg0, bg1) =
                create_gi_textures_and_bgs(device, &self.bgl, &self.uniform_buf_b0, &self.uniform_buf_b1, target_dims);
            self.occ_tex = occ;
            self.occ_view = self.occ_tex.create_view(&Default::default());
            self.emissive_tex = em;
            self.radiance_a = ra;
            self.radiance_b = rb;
            self.radiance_view = rv;
            self.bg_bounce0 = bg0;
            self.bg_bounce1 = bg1;
            self.active_dims = target_dims;
            self.cpu_grid = VoxelGiCpuGrid::new(target_dims, [0.0; 3], voxel_size);
            resized = true;
        }

        let focus = world.focus_position_xz();
        let snapped_x = (focus[0] / voxel_size).floor() * voxel_size
            - (target_dims[0] as f32 * 0.5) * voxel_size;
        let snapped_y = -voxel_size;
        let snapped_z = (focus[1] / voxel_size).floor() * voxel_size
            - (target_dims[2] as f32 * 0.5) * voxel_size;
        let origin = [snapped_x, snapped_y, snapped_z];
        self.last_origin = origin;
        self.last_voxel_size = voxel_size;

        if !cfg.enabled {
            return resized;
        }

        let gi_sig = compute_gi_scene_signature(world, xforms, origin, target_dims, voxel_size, sun_dir);
        if !resized && self.last_gi_signature == Some(gi_sig) {
            return false;
        }
        self.last_gi_signature = Some(gi_sig);

        self.cpu_grid.origin = origin;
        self.cpu_grid.voxel_size = voxel_size;
        self.cpu_grid.voxelize_world(world, xforms);
        self.cpu_grid.pack_emissive_rgba16f(&mut self.emissive_f16_scratch);

        let extent = wgpu::Extent3d {
            width: target_dims[0],
            height: target_dims[1],
            depth_or_array_layers: target_dims[2],
        };
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.occ_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&self.cpu_grid.occ),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(target_dims[0] * 4),
                rows_per_image: Some(target_dims[1]),
            },
            extent,
        );
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.emissive_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&self.emissive_f16_scratch),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(target_dims[0] * 8),
                rows_per_image: Some(target_dims[1]),
            },
            extent,
        );

        let bounces = cfg.bounces.clamp(1, 2);
        let wg_x = (target_dims[0] + 3) / 4;
        let wg_y = (target_dims[1] + 3) / 4;
        let wg_z = (target_dims[2] + 3) / 4;

        let uni0 = VoxelGiUniforms {
            grid_dims_steps: [
                target_dims[0],
                target_dims[1],
                target_dims[2],
                (cfg.max_ray_steps as u32).clamp(8, 64),
            ],
            origin_voxel_size: [origin[0], origin[1], origin[2], voxel_size],
            sun_dir_shadow: [sun_dir.x, sun_dir.y, sun_dir.z, cfg.soft_shadow_strength],
            sky_ambient_intensity: [
                cfg.sky_ambient[0],
                cfg.sky_ambient[1],
                cfg.sky_ambient[2],
                cfg.gi_intensity,
            ],
            params: [
                cfg.emissive_boost,
                cfg.ray_count.clamp(4, 14) as f32,
                0.0,
                world.settings.night,
            ],
        };
        queue.write_buffer(&self.uniform_buf_b0, 0, bytemuck::bytes_of(&uni0));

        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("pass0_voxel_gi_bounce0"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bg_bounce0, &[]);
            pass.dispatch_workgroups(wg_x, wg_y, wg_z);
        }

        if bounces >= 2 {
            let mut uni1 = uni0;
            uni1.params[2] = 1.0;
            queue.write_buffer(&self.uniform_buf_b1, 0, bytemuck::bytes_of(&uni1));
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("pass0_voxel_gi_bounce1"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &self.bg_bounce1, &[]);
                pass.dispatch_workgroups(wg_x, wg_y, wg_z);
            }
            encoder.copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.radiance_b,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyTextureInfo {
                    texture: &self.radiance_a,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                extent,
            );
        }

        resized
    }
}

fn clamp_gi_dims(dims: [u32; 3]) -> [u32; 3] {
    [
        dims[0].clamp(16, 64),
        dims[1].clamp(16, 32),
        dims[2].clamp(16, 64),
    ]
}

fn fnv1a_u64(mut hash: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
    }
    hash
}

fn compute_gi_scene_signature(
    world: &World,
    xforms: &BTreeMap<u32, WorldTransform>,
    origin: [f32; 3],
    dims: [u32; 3],
    voxel_size: f32,
    sun_dir: Vec3,
) -> u64 {
    let cfg = &world.style.voxel_gi;
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for d in dims {
        h = fnv1a_u64(h, &d.to_le_bytes());
    }
    for v in origin {
        h = fnv1a_u64(h, &v.to_bits().to_le_bytes());
    }
    h = fnv1a_u64(h, &voxel_size.to_bits().to_le_bytes());
    h = fnv1a_u64(h, &[cfg.bounces, cfg.ray_count]);
    h = fnv1a_u64(h, &cfg.max_ray_steps.to_le_bytes());
    h = fnv1a_u64(h, &cfg.gi_intensity.to_bits().to_le_bytes());
    h = fnv1a_u64(h, &cfg.emissive_boost.to_bits().to_le_bytes());
    h = fnv1a_u64(h, &cfg.soft_shadow_strength.to_bits().to_le_bytes());
    for c in cfg.sky_ambient {
        h = fnv1a_u64(h, &c.to_bits().to_le_bytes());
    }
    for s in [sun_dir.x, sun_dir.y, sun_dir.z, world.settings.night] {
        h = fnv1a_u64(h, &s.to_bits().to_le_bytes());
    }
    h = fnv1a_u64(h, &world.tilemap.revision.to_le_bytes());
    h = fnv1a_u64(h, &world.asset_revision.to_le_bytes());
    h = fnv1a_u64(h, &world.style.scale.vox_per_meter.to_bits().to_le_bytes());
    for l in &world.lights {
        h = fnv1a_u64(h, &l.id.to_le_bytes());
        for v in [
            l.pos[0], l.pos[1], l.pos[2], l.radius, l.intensity, l.color[0], l.color[1], l.color[2],
        ] {
            h = fnv1a_u64(h, &v.to_bits().to_le_bytes());
        }
    }
    for ent in &world.entities {
        if !ent.active {
            continue;
        }
        h = fnv1a_u64(h, &ent.id.to_le_bytes());
        if let Some(wt) = xforms.get(&ent.id) {
            for v in [
                wt.pos[0],
                wt.pos[1],
                wt.pos[2],
                wt.yaw_deg,
                wt.pitch_deg,
                wt.roll_deg,
                wt.scale,
                ent.emissive,
            ] {
                h = fnv1a_u64(h, &v.to_bits().to_le_bytes());
            }
        }
    }
    h
}

fn create_gi_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("voxel_gi_bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Uint,
                    view_dimension: wgpu::TextureViewDimension::D3,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D3,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D3,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 4,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::StorageTexture {
                    access: wgpu::StorageTextureAccess::WriteOnly,
                    format: wgpu::TextureFormat::Rgba16Float,
                    view_dimension: wgpu::TextureViewDimension::D3,
                },
                count: None,
            },
        ],
    })
}

fn create_gi_pipeline(
    device: &wgpu::Device,
    bgl: &wgpu::BindGroupLayout,
    shader: &wgpu::ShaderModule,
) -> wgpu::ComputePipeline {
    let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("voxel_gi_pl"),
        bind_group_layouts: &[bgl],
        push_constant_ranges: &[],
    });
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("pass0_voxel_gi_pipeline"),
        layout: Some(&pl),
        module: shader,
        entry_point: Some("cs_voxel_gi"),
        compilation_options: Default::default(),
        cache: None,
    })
}

fn create_gi_textures_and_bgs(
    device: &wgpu::Device,
    bgl: &wgpu::BindGroupLayout,
    uniform_buf_b0: &wgpu::Buffer,
    uniform_buf_b1: &wgpu::Buffer,
    dims: [u32; 3],
) -> (
    wgpu::Texture,
    wgpu::Texture,
    wgpu::Texture,
    wgpu::Texture,
    wgpu::TextureView,
    wgpu::BindGroup,
    wgpu::BindGroup,
) {
    let extent = wgpu::Extent3d {
        width: dims[0],
        height: dims[1],
        depth_or_array_layers: dims[2],
    };
    let occ_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("voxel_gi_occ_r32u"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::R32Uint,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let emissive_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("voxel_gi_emissive_rgba16f"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let radiance_a = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("voxel_gi_radiance_a"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::STORAGE_BINDING
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let radiance_b = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("voxel_gi_radiance_b"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::STORAGE_BINDING
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });

    let occ_view = occ_tex.create_view(&Default::default());
    let em_view = emissive_tex.create_view(&Default::default());
    let rad_a_view = radiance_a.create_view(&Default::default());
    let rad_b_view = radiance_b.create_view(&Default::default());

    let bg_bounce0 = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("voxel_gi_bg_bounce0"),
        layout: bgl,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: uniform_buf_b0.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&occ_view) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&em_view) },
            wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&rad_b_view) },
            wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(&rad_a_view) },
        ],
    });
    let bg_bounce1 = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("voxel_gi_bg_bounce1"),
        layout: bgl,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: uniform_buf_b1.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&occ_view) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&em_view) },
            wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&rad_a_view) },
            wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(&rad_b_view) },
        ],
    });

    (occ_tex, emissive_tex, radiance_a, radiance_b, rad_a_view, bg_bounce0, bg_bounce1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voxel_gi_emissive_lantern_bleeds_warm_color_and_wall_casts_dda_shadow() {
        let mut grid = VoxelGiCpuGrid::new([24, 16, 24], [0.0, 0.0, 0.0], 0.25);
        // Place an orange emissive lantern along ray 0 (+X, +0.35Y) from receiver cell (6, 4, 12)
        // Wait: stamp a 2x2x2 lantern cluster at x=10..12, y=5..7, z=11..13 so rays cleanly hit it!
        for z in 11..=13 {
            for y in 5..=7 {
                for x in 10..=11 {
                    grid.stamp_cell(x, y, z, 2, [2.6, 1.4, 0.3]);
                }
            }
        }
        // Stamp a solid roof/wall occluding the sun directly above cell (4, 4, 4)
        for z in 2..=6 {
            for x in 2..=6 {
                grid.stamp_cell(x, 8, z, 1, [0.5, 0.5, 0.5]);
            }
        }

        let cfg = VoxelGiConfig {
            enabled: true,
            ray_count: 14,
            max_ray_steps: 24,
            gi_intensity: 1.0,
            soft_shadow_strength: 0.7,
            sky_ambient: [0.1, 0.12, 0.2],
            ..Default::default()
        };
        let sun_dir = Vec3::new(0.0, 1.0, 0.0);

        let near_lantern = eval_voxel_gi_cell_cpu(&grid, &cfg, sun_dir, 0.85, [8, 5, 12]);
        let far_dark = eval_voxel_gi_cell_cpu(&grid, &cfg, sun_dir, 0.85, [2, 5, 2]);
        assert!(
            near_lantern[0] > far_dark[0] * 2.0,
            "expected warm red GI bleed near lantern ({:?}) >> far cell ({:?})",
            near_lantern,
            far_dark
        );
        assert!(
            near_lantern[0] > near_lantern[2] * 1.5,
            "expected warm lantern bleed R > B: {:?}",
            near_lantern
        );

        let under_roof = eval_voxel_gi_cell_cpu(&grid, &cfg, sun_dir, 0.0, [4, 4, 4]);
        let open_sky = eval_voxel_gi_cell_cpu(&grid, &cfg, sun_dir, 0.0, [20, 4, 20]);
        assert!(
            under_roof[3] < open_sky[3] - 0.3,
            "expected DDA shadow under roof ({}) < open sky ({})",
            under_roof[3],
            open_sky[3]
        );
    }
}
