use pppixel_core::Camera25DConfig;

pub const LAYER_TAG_GROUND: u8 = 0;
pub const LAYER_TAG_BODY: u8 = 1;
pub const LAYER_TAG_CANOPY: u8 = 2;
pub const LAYER_TAG_DECAL: u8 = 3;
pub const ENTITY_FLAG_SEMANTIC_OUTLINE: u32 = 1 << 31;

#[inline]
pub fn pack_entity_id(layer_tag: u8, stable_id: u32) -> u32 {
    (((layer_tag & 0x7F) as u32) << 24) | (stable_id & 0x00FF_FFFF)
}

#[inline]
pub fn with_semantic_outline(packed: u32) -> u32 {
    packed | ENTITY_FLAG_SEMANTIC_OUTLINE
}

#[inline]
pub fn unpack_entity_id(packed: u32) -> (u8, u32) {
    (((packed >> 24) as u8) & 0x7F, packed & 0x00FF_FFFF)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DebugViewMode {
    #[default]
    Final,
    Albedo,
    Normal,
    Height,
    Canopy,
    EntityId,
    Lighting,
}

impl DebugViewMode {
    pub fn as_u32(self) -> u32 {
        match self {
            Self::Final => 0,
            Self::Albedo => 1,
            Self::Normal => 2,
            Self::Height => 3,
            Self::Canopy => 4,
            Self::EntityId => 5,
            Self::Lighting => 6,
        }
    }
}

pub struct StageGBuffer {
    pub width: u32,
    pub height: u32,
    pub rt_albedo: wgpu::Texture,
    pub rt_albedo_view: wgpu::TextureView,
    pub rt_normal_mat: wgpu::Texture,
    pub rt_normal_mat_view: wgpu::TextureView,
    pub rt_world_height: wgpu::Texture,
    pub rt_world_height_view: wgpu::TextureView,
    pub rt_entity_id: wgpu::Texture,
    pub rt_entity_id_view: wgpu::TextureView,
    pub depth_tex: wgpu::Texture,
    pub depth_view: wgpu::TextureView,
    pub rt_lit_color: wgpu::Texture,
    pub rt_lit_color_view: wgpu::TextureView,
    pub rt_stage_final: wgpu::Texture,
    pub rt_stage_final_view: wgpu::TextureView,
}

impl StageGBuffer {
    pub const ALBEDO_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
    pub const NORMAL_MAT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
    pub const WORLD_HEIGHT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;
    pub const ENTITY_ID_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Uint;
    pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
    pub const LIT_COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
    pub const STAGE_FINAL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

    pub fn from_camera(device: &wgpu::Device, camera: &Camera25DConfig) -> Self {
        let [width, height] = camera.stage_texture_size();
        Self::new(device, width, height)
    }

    pub fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        let width = width.max(2);
        let height = height.max(2);
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let rt_usage = wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC;

        let make = |label: &str, format: wgpu::TextureFormat, usage: wgpu::TextureUsages| {
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            });
            let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
            (tex, view)
        };

        let (rt_albedo, rt_albedo_view) = make("gbuffer.rt_albedo", Self::ALBEDO_FORMAT, rt_usage);
        let (rt_normal_mat, rt_normal_mat_view) =
            make("gbuffer.rt_normal_mat", Self::NORMAL_MAT_FORMAT, rt_usage);
        let (rt_world_height, rt_world_height_view) = make(
            "gbuffer.rt_world_height",
            Self::WORLD_HEIGHT_FORMAT,
            rt_usage,
        );
        let (rt_entity_id, rt_entity_id_view) =
            make("gbuffer.rt_entity_id", Self::ENTITY_ID_FORMAT, rt_usage);
        let (depth_tex, depth_view) = make(
            "gbuffer.depth_tex",
            Self::DEPTH_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let (rt_lit_color, rt_lit_color_view) =
            make("gbuffer.rt_lit_color", Self::LIT_COLOR_FORMAT, rt_usage);
        let (rt_stage_final, rt_stage_final_view) = make(
            "gbuffer.rt_stage_final",
            Self::STAGE_FINAL_FORMAT,
            rt_usage,
        );

        Self {
            width,
            height,
            rt_albedo,
            rt_albedo_view,
            rt_normal_mat,
            rt_normal_mat_view,
            rt_world_height,
            rt_world_height_view,
            rt_entity_id,
            rt_entity_id_view,
            depth_tex,
            depth_view,
            rt_lit_color,
            rt_lit_color_view,
            rt_stage_final,
            rt_stage_final_view,
        }
    }

    pub fn resize_if_needed(&mut self, device: &wgpu::Device, width: u32, height: u32) -> bool {
        let w = width.max(2);
        let h = height.max(2);
        if self.width == w && self.height == h {
            return false;
        }
        *self = Self::new(device, w, h);
        true
    }

    pub fn vram_bytes(&self) -> u64 {
        let px = (self.width as u64) * (self.height as u64);
        // albedo(4) + normal_mat(4) + world_height(2) + entity_id(4) + depth(4) + lit_color(8) + stage_final(4) = 30 B/px
        px * 30
    }
}
