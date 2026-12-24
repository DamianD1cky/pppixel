use serde::{Deserialize, Serialize};

pub const STYLE_DNA_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaterialType {
    Matte,
    Metal,
    Glass,
    Emissive,
}

impl Default for MaterialType {
    fn default() -> Self {
        Self::Matte
    }
}

impl MaterialType {
    pub fn as_u8(self) -> u8 {
        match self {
            Self::Matte => 0,
            Self::Metal => 1,
            Self::Glass => 2,
            Self::Emissive => 3,
        }
    }

    pub fn from_u8(value: u8) -> Self {
        match value & 0x03 {
            1 => Self::Metal,
            2 => Self::Glass,
            3 => Self::Emissive,
            _ => Self::Matte,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Matte => "matte",
            Self::Metal => "metal",
            Self::Glass => "glass",
            Self::Emissive => "emissive",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PresentScaleMode {
    IntegerLetterbox,
    IntegerCrop,
}

impl Default for PresentScaleMode {
    fn default() -> Self {
        Self::IntegerLetterbox
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuantizeSpace {
    Oklab,
    Srgb,
}

impl Default for QuantizeSpace {
    fn default() -> Self {
        Self::Oklab
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SilhouetteMode {
    TintDarkCool,
    SolidColor,
    Off,
}

impl Default for SilhouetteMode {
    fn default() -> Self {
        Self::TintDarkCool
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScaleConfig {
    #[serde(default = "default_vox_per_meter")]
    pub vox_per_meter: f32,
    #[serde(default = "default_character_height_vox")]
    pub character_height_vox: u16,
    #[serde(default = "default_tile_size_meters")]
    pub tile_size_meters: f32,
}

fn default_vox_per_meter() -> f32 {
    32.0
}

fn default_character_height_vox() -> u16 {
    56
}

fn default_tile_size_meters() -> f32 {
    1.0
}

impl Default for ScaleConfig {
    fn default() -> Self {
        Self {
            vox_per_meter: default_vox_per_meter(),
            character_height_vox: default_character_height_vox(),
            tile_size_meters: default_tile_size_meters(),
        }
    }
}

impl ScaleConfig {
    pub fn voxel_world_size(&self) -> f32 {
        1.0 / self.vox_per_meter.max(1.0)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CameraStyleConfig {
    #[serde(default = "default_virtual_resolution")]
    pub virtual_resolution: [u32; 2],
    #[serde(default = "default_camera_preset")]
    pub default_preset: String,
    #[serde(default = "default_true")]
    pub texel_snap: bool,
    #[serde(default = "default_yaw_mode")]
    pub yaw_mode: String,
    #[serde(default = "default_snap_yaw_step_deg")]
    pub snap_yaw_step_deg: f32,
    #[serde(default)]
    pub present_scale_mode: PresentScaleMode,
}

fn default_virtual_resolution() -> [u32; 2] {
    [480, 270]
}

fn default_camera_preset() -> String {
    "isometric".to_string()
}

fn default_true() -> bool {
    true
}

fn default_yaw_mode() -> String {
    "free_drag_snap_rest".to_string()
}

fn default_snap_yaw_step_deg() -> f32 {
    15.0
}

impl Default for CameraStyleConfig {
    fn default() -> Self {
        Self {
            virtual_resolution: default_virtual_resolution(),
            default_preset: default_camera_preset(),
            texel_snap: true,
            yaw_mode: default_yaw_mode(),
            snap_yaw_step_deg: default_snap_yaw_step_deg(),
            present_scale_mode: PresentScaleMode::IntegerLetterbox,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MaterialRamp {
    pub id: u8,
    pub name: String,
    pub base: String,
    #[serde(default)]
    pub material: MaterialType,
    #[serde(default)]
    pub emissive_strength: f32,
    #[serde(default = "default_roughness")]
    pub roughness: f32,
}

fn default_roughness() -> f32 {
    0.85
}

impl MaterialRamp {
    pub fn new(id: u8, name: impl Into<String>, base: impl Into<String>, material: MaterialType) -> Self {
        let emissive_strength = if material == MaterialType::Emissive { 1.0 } else { 0.0 };
        let roughness = match material {
            MaterialType::Metal => 0.35,
            MaterialType::Glass => 0.15,
            MaterialType::Emissive => 0.5,
            MaterialType::Matte => 0.85,
        };
        Self {
            id,
            name: name.into(),
            base: base.into(),
            material,
            emissive_strength,
            roughness,
        }
    }

    pub fn base_rgb(&self) -> Result<[u8; 3], String> {
        parse_hex_rgb(&self.base)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaletteConfig {
    #[serde(default = "default_ramp_steps")]
    pub ramp_steps: u8,
    #[serde(default)]
    pub quantize_space: QuantizeSpace,
    #[serde(default = "default_warm_highlight_shift")]
    pub warm_highlight_shift: [f32; 3],
    #[serde(default = "default_cool_shadow_shift")]
    pub cool_shadow_shift: [f32; 3],
    #[serde(default = "default_dusk_highlight_shift")]
    pub dusk_highlight_shift: [f32; 3],
    #[serde(default = "default_dusk_shadow_shift")]
    pub dusk_shadow_shift: [f32; 3],
    #[serde(default = "default_night_highlight_shift")]
    pub night_highlight_shift: [f32; 3],
    #[serde(default = "default_night_shadow_shift")]
    pub night_shadow_shift: [f32; 3],
    #[serde(default = "default_ramps")]
    pub ramps: Vec<MaterialRamp>,
}

fn default_ramp_steps() -> u8 {
    4
}

fn default_warm_highlight_shift() -> [f32; 3] {
    [1.06, 1.02, 0.94]
}

fn default_cool_shadow_shift() -> [f32; 3] {
    [0.84, 0.88, 1.08]
}

fn default_dusk_highlight_shift() -> [f32; 3] {
    [1.16, 0.92, 0.78]
}

fn default_dusk_shadow_shift() -> [f32; 3] {
    [0.76, 0.72, 1.06]
}

fn default_night_highlight_shift() -> [f32; 3] {
    [0.86, 0.92, 1.12]
}

fn default_night_shadow_shift() -> [f32; 3] {
    [0.58, 0.66, 1.14]
}

fn default_ramps() -> Vec<MaterialRamp> {
    vec![
        MaterialRamp::new(1, "ink_dark", "#2b1d20", MaterialType::Matte),
        MaterialRamp::new(2, "warm_plaster", "#e6d8bd", MaterialType::Matte),
        MaterialRamp::new(3, "terracotta", "#c85f4b", MaterialType::Matte),
        MaterialRamp::new(4, "lantern_glow", "#ffd97d", MaterialType::Emissive),
        MaterialRamp::new(5, "slate_stone", "#6d7687", MaterialType::Matte),
        MaterialRamp::new(6, "pine_foliage", "#3f7d52", MaterialType::Matte),
        MaterialRamp::new(7, "timber_wood", "#96613a", MaterialType::Matte),
        MaterialRamp::new(8, "brass_metal", "#d4a64a", MaterialType::Metal),
        MaterialRamp::new(9, "harbor_glass", "#6dc4d6", MaterialType::Glass),
        MaterialRamp::new(10, "arcane_crystal", "#5ce0f5", MaterialType::Emissive),
    ]
}

impl Default for PaletteConfig {
    fn default() -> Self {
        Self {
            ramp_steps: default_ramp_steps(),
            quantize_space: QuantizeSpace::Oklab,
            warm_highlight_shift: default_warm_highlight_shift(),
            cool_shadow_shift: default_cool_shadow_shift(),
            dusk_highlight_shift: default_dusk_highlight_shift(),
            dusk_shadow_shift: default_dusk_shadow_shift(),
            night_highlight_shift: default_night_highlight_shift(),
            night_shadow_shift: default_night_shadow_shift(),
            ramps: default_ramps(),
        }
    }
}

impl PaletteConfig {
    pub fn find_ramp(&self, ramp_id: u8) -> Option<&MaterialRamp> {
        self.ramps.iter().find(|ramp| ramp.id == ramp_id)
    }

    pub fn quantize_to_ramp(&self, rgb: [u8; 3], preferred_material: Option<MaterialType>) -> Option<u8> {
        if self.ramps.is_empty() {
            return None;
        }
        let has_preferred = preferred_material.map_or(false, |mat| {
            self.ramps.iter().any(|ramp| ramp.material == mat)
        });
        let target_oklab = srgb_to_oklab(rgb);
        let mut best_id = None;
        let mut best_dist = f32::INFINITY;

        for ramp in &self.ramps {
            if has_preferred && Some(ramp.material) != preferred_material {
                continue;
            }
            let Ok(candidate_rgb) = ramp.base_rgb() else {
                continue;
            };
            let dist = match self.quantize_space {
                QuantizeSpace::Oklab => oklab_distance_sq(target_oklab, srgb_to_oklab(candidate_rgb)),
                QuantizeSpace::Srgb => {
                    let dr = (rgb[0] as f32 - candidate_rgb[0] as f32) / 255.0;
                    let dg = (rgb[1] as f32 - candidate_rgb[1] as f32) / 255.0;
                    let db = (rgb[2] as f32 - candidate_rgb[2] as f32) / 255.0;
                    dr * dr + dg * dg + db * db
                }
            };
            if dist < best_dist || (dist == best_dist && best_id.map_or(true, |id| ramp.id < id)) {
                best_dist = dist;
                best_id = Some(ramp.id);
            }
        }
        best_id
    }

    pub fn build_shading_lut(&self) -> Result<PaletteShadingLut, String> {
        self.build_shading_lut_with_shifts(
            self.warm_highlight_shift,
            self.cool_shadow_shift,
            1.0,
        )
    }

    pub fn build_shading_lut_layers(&self) -> Result<[PaletteShadingLut; 3], String> {
        let day = self.build_shading_lut_with_shifts(self.warm_highlight_shift, self.cool_shadow_shift, 1.0)?;
        let dusk = self.build_shading_lut_with_shifts(self.dusk_highlight_shift, self.dusk_shadow_shift, 0.92)?;
        let night = self.build_shading_lut_with_shifts(self.night_highlight_shift, self.night_shadow_shift, 0.72)?;
        Ok([day, dusk, night])
    }

    fn build_shading_lut_with_shifts(
        &self,
        highlight_shift: [f32; 3],
        shadow_shift: [f32; 3],
        ambient_luma_scale: f32,
    ) -> Result<PaletteShadingLut, String> {
        if self.ramps.is_empty() {
            return Err("palette.ramps must contain at least one MaterialRamp".to_string());
        }
        let steps = self.ramp_steps.clamp(2, 16) as u32;
        let width = steps * 2;
        let height = self.ramps.len() as u32;
        let mut rgba = vec![0u8; (width * height * 4) as usize];
        let mut ramp_row_index = [0u8; 256];
        let mut row_to_ramp_id = Vec::with_capacity(self.ramps.len());

        for (row_idx, ramp) in self.ramps.iter().enumerate() {
            let base_srgb = ramp.base_rgb()?;
            let base_lin = [
                srgb_u8_to_linear(base_srgb[0]),
                srgb_u8_to_linear(base_srgb[1]),
                srgb_u8_to_linear(base_srgb[2]),
            ];
            if row_idx < 256 {
                ramp_row_index[ramp.id as usize] = row_idx as u8;
            }
            row_to_ramp_id.push(ramp.id);

            let mid = 0.62f32;
            for col in 0..width {
                let raw_t = if width > 1 {
                    (col as f32) / ((width - 1) as f32)
                } else {
                    0.5
                };
                let quantized_step = ((raw_t * (steps as f32 - 1.0)).round()) / (steps as f32 - 1.0);
                let blend_t = raw_t * 0.35 + quantized_step * 0.65;

                let shaded_lin = if ramp.material == MaterialType::Emissive {
                    let boost = 0.88 + blend_t * 0.32;
                    [
                        base_lin[0] * boost * (0.96 + 0.04 * highlight_shift[0]),
                        base_lin[1] * boost * (0.96 + 0.04 * highlight_shift[1]),
                        base_lin[2] * boost * (0.96 + 0.04 * highlight_shift[2]),
                    ]
                } else if blend_t < mid {
                    let shadow_u = ((mid - blend_t) / mid).clamp(0.0, 1.0);
                    let luma_scale = (1.0 - shadow_u * 0.78) * ambient_luma_scale;
                    [
                        base_lin[0] * luma_scale * lerp(1.0, shadow_shift[0], shadow_u),
                        base_lin[1] * luma_scale * lerp(1.0, shadow_shift[1], shadow_u),
                        base_lin[2] * luma_scale * lerp(1.0, shadow_shift[2], shadow_u),
                    ]
                } else {
                    let hi_u = ((blend_t - mid) / (1.0 - mid)).clamp(0.0, 1.0);
                    let peak = match ramp.material {
                        MaterialType::Metal => 1.55,
                        MaterialType::Glass => 1.42,
                        _ => 1.28,
                    };
                    let luma_scale = lerp(1.0, peak, hi_u) * ambient_luma_scale;
                    [
                        base_lin[0] * luma_scale * lerp(1.0, highlight_shift[0], hi_u),
                        base_lin[1] * luma_scale * lerp(1.0, highlight_shift[1], hi_u),
                        base_lin[2] * luma_scale * lerp(1.0, highlight_shift[2], hi_u),
                    ]
                };

                let off = ((row_idx as u32 * width + col) * 4) as usize;
                rgba[off] = linear_to_srgb_u8(shaded_lin[0]);
                rgba[off + 1] = linear_to_srgb_u8(shaded_lin[1]);
                rgba[off + 2] = linear_to_srgb_u8(shaded_lin[2]);
                rgba[off + 3] = 255;
            }
        }

        Ok(PaletteShadingLut {
            width,
            height,
            ramp_steps: steps as u8,
            rgba,
            ramp_row_index,
            row_to_ramp_id,
        })
    }
}

#[derive(Debug, Clone)]
pub struct PaletteShadingLut {
    pub width: u32,
    pub height: u32,
    pub ramp_steps: u8,
    pub rgba: Vec<u8>,
    pub ramp_row_index: [u8; 256],
    pub row_to_ramp_id: Vec<u8>,
}

impl PaletteShadingLut {
    pub fn sample_srgb(&self, ramp_id: u8, shade_01: f32) -> [u8; 4] {
        if self.width == 0 || self.height == 0 {
            return [255, 0, 255, 255];
        }
        let row = (self.ramp_row_index[ramp_id as usize] as u32).min(self.height - 1);
        let col = ((shade_01.clamp(0.0, 1.0) * (self.width - 1) as f32).round() as u32)
            .min(self.width - 1);
        let off = ((row * self.width + col) * 4) as usize;
        [
            self.rgba[off],
            self.rgba[off + 1],
            self.rgba[off + 2],
            self.rgba[off + 3],
        ]
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PixelCompressionConfig {
    #[serde(default = "default_outline_px")]
    pub silhouette_outline_px: u8,
    #[serde(default)]
    pub silhouette_mode: SilhouetteMode,
    #[serde(default = "default_silhouette_color")]
    pub silhouette_color: String,
    #[serde(default)]
    pub ground_outline: bool,
    #[serde(default = "default_edge_steps")]
    pub convex_edge_highlight_steps: u8,
    #[serde(default = "default_edge_steps")]
    pub concave_crease_darken_steps: u8,
    #[serde(default = "default_true")]
    pub preserve_emissive_peaks: bool,
    #[serde(default = "default_dither_strength")]
    pub dither_strength: f32,
}

fn default_outline_px() -> u8 {
    1
}

fn default_silhouette_color() -> String {
    "#2b1d20".to_string()
}

fn default_edge_steps() -> u8 {
    1
}

fn default_dither_strength() -> f32 {
    0.15
}

impl Default for PixelCompressionConfig {
    fn default() -> Self {
        Self {
            silhouette_outline_px: default_outline_px(),
            silhouette_mode: SilhouetteMode::TintDarkCool,
            silhouette_color: default_silhouette_color(),
            ground_outline: false,
            convex_edge_highlight_steps: default_edge_steps(),
            concave_crease_darken_steps: default_edge_steps(),
            preserve_emissive_peaks: true,
            dither_strength: default_dither_strength(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoxelGiConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_gi_grid_dims")]
    pub grid_dims: [u32; 3],
    #[serde(default = "default_gi_voxel_size")]
    pub voxel_size_meters: f32,
    #[serde(default = "default_gi_bounces")]
    pub bounces: u8,
    #[serde(default = "default_gi_ray_count")]
    pub ray_count: u8,
    #[serde(default = "default_gi_max_ray_steps")]
    pub max_ray_steps: u16,
    #[serde(default = "default_gi_emissive_boost")]
    pub emissive_boost: f32,
    #[serde(default = "default_gi_sky_ambient")]
    pub sky_ambient: [f32; 3],
    #[serde(default = "default_gi_intensity")]
    pub gi_intensity: f32,
    #[serde(default = "default_gi_soft_shadow_strength")]
    pub soft_shadow_strength: f32,
}

fn default_gi_grid_dims() -> [u32; 3] {
    [128, 64, 128]
}

fn default_gi_voxel_size() -> f32 {
    0.25
}

fn default_gi_bounces() -> u8 {
    1
}

fn default_gi_ray_count() -> u8 {
    8
}

fn default_gi_max_ray_steps() -> u16 {
    32
}

fn default_gi_emissive_boost() -> f32 {
    2.2
}

fn default_gi_sky_ambient() -> [f32; 3] {
    [0.35, 0.42, 0.56]
}

fn default_gi_intensity() -> f32 {
    0.85
}

fn default_gi_soft_shadow_strength() -> f32 {
    0.75
}

impl Default for VoxelGiConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            grid_dims: default_gi_grid_dims(),
            voxel_size_meters: default_gi_voxel_size(),
            bounces: default_gi_bounces(),
            ray_count: default_gi_ray_count(),
            max_ray_steps: default_gi_max_ray_steps(),
            emissive_boost: default_gi_emissive_boost(),
            sky_ambient: default_gi_sky_ambient(),
            gi_intensity: default_gi_intensity(),
            soft_shadow_strength: default_gi_soft_shadow_strength(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StyleDna {
    #[serde(default = "default_style_schema_version")]
    pub schema_version: u32,
    #[serde(default = "default_style_name")]
    pub name: String,
    #[serde(default)]
    pub scale: ScaleConfig,
    #[serde(default)]
    pub camera: CameraStyleConfig,
    #[serde(default)]
    pub palette: PaletteConfig,
    #[serde(default)]
    pub pixel_compression: PixelCompressionConfig,
    #[serde(default)]
    pub voxel_gi: VoxelGiConfig,
}

fn default_style_schema_version() -> u32 {
    STYLE_DNA_SCHEMA_VERSION
}

fn default_style_name() -> String {
    "coastal-clockwork".to_string()
}

impl Default for StyleDna {
    fn default() -> Self {
        Self::preset_coastal_clockwork()
    }
}

impl StyleDna {
    pub fn preset_coastal_clockwork() -> Self {
        Self {
            schema_version: STYLE_DNA_SCHEMA_VERSION,
            name: "coastal-clockwork".to_string(),
            scale: ScaleConfig::default(),
            camera: CameraStyleConfig::default(),
            palette: PaletteConfig::default(),
            pixel_compression: PixelCompressionConfig::default(),
            voxel_gi: VoxelGiConfig::default(),
        }
    }

    pub fn preset_neon_noir() -> Self {
        Self {
            schema_version: STYLE_DNA_SCHEMA_VERSION,
            name: "neon-noir".to_string(),
            scale: ScaleConfig {
                vox_per_meter: 32.0,
                character_height_vox: 56,
                tile_size_meters: 1.0,
            },
            camera: CameraStyleConfig::default(),
            palette: PaletteConfig {
                ramp_steps: 4,
                quantize_space: QuantizeSpace::Oklab,
                warm_highlight_shift: [1.08, 0.96, 1.04],
                cool_shadow_shift: [0.76, 0.84, 1.14],
                dusk_highlight_shift: default_dusk_highlight_shift(),
                dusk_shadow_shift: default_dusk_shadow_shift(),
                night_highlight_shift: default_night_highlight_shift(),
                night_shadow_shift: default_night_shadow_shift(),
                ramps: vec![
                    MaterialRamp::new(1, "asphalt_ink", "#181c28", MaterialType::Matte),
                    MaterialRamp::new(2, "wet_concrete", "#4b556b", MaterialType::Matte),
                    MaterialRamp::new(3, "chrome_trim", "#9bb0c8", MaterialType::Metal),
                    MaterialRamp::new(4, "neon_cyan", "#45f0ff", MaterialType::Emissive),
                    MaterialRamp::new(5, "neon_magenta", "#ff4d94", MaterialType::Emissive),
                    MaterialRamp::new(6, "amber_lamp", "#ffb84d", MaterialType::Emissive),
                    MaterialRamp::new(7, "rain_glass", "#5582a8", MaterialType::Glass),
                ],
            },
            pixel_compression: PixelCompressionConfig {
                silhouette_color: "#121520".to_string(),
                dither_strength: 0.2,
                ..Default::default()
            },
            voxel_gi: VoxelGiConfig {
                emissive_boost: 2.8,
                sky_ambient: [0.16, 0.22, 0.36],
                gi_intensity: 0.95,
                ..Default::default()
            },
        }
    }

    pub fn preset_dungeon_ember() -> Self {
        Self {
            schema_version: STYLE_DNA_SCHEMA_VERSION,
            name: "dungeon-ember".to_string(),
            scale: ScaleConfig {
                vox_per_meter: 24.0,
                character_height_vox: 44,
                tile_size_meters: 1.0,
            },
            camera: CameraStyleConfig {
                default_preset: "side_hd2d".to_string(),
                ..Default::default()
            },
            palette: PaletteConfig {
                ramp_steps: 4,
                quantize_space: QuantizeSpace::Oklab,
                warm_highlight_shift: [1.10, 1.00, 0.88],
                cool_shadow_shift: [0.80, 0.82, 1.06],
                dusk_highlight_shift: default_dusk_highlight_shift(),
                dusk_shadow_shift: default_dusk_shadow_shift(),
                night_highlight_shift: default_night_highlight_shift(),
                night_shadow_shift: default_night_shadow_shift(),
                ramps: vec![
                    MaterialRamp::new(1, "obsidian_ink", "#1e1620", MaterialType::Matte),
                    MaterialRamp::new(2, "crypt_stone", "#635c6b", MaterialType::Matte),
                    MaterialRamp::new(3, "moss_brick", "#456b54", MaterialType::Matte),
                    MaterialRamp::new(4, "torch_ember", "#ff9638", MaterialType::Emissive),
                    MaterialRamp::new(5, "iron_forged", "#868e9c", MaterialType::Metal),
                    MaterialRamp::new(6, "soul_crystal", "#4ce0f0", MaterialType::Emissive),
                ],
            },
            pixel_compression: PixelCompressionConfig {
                silhouette_color: "#1e1620".to_string(),
                dither_strength: 0.18,
                ..Default::default()
            },
            voxel_gi: VoxelGiConfig {
                emissive_boost: 2.6,
                sky_ambient: [0.18, 0.16, 0.24],
                gi_intensity: 0.92,
                ..Default::default()
            },
        }
    }

    pub fn from_preset(name: &str) -> Self {
        match name {
            "neon-noir" | "neon_noir" => Self::preset_neon_noir(),
            "dungeon-ember" | "dungeon_ember" => Self::preset_dungeon_ember(),
            _ => Self::preset_coastal_clockwork(),
        }
    }

    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut errors = Vec::new();
        if self.schema_version == 0 || self.schema_version > STYLE_DNA_SCHEMA_VERSION {
            errors.push(format!(
                "unsupported style.dna schema_version {}",
                self.schema_version
            ));
        }
        if !self.scale.vox_per_meter.is_finite() || self.scale.vox_per_meter <= 0.0 {
            errors.push("scale.vox_per_meter must be finite and > 0".to_string());
        }
        if self.scale.character_height_vox == 0 {
            errors.push("scale.character_height_vox must be > 0".to_string());
        }
        if self.camera.virtual_resolution[0] < 160 || self.camera.virtual_resolution[1] < 90 {
            errors.push("camera.virtual_resolution must be at least 160x90".to_string());
        }
        if !(2..=16).contains(&self.palette.ramp_steps) {
            errors.push("palette.ramp_steps must be within 2..=16".to_string());
        }
        if self.palette.ramps.is_empty() {
            errors.push("palette.ramps must not be empty".to_string());
        }
        let mut seen_ids = [false; 256];
        for ramp in &self.palette.ramps {
            if ramp.id == 0 {
                errors.push(format!("ramp '{}' uses reserved id 0", ramp.name));
            } else if seen_ids[ramp.id as usize] {
                errors.push(format!("duplicate ramp id {}", ramp.id));
            } else {
                seen_ids[ramp.id as usize] = true;
            }
            if let Err(err) = ramp.base_rgb() {
                errors.push(format!("ramp '{}' invalid base color: {err}", ramp.name));
            }
        }
        if let Err(err) = parse_hex_rgb(&self.pixel_compression.silhouette_color) {
            errors.push(format!("invalid pixel_compression.silhouette_color: {err}"));
        }
        if self.voxel_gi.bounces == 0 || self.voxel_gi.bounces > 2 {
            errors.push("voxel_gi.bounces must be 1 or 2".to_string());
        }
        if !self.voxel_gi.voxel_size_meters.is_finite() || self.voxel_gi.voxel_size_meters <= 0.0 {
            errors.push("voxel_gi.voxel_size_meters must be > 0".to_string());
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    pub fn build_shading_lut(&self) -> Result<PaletteShadingLut, String> {
        self.palette.build_shading_lut()
    }

    pub fn build_shading_lut_layers(&self) -> Result<[PaletteShadingLut; 3], String> {
        self.palette.build_shading_lut_layers()
    }
}

pub fn parse_hex_rgb(hex: &str) -> Result<[u8; 3], String> {
    let trimmed = hex.trim().strip_prefix('#').unwrap_or(hex.trim());
    if trimmed.len() != 6 {
        return Err(format!("expected 6-digit #RRGGBB hex color, got '{hex}'"));
    }
    let r = u8::from_str_radix(&trimmed[0..2], 16)
        .map_err(|_| format!("invalid red channel in '{hex}'"))?;
    let g = u8::from_str_radix(&trimmed[2..4], 16)
        .map_err(|_| format!("invalid green channel in '{hex}'"))?;
    let b = u8::from_str_radix(&trimmed[4..6], 16)
        .map_err(|_| format!("invalid blue channel in '{hex}'"))?;
    Ok([r, g, b])
}

#[inline]
pub fn srgb_u8_to_linear(channel: u8) -> f32 {
    let v = (channel as f32) / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

#[inline]
pub fn linear_to_srgb_u8(linear: f32) -> u8 {
    let clamped = linear.clamp(0.0, 1.0);
    let srgb = if clamped <= 0.003_130_8 {
        clamped * 12.92
    } else {
        1.055 * clamped.powf(1.0 / 2.4) - 0.055
    };
    (srgb.clamp(0.0, 1.0) * 255.0).round() as u8
}

pub fn linear_rgb_to_oklab(rgb: [f32; 3]) -> [f32; 3] {
    let r = rgb[0].max(0.0);
    let g = rgb[1].max(0.0);
    let b = rgb[2].max(0.0);

    let l = 0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b;
    let m = 0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b;
    let s = 0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b;

    let l_ = l.cbrt();
    let m_ = m.cbrt();
    let s_ = s.cbrt();

    [
        0.210_454_255_3 * l_ + 0.793_617_785_0 * m_ - 0.004_072_046_8 * s_,
        1.977_998_495_1 * l_ - 2.428_592_205_0 * m_ + 0.450_593_709_9 * s_,
        0.025_904_037_1 * l_ + 0.782_771_766_2 * m_ - 0.808_675_766_0 * s_,
    ]
}

pub fn srgb_to_oklab(rgb: [u8; 3]) -> [f32; 3] {
    linear_rgb_to_oklab([
        srgb_u8_to_linear(rgb[0]),
        srgb_u8_to_linear(rgb[1]),
        srgb_u8_to_linear(rgb[2]),
    ])
}

#[inline]
pub fn oklab_distance_sq(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dl = a[0] - b[0];
    let da = a[1] - b[1];
    let db = a[2] - b[2];
    dl * dl + da * da + db * db
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_style_dna_validates_and_builds_lut() {
        let style = StyleDna::default();
        assert!(style.validate().is_ok());
        assert!((style.scale.voxel_world_size() - 1.0 / 32.0).abs() < 1e-6);

        let lut = style.build_shading_lut().unwrap();
        assert_eq!(lut.width, (style.palette.ramp_steps as u32) * 2);
        assert_eq!(lut.height, style.palette.ramps.len() as u32);
        assert_eq!(lut.rgba.len(), (lut.width * lut.height * 4) as usize);

        let dark = lut.sample_srgb(2, 0.0);
        let mid = lut.sample_srgb(2, 0.62);
        let bright = lut.sample_srgb(2, 1.0);
        assert!(dark[0] < mid[0] && mid[0] <= bright[0]);

        let em_dark = lut.sample_srgb(4, 0.0);
        let em_bright = lut.sample_srgb(4, 1.0);
        assert!(
            em_dark[0] > 200,
            "emissive ramp should stay bright in shadow, got {em_dark:?}"
        );
        assert!(em_bright[0] >= em_dark[0]);
    }

    #[test]
    fn oklab_quantization_matches_exact_and_preferred_material() {
        let style = StyleDna::default();
        let id = style.palette.quantize_to_ramp([0xc8, 0x5f, 0x4b], None);
        assert_eq!(id, Some(3));

        let em_id = style
            .palette
            .quantize_to_ramp([250, 210, 120], Some(MaterialType::Emissive));
        assert_eq!(em_id, Some(4));

        let metal_id = style
            .palette
            .quantize_to_ramp([210, 165, 70], Some(MaterialType::Metal));
        assert_eq!(metal_id, Some(8));
    }

    #[test]
    fn style_dna_json_roundtrip_and_validation_rejects_bad_config() {
        let style = StyleDna::from_preset("neon-noir");
        let json = serde_json::to_string_pretty(&style).unwrap();
        let parsed: StyleDna = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.name, "neon-noir");
        assert!(parsed.validate().is_ok());

        let mut broken = style.clone();
        broken.scale.vox_per_meter = 0.0;
        broken.palette.ramps[0].id = 0;
        let errs = broken.validate().unwrap_err();
        assert!(errs.len() >= 2);
    }

    #[test]
    fn shading_lut_3_layer_bake_distinct_dusk_cool_shift() {
        let style = StyleDna::default();
        let [day, dusk, night] = style.build_shading_lut_layers().unwrap();
        assert_eq!(day.width, dusk.width);
        assert_eq!(day.height, night.height);
        let day_dark = day.sample_srgb(2, 0.05);
        let dusk_dark = dusk.sample_srgb(2, 0.05);
        let day_br = (day_dark[2] as f32) / (day_dark[0].max(1) as f32);
        let dusk_br = (dusk_dark[2] as f32) / (dusk_dark[0].max(1) as f32);
        assert!(
            dusk_br > day_br,
            "dusk shadow B/R ({dusk_br}) should exceed day ({day_br})"
        );
    }
}
