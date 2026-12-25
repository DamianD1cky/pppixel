pub mod batcher;
pub mod font_atlas;
pub mod layout;

use pppixel_core::{EngineResult, ViewportTransform};

pub use batcher::UiBatcher;
pub use font_atlas::{
    FontAtlas, BUILTIN_CJK_PIXEL_FONT_BYTES, BUILTIN_CJK_PIXEL_FONT_LICENSE, FONT_ATLAS_SIZE,
};
pub use layout::{
    compute_ui_layout, compute_ui_layout_with_scroll, ComputedUiElement, NineSliceStyle,
    PhysicalRect, RichTextSpan, UiNode, UiPointerResult, UiPresentationState, UiWidgetKind,
};

pub struct NativeUiPass {
    pub fonts: FontAtlas,
    pub batcher: UiBatcher,
    pub presentation: UiPresentationState,
    icon_atlas: Option<(wgpu::Texture, wgpu::TextureView, u32, u32)>,
}

impl NativeUiPass {
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> EngineResult<Self> {
        let fonts = FontAtlas::new_builtin(device)?;
        let batcher = UiBatcher::new(device, target_format, &fonts.view);
        Ok(Self {
            fonts,
            batcher,
            presentation: UiPresentationState::default(),
            icon_atlas: None,
        })
    }

    pub fn replace_font_bytes(
        &mut self,
        device: &wgpu::Device,
        font_bytes: &[u8],
    ) -> EngineResult<()> {
        self.fonts = FontAtlas::from_bytes(device, font_bytes)?;
        let icon_view = self.icon_atlas.as_ref().map(|(_, v, _, _)| v);
        self.batcher.rebind_textures(device, &self.fonts.view, icon_view);
        Ok(())
    }

    pub fn set_icon_atlas_rgba(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> EngineResult<()> {
        let expected = (width as usize).saturating_mul(height as usize).saturating_mul(4);
        if width == 0 || height == 0 || rgba.len() != expected {
            return Err(pppixel_core::EngineError::Validation {
                stage: pppixel_core::ErrorStage::Asset,
                message: format!(
                    "invalid icon atlas {width}x{height}, expected {expected} RGBA bytes, got {}",
                    rgba.len()
                ),
            });
        }
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("native_ui.icon_atlas_rgba8"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        self.batcher.rebind_textures(device, &self.fonts.view, Some(&view));
        self.icon_atlas = Some((tex, view, width, height));
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target_view: &wgpu::TextureView,
        window_width: u32,
        window_height: u32,
        viewport: Option<&ViewportTransform>,
        ui_roots: &[UiNode],
        clear_transparent: bool,
    ) -> (Vec<ComputedUiElement>, u32) {
        self.fonts.begin_frame();
        let elements = compute_ui_layout_with_scroll(
            ui_roots,
            window_width,
            window_height,
            viewport,
            &self.fonts,
            &self.presentation.scroll_offsets,
        );
        self.batcher
            .build_elements(queue, &elements, &self.presentation, &mut self.fonts);
        let draws = self.batcher.encode(
            device,
            queue,
            encoder,
            target_view,
            window_width,
            window_height,
            clear_transparent,
        );
        (elements, draws)
    }

    pub fn vram_bytes(&self) -> u64 {
        let icon_bytes = self
            .icon_atlas
            .as_ref()
            .map(|(_, _, w, h)| (*w as u64) * (*h as u64) * 4)
            .unwrap_or(0);
        self.fonts.vram_bytes() + icon_bytes
    }
}
