use bytemuck::{Pod, Zeroable};
use pppixel_core::{
    EngineError, EngineResult, ErrorStage, SceneSwatchTable, SurfaceEncoding, SwatchEntry,
    MAX_ATLAS_PAGE_SIZE, MAX_SWATCH_SLOTS,
};

pub const MAX_SEMANTIC_GROUPS: usize = 16;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct GroupOverrideGpu {
    tint_and_enabled: [f32; 4],
}

#[derive(Debug, Clone, Copy)]
pub enum AtlasPageColorInput<'a> {
    Indexed16(&'a [u16]),
    DirectRgba8(&'a [[u8; 4]]),
}

#[derive(Debug, Clone, Copy)]
pub struct AtlasPageUpload<'a> {
    pub width: u32,
    pub height: u32,
    pub color: AtlasPageColorInput<'a>,
    pub normal_mat_rgba: &'a [[u8; 4]],
    pub height_u8: &'a [u8],
}

#[derive(Debug, Clone, Copy)]
pub struct GpuPageMapping {
    pub encoding: SurfaceEncoding,
    pub color_layer: u32,
    pub common_layer: u32,
}

pub struct GpuAtlasManager {
    pub page_size: u32,
    pub page_mappings: Vec<GpuPageMapping>,
    pub indexed_tex: wgpu::Texture,
    pub indexed_view: wgpu::TextureView,
    pub indexed_layers: u32,
    pub direct_tex: wgpu::Texture,
    pub direct_view: wgpu::TextureView,
    pub direct_layers: u32,
    pub normal_mat_tex: wgpu::Texture,
    pub normal_mat_view: wgpu::TextureView,
    pub height_tex: wgpu::Texture,
    pub height_view: wgpu::TextureView,
    pub common_layers: u32,
    pub swatch_buf: wgpu::Buffer,
    swatch_capacity: usize,
    swatch_count: usize,
    pub group_overrides_buf: wgpu::Buffer,
    pub bind_group_layout: wgpu::BindGroupLayout,
    pub bind_group: wgpu::BindGroup,
}

impl GpuAtlasManager {
    pub fn new(device: &wgpu::Device) -> Self {
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("atlas_gpu.bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Uint,
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let (indexed_tex, indexed_view) = create_array_tex(
            device,
            "atlas_gpu.indexed_dummy",
            1,
            1,
            wgpu::TextureFormat::R16Uint,
        );
        let (direct_tex, direct_view) = create_array_tex(
            device,
            "atlas_gpu.direct_dummy",
            1,
            1,
            wgpu::TextureFormat::Rgba8UnormSrgb,
        );
        let (normal_mat_tex, normal_mat_view) = create_array_tex(
            device,
            "atlas_gpu.normal_dummy",
            1,
            1,
            wgpu::TextureFormat::Rgba8Unorm,
        );
        let (height_tex, height_view) = create_array_tex(
            device,
            "atlas_gpu.height_dummy",
            1,
            1,
            wgpu::TextureFormat::R8Unorm,
        );

        let initial_cap = 256usize;
        let swatch_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("atlas_gpu.swatch_buf"),
            size: (initial_cap * std::mem::size_of::<SwatchEntry>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group_overrides_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("atlas_gpu.group_overrides"),
            size: (MAX_SEMANTIC_GROUPS * std::mem::size_of::<GroupOverrideGpu>()) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: true,
        });
        {
            let neutral = [GroupOverrideGpu {
                tint_and_enabled: [1.0, 1.0, 1.0, 1.0],
            }; MAX_SEMANTIC_GROUPS];
            let mut view = group_overrides_buf.slice(..).get_mapped_range_mut();
            view.copy_from_slice(bytemuck::cast_slice(&neutral));
        }
        group_overrides_buf.unmap();

        let bind_group = build_atlas_bind_group(
            device,
            &bind_group_layout,
            &indexed_view,
            &direct_view,
            &normal_mat_view,
            &height_view,
            &swatch_buf,
            &group_overrides_buf,
        );

        Self {
            page_size: 1,
            page_mappings: Vec::new(),
            indexed_tex,
            indexed_view,
            indexed_layers: 0,
            direct_tex,
            direct_view,
            direct_layers: 0,
            normal_mat_tex,
            normal_mat_view,
            height_tex,
            height_view,
            common_layers: 0,
            swatch_buf,
            swatch_capacity: initial_cap,
            swatch_count: 1,
            group_overrides_buf,
            bind_group_layout,
            bind_group,
        }
    }

    /// Uploads a complete set of uniformly sized atlas pages onto GPU texture arrays.
    pub fn upload_pages(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pages: &[AtlasPageUpload<'_>],
    ) -> EngineResult<()> {
        if pages.is_empty() {
            return Ok(());
        }
        let size = pages[0].width;
        if size == 0 || size > MAX_ATLAS_PAGE_SIZE || pages[0].height != size {
            return Err(EngineError::Validation {
                stage: ErrorStage::Asset,
                message: format!(
                    "invalid atlas page dimensions {}x{} (must be square and <= {})",
                    pages[0].width, pages[0].height, MAX_ATLAS_PAGE_SIZE
                ),
            });
        }

        let mut mappings = Vec::with_capacity(pages.len());
        let mut idx_count = 0u32;
        let mut dir_count = 0u32;
        let expected_pixels = (size as usize) * (size as usize);

        for (pi, p) in pages.iter().enumerate() {
            if p.width != size || p.height != size {
                return Err(EngineError::Validation {
                    stage: ErrorStage::Asset,
                    message: format!(
                        "atlas page {pi} has mismatched size {}x{} (expected {size}x{size})",
                        p.width, p.height
                    ),
                });
            }
            if p.normal_mat_rgba.len() != expected_pixels || p.height_u8.len() != expected_pixels {
                return Err(EngineError::Validation {
                    stage: ErrorStage::Asset,
                    message: format!("atlas page {pi} auxiliary plane length mismatch"),
                });
            }
            match p.color {
                AtlasPageColorInput::Indexed16(s) => {
                    if s.len() != expected_pixels {
                        return Err(EngineError::Validation {
                            stage: ErrorStage::Asset,
                            message: format!("atlas page {pi} Indexed16 length mismatch"),
                        });
                    }
                    mappings.push(GpuPageMapping {
                        encoding: SurfaceEncoding::Indexed16,
                        color_layer: idx_count,
                        common_layer: pi as u32,
                    });
                    idx_count += 1;
                }
                AtlasPageColorInput::DirectRgba8(s) => {
                    if s.len() != expected_pixels {
                        return Err(EngineError::Validation {
                            stage: ErrorStage::Asset,
                            message: format!("atlas page {pi} DirectRgba8 length mismatch"),
                        });
                    }
                    mappings.push(GpuPageMapping {
                        encoding: SurfaceEncoding::DirectRgba8,
                        color_layer: dir_count,
                        common_layer: pi as u32,
                    });
                    dir_count += 1;
                }
            }
        }

        let common_layers = pages.len() as u32;
        let (indexed_tex, indexed_view) = if idx_count > 0 {
            create_array_tex(
                device,
                "atlas_gpu.indexed",
                size,
                idx_count,
                wgpu::TextureFormat::R16Uint,
            )
        } else {
            create_array_tex(
                device,
                "atlas_gpu.indexed_dummy",
                1,
                1,
                wgpu::TextureFormat::R16Uint,
            )
        };
        let (direct_tex, direct_view) = if dir_count > 0 {
            create_array_tex(
                device,
                "atlas_gpu.direct",
                size,
                dir_count,
                wgpu::TextureFormat::Rgba8UnormSrgb,
            )
        } else {
            create_array_tex(
                device,
                "atlas_gpu.direct_dummy",
                1,
                1,
                wgpu::TextureFormat::Rgba8UnormSrgb,
            )
        };
        let (normal_mat_tex, normal_mat_view) = create_array_tex(
            device,
            "atlas_gpu.normal_mat",
            size,
            common_layers,
            wgpu::TextureFormat::Rgba8Unorm,
        );
        let (height_tex, height_view) = create_array_tex(
            device,
            "atlas_gpu.height",
            size,
            common_layers,
            wgpu::TextureFormat::R8Unorm,
        );

        for (p, map) in pages.iter().zip(mappings.iter()) {
            let extent = wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            };
            match p.color {
                AtlasPageColorInput::Indexed16(slots) => {
                    queue.write_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: &indexed_tex,
                            mip_level: 0,
                            origin: wgpu::Origin3d {
                                x: 0,
                                y: 0,
                                z: map.color_layer,
                            },
                            aspect: wgpu::TextureAspect::All,
                        },
                        bytemuck::cast_slice(slots),
                        wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(size * 2),
                            rows_per_image: Some(size),
                        },
                        extent,
                    );
                }
                AtlasPageColorInput::DirectRgba8(pxs) => {
                    queue.write_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: &direct_tex,
                            mip_level: 0,
                            origin: wgpu::Origin3d {
                                x: 0,
                                y: 0,
                                z: map.color_layer,
                            },
                            aspect: wgpu::TextureAspect::All,
                        },
                        bytemuck::cast_slice(pxs),
                        wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(size * 4),
                            rows_per_image: Some(size),
                        },
                        extent,
                    );
                }
            }
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &normal_mat_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: 0,
                        z: map.common_layer,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                bytemuck::cast_slice(p.normal_mat_rgba),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(size * 4),
                    rows_per_image: Some(size),
                },
                extent,
            );
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &height_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: 0,
                        z: map.common_layer,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                p.height_u8,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(size),
                    rows_per_image: Some(size),
                },
                extent,
            );
        }

        self.page_size = size;
        self.page_mappings = mappings;
        self.indexed_tex = indexed_tex;
        self.indexed_view = indexed_view;
        self.indexed_layers = idx_count;
        self.direct_tex = direct_tex;
        self.direct_view = direct_view;
        self.direct_layers = dir_count;
        self.normal_mat_tex = normal_mat_tex;
        self.normal_mat_view = normal_mat_view;
        self.height_tex = height_tex;
        self.height_view = height_view;
        self.common_layers = common_layers;
        self.rebuild_bind_group(device);
        Ok(())
    }

    /// Incremental sub-rect upload for <20ms single-asset hot-reload.
    #[allow(clippy::too_many_arguments)]
    pub fn upload_subrect(
        &self,
        queue: &wgpu::Queue,
        page_index: usize,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        color: AtlasPageColorInput<'_>,
        normal_mat_rgba: &[[u8; 4]],
        height_u8: &[u8],
    ) -> EngineResult<()> {
        let Some(map) = self.page_mappings.get(page_index) else {
            return Err(EngineError::Validation {
                stage: ErrorStage::Asset,
                message: format!("atlas page index {page_index} out of bounds"),
            });
        };
        if width == 0
            || height == 0
            || x.saturating_add(width) > self.page_size
            || y.saturating_add(height) > self.page_size
        {
            return Err(EngineError::Validation {
                stage: ErrorStage::Asset,
                message: format!(
                    "invalid subrect ({x},{y}) {width}x{height} on page size {}",
                    self.page_size
                ),
            });
        }
        let expected_px = (width as usize)
            .checked_mul(height as usize)
            .ok_or_else(|| EngineError::Validation {
                stage: ErrorStage::Asset,
                message: "subrect pixel count overflow".to_string(),
            })?;
        let color_len = match color {
            AtlasPageColorInput::Indexed16(slots) => slots.len(),
            AtlasPageColorInput::DirectRgba8(pxs) => pxs.len(),
        };
        if color_len != expected_px
            || normal_mat_rgba.len() != expected_px
            || height_u8.len() != expected_px
        {
            return Err(EngineError::Validation {
                stage: ErrorStage::Asset,
                message: format!(
                    "subrect buffer length mismatch for {width}x{height} (expected {expected_px}, got color={color_len}, normal_mat={}, height={})",
                    normal_mat_rgba.len(),
                    height_u8.len()
                ),
            });
        }
        let extent = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        match (color, map.encoding) {
            (AtlasPageColorInput::Indexed16(slots), SurfaceEncoding::Indexed16) => {
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.indexed_tex,
                        mip_level: 0,
                        origin: wgpu::Origin3d {
                            x,
                            y,
                            z: map.color_layer,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    bytemuck::cast_slice(slots),
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(width * 2),
                        rows_per_image: Some(height),
                    },
                    extent,
                );
            }
            (AtlasPageColorInput::DirectRgba8(pxs), SurfaceEncoding::DirectRgba8) => {
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.direct_tex,
                        mip_level: 0,
                        origin: wgpu::Origin3d {
                            x,
                            y,
                            z: map.color_layer,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    bytemuck::cast_slice(pxs),
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(width * 4),
                        rows_per_image: Some(height),
                    },
                    extent,
                );
            }
            _ => {
                return Err(EngineError::Validation {
                    stage: ErrorStage::Asset,
                    message: "subrect color encoding does not match target atlas page".to_string(),
                });
            }
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.normal_mat_tex,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x,
                    y,
                    z: map.common_layer,
                },
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(normal_mat_rgba),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            extent,
        );
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.height_tex,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x,
                    y,
                    z: map.common_layer,
                },
                aspect: wgpu::TextureAspect::All,
            },
            height_u8,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width),
                rows_per_image: Some(height),
            },
            extent,
        );
        Ok(())
    }

    /// Synchronizes `SceneSwatchTable` onto GPU using dev-mode incremental Arena dirty ranges
    /// (or full re-upload if capacity grew) and updates semantic group tint overrides in 1 frame.
    pub fn sync_swatch_table(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        table: &mut SceneSwatchTable,
        force_full: bool,
    ) {
        let entry_len = table.entries.len().min(MAX_SWATCH_SLOTS);
        let needed = entry_len.max(1);
        let mut resized = false;
        if needed > self.swatch_capacity {
            let new_cap = needed.next_power_of_two().min(MAX_SWATCH_SLOTS);
            self.swatch_buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("atlas_gpu.swatch_buf"),
                size: (new_cap * std::mem::size_of::<SwatchEntry>()) as u64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.swatch_capacity = new_cap;
            self.rebuild_bind_group(device);
            resized = true;
        }

        if entry_len == 0 {
            let fallback = [SwatchEntry::zeroed()];
            queue.write_buffer(&self.swatch_buf, 0, bytemuck::cast_slice(&fallback));
        } else if force_full || resized {
            queue.write_buffer(
                &self.swatch_buf,
                0,
                bytemuck::cast_slice(&table.entries[..entry_len]),
            );
        } else {
            let dirty = table.dirty_range();
            if !dirty.is_empty() {
                let start = dirty.start.min(entry_len);
                let end = dirty.end.min(entry_len);
                if start < end {
                    let byte_offset = (start * std::mem::size_of::<SwatchEntry>()) as u64;
                    queue.write_buffer(
                        &self.swatch_buf,
                        byte_offset,
                        bytemuck::cast_slice(&table.entries[start..end]),
                    );
                }
            }
        }
        self.swatch_count = entry_len;
        table.mark_uploaded();

        let mut overrides = [GroupOverrideGpu {
            tint_and_enabled: [1.0, 1.0, 1.0, 1.0],
        }; MAX_SEMANTIC_GROUPS];
        for (&group, ovr) in &table.group_overrides {
            let idx = (group as usize).min(MAX_SEMANTIC_GROUPS - 1);
            overrides[idx] = GroupOverrideGpu {
                tint_and_enabled: [
                    ovr.tint_rgb[0] * ovr.brightness,
                    ovr.tint_rgb[1] * ovr.brightness,
                    ovr.tint_rgb[2] * ovr.brightness,
                    1.0,
                ],
            };
        }
        queue.write_buffer(&self.group_overrides_buf, 0, bytemuck::cast_slice(&overrides));
    }

    pub fn mapping_for_page(&self, page: u16) -> Option<GpuPageMapping> {
        self.page_mappings.get(page as usize).copied()
    }

    pub fn swatch_count(&self) -> usize {
        self.swatch_count
    }

    pub fn page_count(&self) -> usize {
        self.page_mappings.len()
    }

    pub fn vram_bytes(&self) -> u64 {
        let page_px = (self.page_size as u64) * (self.page_size as u64);
        let idx_bytes = page_px * (self.indexed_layers as u64) * 2;
        let dir_bytes = page_px * (self.direct_layers as u64) * 4;
        let common_bytes = page_px * (self.common_layers as u64) * 5; // 4 normal_mat + 1 height
        let swatch_bytes = (self.swatch_capacity * std::mem::size_of::<SwatchEntry>()) as u64;
        idx_bytes + dir_bytes + common_bytes + swatch_bytes
    }

    fn rebuild_bind_group(&mut self, device: &wgpu::Device) {
        self.bind_group = build_atlas_bind_group(
            device,
            &self.bind_group_layout,
            &self.indexed_view,
            &self.direct_view,
            &self.normal_mat_view,
            &self.height_view,
            &self.swatch_buf,
            &self.group_overrides_buf,
        );
    }
}

fn create_array_tex(
    device: &wgpu::Device,
    label: &str,
    size: u32,
    layers: u32,
    format: wgpu::TextureFormat,
) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size.max(1),
            height: size.max(1),
            depth_or_array_layers: layers.max(1),
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    });
    (tex, view)
}

#[allow(clippy::too_many_arguments)]
fn build_atlas_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    indexed_view: &wgpu::TextureView,
    direct_view: &wgpu::TextureView,
    normal_mat_view: &wgpu::TextureView,
    height_view: &wgpu::TextureView,
    swatch_buf: &wgpu::Buffer,
    group_overrides_buf: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("atlas_gpu.bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(indexed_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(direct_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(normal_mat_view),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(height_view),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: swatch_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: group_overrides_buf.as_entire_binding(),
            },
        ],
    })
}
