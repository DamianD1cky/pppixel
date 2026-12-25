use bytemuck::{Pod, Zeroable};
use pppixel_core::{
    AssetRegistry, CompiledTileSet, Facing8, MultiLayerTileMap, SimWorld, SurfaceEncoding,
    ViewportTransform, WorldPos25D, CHUNK_SIZE,
};

use crate::atlas_gpu::GpuAtlasManager;
use crate::gbuffer::{
    pack_entity_id, StageGBuffer, LAYER_TAG_BODY, LAYER_TAG_CANOPY, LAYER_TAG_DECAL,
    LAYER_TAG_GROUND,
};

pub const INSTANCE_FLAG_DIRECT_RGBA8: u32 = 1 << 0;
pub const INSTANCE_FLAG_FLIP_X: u32 = 1 << 1;
pub const INSTANCE_FLAG_HIT_FLASH: u32 = 1 << 2;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct SpriteInstanceGpu {
    pub stage_rect: [f32; 4],
    pub atlas_rect: [u32; 4],
    pub page_enc_flags_id: [u32; 4],
    pub depth_params: [f32; 4],
}

impl SpriteInstanceGpu {
    pub fn vertex_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRS: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
            0 => Float32x4,
            1 => Uint32x4,
            2 => Uint32x4,
            3 => Float32x4,
        ];
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &ATTRS,
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct ReliefUniforms {
    stage_size_ymin_ymax: [f32; 4],
}

#[derive(Debug, Default)]
pub struct FrameDrawBatch {
    pub relief_instances: Vec<SpriteInstanceGpu>,
    pub canopy_instances: Vec<SpriteInstanceGpu>,
    pub player_body_instance: Option<SpriteInstanceGpu>,
    pub player_stage_pos: Option<[f32; 2]>,
    pub player_depth: f32,
    pub y_min: f32,
    pub y_max: f32,
    pub culled_chunks: u32,
}

pub fn compute_body_band_depth(
    y_world: f32,
    world_height: f32,
    y_min: f32,
    y_max: f32,
    depth_bias: f32,
) -> f32 {
    let span = (y_max - y_min).max(1.0);
    let y_norm = ((y_world - y_min) / span).clamp(0.0, 1.0);
    let z_bias = (world_height * 0.002).clamp(0.0, 0.08);
    (0.02 + (1.0 - y_norm) * 0.70 - z_bias + depth_bias).clamp(0.01, 0.77)
}

fn layer_sort_rank(packed_id: u32) -> u8 {
    match (packed_id >> 24) as u8 {
        LAYER_TAG_CANOPY => 0,
        LAYER_TAG_BODY => 1,
        LAYER_TAG_DECAL => 2,
        _ => 3,
    }
}

impl FrameDrawBatch {
    /// Builds frustum-culled TileMap + front-to-back Y-sorted Entity draw batches for Pass 1 & Pass 2.
    pub fn build(
        viewport: &ViewportTransform,
        tilemap: &MultiLayerTileMap,
        tileset: Option<&CompiledTileSet>,
        sim: &SimWorld,
        registry: &AssetRegistry,
        atlas: &GpuAtlasManager,
    ) -> Self {
        let [stage_w, stage_h] = viewport.camera.stage_tex_size;
        let top_left = viewport.stage_px_to_world_at_z(glam::Vec2::new(-32.0, -64.0), 0.0);
        let bot_right = viewport.stage_px_to_world_at_z(
            glam::Vec2::new(stage_w as f32 + 32.0, stage_h as f32 + 96.0),
            0.0,
        );
        let y_min = top_left.y.min(bot_right.y) - 4.0;
        let y_max = top_left.y.max(bot_right.y) + 4.0;
        let x_min = top_left.x.min(bot_right.x) - 2.0;
        let x_max = top_left.x.max(bot_right.x) + 2.0;

        let mut batch = Self {
            y_min,
            y_max,
            ..Default::default()
        };

        // 1. TileMap Chunk frustum culling + Ground/Decal/Body/Overhang emission.
        if let Some(ts) = tileset {
            if let Some(page_map) = atlas.mapping_for_page(ts.atlas_rect.page) {
                let enc_flag = if page_map.encoding == SurfaceEncoding::DirectRgba8 {
                    INSTANCE_FLAG_DIRECT_RGBA8
                } else {
                    0
                };
                let tile_sz = tilemap.tile_world_size.max(0.01);
                let chunk_world = (CHUNK_SIZE as f32) * tile_sz;
                let ground_h_scale = registry
                    .get_by_key(&ts.key)
                    .ok()
                    .map(|(_, a)| a.body.height_scale)
                    .unwrap_or(0.04);

                for (&(cx, cy), chunk) in &tilemap.chunks {
                    let cw_x0 = (cx as f32) * chunk_world;
                    let cw_y0 = (cy as f32) * chunk_world;
                    if cw_x0 + chunk_world < x_min
                        || cw_x0 > x_max
                        || cw_y0 + chunk_world < y_min
                        || cw_y0 > y_max
                    {
                        batch.culled_chunks += 1;
                        continue;
                    }

                    for ly in 0..CHUNK_SIZE {
                        for lx in 0..CHUNK_SIZE {
                            let tx = cx * (CHUNK_SIZE as i32) + (lx as i32);
                            let ty = cy * (CHUNK_SIZE as i32) + (ly as i32);
                            if !tilemap.in_bounds(tx, ty) {
                                continue;
                            }
                            let idx = ly * CHUNK_SIZE + lx;
                            let elev = chunk.elevation_dm[idx] as f32 * 0.1;
                            let wx = (tx as f32 + 0.5) * tile_sz;
                            let wy = (ty as f32 + 0.5) * tile_sz;
                            let stage_center =
                                viewport.world_to_stage_px(WorldPos25D::new(wx, wy, elev));
                            let tw = ts.tile_width as f32;
                            let th = ts.tile_height as f32;
                            let sx = (stage_center.x - tw * 0.5).floor();
                            let sy = (stage_center.y - th * 0.5).floor();

                            let emit_tile = |tid: u16,
                                             layer_tag: u8,
                                             height_scale: f32,
                                             depth_bias: f32|
                             -> Option<SpriteInstanceGpu> {
                                if tid == 0 {
                                    return None;
                                }
                                let zero_idx = (tid - 1) as u32;
                                if zero_idx >= ts.tile_count || ts.columns == 0 {
                                    return None;
                                }
                                let col = zero_idx % ts.columns;
                                let row = zero_idx / ts.columns;
                                let ax = ts.atlas_rect.x + col * ts.tile_width;
                                let ay = ts.atlas_rect.y + row * ts.tile_height;
                                Some(SpriteInstanceGpu {
                                    stage_rect: [sx, sy, tw, th],
                                    atlas_rect: [ax, ay, ts.tile_width, ts.tile_height],
                                    page_enc_flags_id: [
                                        page_map.color_layer,
                                        page_map.common_layer,
                                        enc_flag,
                                        pack_entity_id(layer_tag, 0),
                                    ],
                                    depth_params: [elev, height_scale, wy, depth_bias],
                                })
                            };

                            if let Some(inst) =
                                emit_tile(chunk.ground[idx], LAYER_TAG_GROUND, ground_h_scale, 0.0)
                            {
                                batch.relief_instances.push(inst);
                            }
                            if let Some(inst) =
                                emit_tile(chunk.decal[idx], LAYER_TAG_DECAL, ground_h_scale, 0.0)
                            {
                                batch.relief_instances.push(inst);
                            }
                            if let Some(inst) =
                                emit_tile(chunk.body[idx], LAYER_TAG_BODY, 1.5, 0.0)
                            {
                                batch.relief_instances.push(inst);
                            }
                            if let Some(inst) =
                                emit_tile(chunk.overhang[idx], LAYER_TAG_CANOPY, 2.5, -0.001)
                            {
                                batch.canopy_instances.push(inst);
                            }
                        }
                    }
                }
            }
        }

        // 2. Active simulation entities (body -> Pass 1, canopy -> Pass 2).
        for (&stable_id, &eid) in &sim.stable_index {
            let Some(ent) = sim.entities.get(eid) else {
                continue;
            };
            if !ent.active {
                continue;
            }
            let asset = ent
                .asset_id
                .and_then(|aid| registry.assets.get(aid))
                .or_else(|| registry.get_by_key(&ent.asset_key).ok().map(|(_, a)| a));
            let Some(asset) = asset else {
                continue;
            };
            let anim = sim.anim_states.get(eid);
            let hit_flash = anim.is_some_and(|a| a.hit_flash_frames > 0);
            let facing = ent.facing;
            let anim_key = anim
                .and_then(|fsm| fsm.anim_set_key.as_deref())
                .unwrap_or(&ent.asset_key);
            let active_anim_frame = anim.and_then(|fsm| {
                registry
                    .anim_sets
                    .get(anim_key)
                    .and_then(|set| set.clips.get(&fsm.clip))
                    .and_then(|clip| clip.track_for(fsm.facing))
                    .and_then(|track| {
                        if track.is_empty() {
                            None
                        } else {
                            Some(&track[fsm.frame_index.min(track.len() - 1)])
                        }
                    })
            });
            let (body_rect, body_pivot, flip_x) = if let Some(frame) = active_anim_frame {
                let west = matches!(
                    facing,
                    Facing8::West | Facing8::NorthWest | Facing8::SouthWest
                );
                let has_explicit_facing_track = registry
                    .anim_sets
                    .get(anim_key)
                    .and_then(|s| anim.and_then(|a| s.clips.get(&a.clip)))
                    .is_some_and(|c| c.tracks.contains_key(&facing));
                let fx = if has_explicit_facing_track {
                    frame.flip_x
                } else {
                    frame.flip_x ^ west
                };
                (frame.atlas_rect, frame.pivot_px, fx)
            } else {
                (
                    asset.body.atlas_rect,
                    asset.body.pivot_px,
                    matches!(
                        facing,
                        Facing8::West | Facing8::NorthWest | Facing8::SouthWest
                    ),
                )
            };

            let stage_anchor = viewport.world_to_stage_px(ent.pos);

            // Body sub-mesh
            if let Some(page_map) = atlas.mapping_for_page(body_rect.page) {
                let mut flags = if page_map.encoding == SurfaceEncoding::DirectRgba8 {
                    INSTANCE_FLAG_DIRECT_RGBA8
                } else {
                    0
                };
                if flip_x {
                    flags |= INSTANCE_FLAG_FLIP_X;
                }
                if hit_flash {
                    flags |= INSTANCE_FLAG_HIT_FLASH;
                }
                let rect = body_rect;
                let sx = (stage_anchor.x - body_pivot[0]).floor();
                let sy = (stage_anchor.y - body_pivot[1]).floor();
                let w = rect.width as f32;
                let h = rect.height as f32;

                if sx + w >= -2.0
                    && sx <= stage_w as f32 + 2.0
                    && sy + h >= -2.0
                    && sy <= stage_h as f32 + 2.0
                {
                    let packed_id = pack_entity_id(LAYER_TAG_BODY, stable_id);
                    let inst = SpriteInstanceGpu {
                        stage_rect: [sx, sy, w, h],
                        atlas_rect: [rect.x, rect.y, rect.width, rect.height],
                        page_enc_flags_id: [
                            page_map.color_layer,
                            page_map.common_layer,
                            flags,
                            packed_id,
                        ],
                        depth_params: [ent.pos.z, asset.body.height_scale, ent.pos.y, 0.0],
                    };
                    if ent.is_player {
                        batch.player_body_instance = Some(inst);
                        batch.player_stage_pos = Some([
                            sx + w * 0.5,
                            sy + h * 0.45,
                        ]);
                        batch.player_depth = compute_body_band_depth(
                            ent.pos.y,
                            ent.pos.z + asset.body.height_scale * 0.5,
                            y_min,
                            y_max,
                            0.0,
                        );
                    }
                    batch.relief_instances.push(inst);
                }
            }

            // Canopy sub-mesh
            if let Some(canopy) = &asset.canopy {
                if let Some(page_map) = atlas.mapping_for_page(canopy.atlas_rect.page) {
                    let mut flags = if page_map.encoding == SurfaceEncoding::DirectRgba8 {
                        INSTANCE_FLAG_DIRECT_RGBA8
                    } else {
                        0
                    };
                    if flip_x {
                        flags |= INSTANCE_FLAG_FLIP_X;
                    }
                    if hit_flash {
                        flags |= INSTANCE_FLAG_HIT_FLASH;
                    }
                    let rect = canopy.atlas_rect;
                    let sx = (stage_anchor.x - canopy.pivot_px[0]).floor();
                    let sy = (stage_anchor.y - canopy.pivot_px[1]).floor();
                    let w = rect.width as f32;
                    let h = rect.height as f32;

                    if sx + w >= -2.0
                        && sx <= stage_w as f32 + 2.0
                        && sy + h >= -2.0
                        && sy <= stage_h as f32 + 2.0
                    {
                        batch.canopy_instances.push(SpriteInstanceGpu {
                            stage_rect: [sx, sy, w, h],
                            atlas_rect: [rect.x, rect.y, rect.width, rect.height],
                            page_enc_flags_id: [
                                page_map.color_layer,
                                page_map.common_layer,
                                flags,
                                pack_entity_id(LAYER_TAG_CANOPY, stable_id),
                            ],
                            depth_params: [ent.pos.z, canopy.height_scale, ent.pos.y, -0.001],
                        });
                    }
                }
            }
        }

        // Coarse front-to-back sort by depth band (Body -> Decal -> Ground) then descending y_world
        // to maximize hardware early-Z rejection while preserving deterministic order.
        batch.relief_instances.sort_by(|a, b| {
            layer_sort_rank(a.page_enc_flags_id[3])
                .cmp(&layer_sort_rank(b.page_enc_flags_id[3]))
                .then_with(|| b.depth_params[2].total_cmp(&a.depth_params[2]))
                .then_with(|| a.depth_params[3].total_cmp(&b.depth_params[3]))
        });
        batch
            .canopy_instances
            .sort_by(|a, b| b.depth_params[2].total_cmp(&a.depth_params[2]));

        batch
    }
}

pub struct ReliefGBufferPass {
    pipeline: wgpu::RenderPipeline,
    uniform_buf: wgpu::Buffer,
    uniform_bg: wgpu::BindGroup,
    instance_buf: wgpu::Buffer,
    instance_cap: usize,
}

impl ReliefGBufferPass {
    pub fn new(device: &wgpu::Device, atlas_bgl: &wgpu::BindGroupLayout) -> Self {
        let uniform_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pass_relief.uniform_bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pass_relief.uniform_buf"),
            size: std::mem::size_of::<ReliefUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let uniform_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pass_relief.uniform_bg"),
            layout: &uniform_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buf.as_entire_binding(),
            }],
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shaders/relief_gbuffer.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/relief_gbuffer.wgsl").into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pass_relief.layout"),
            bind_group_layouts: &[&uniform_bgl, atlas_bgl],
            push_constant_ranges: &[],
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("pass_relief.pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[SpriteInstanceGpu::vertex_buffer_layout()],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[
                    Some(wgpu::ColorTargetState {
                        format: StageGBuffer::ALBEDO_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                    Some(wgpu::ColorTargetState {
                        format: StageGBuffer::NORMAL_MAT_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                    Some(wgpu::ColorTargetState {
                        format: StageGBuffer::WORLD_HEIGHT_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                    Some(wgpu::ColorTargetState {
                        format: StageGBuffer::ENTITY_ID_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                ],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: StageGBuffer::DEPTH_FORMAT,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::LessEqual,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let initial_cap = 256usize;
        let instance_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pass_relief.instances"),
            size: (initial_cap * std::mem::size_of::<SpriteInstanceGpu>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            pipeline,
            uniform_buf,
            uniform_bg,
            instance_buf,
            instance_cap: initial_cap,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        gbuf: &StageGBuffer,
        atlas: &GpuAtlasManager,
        instances: &[SpriteInstanceGpu],
        y_min: f32,
        y_max: f32,
    ) -> u32 {
        let uniforms = ReliefUniforms {
            stage_size_ymin_ymax: [gbuf.width as f32, gbuf.height as f32, y_min, y_max],
        };
        queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&uniforms));

        if instances.len() > self.instance_cap {
            let new_cap = instances.len().next_power_of_two();
            self.instance_buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("pass_relief.instances"),
                size: (new_cap * std::mem::size_of::<SpriteInstanceGpu>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.instance_cap = new_cap;
        }
        if !instances.is_empty() {
            queue.write_buffer(&self.instance_buf, 0, bytemuck::cast_slice(instances));
        }

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("pass1.relief_gbuffer"),
            color_attachments: &[
                Some(wgpu::RenderPassColorAttachment {
                    view: &gbuf.rt_albedo_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.03,
                            g: 0.04,
                            b: 0.06,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                }),
                Some(wgpu::RenderPassColorAttachment {
                    view: &gbuf.rt_normal_mat_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.5,
                            g: 0.5,
                            b: 0.0,
                            a: 0.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                }),
                Some(wgpu::RenderPassColorAttachment {
                    view: &gbuf.rt_world_height_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: -4.0,
                            g: 0.0,
                            b: 0.0,
                            a: 0.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                }),
                Some(wgpu::RenderPassColorAttachment {
                    view: &gbuf.rt_entity_id_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                }),
            ],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &gbuf.depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });

        if !instances.is_empty() {
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.uniform_bg, &[]);
            pass.set_bind_group(1, &atlas.bind_group, &[]);
            pass.set_vertex_buffer(0, self.instance_buf.slice(..));
            pass.draw(0..6, 0..instances.len() as u32);
            1
        } else {
            0
        }
    }
}
