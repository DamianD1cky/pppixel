use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::anim::Facing8;
use crate::asset::Collider2D;
use crate::error::{EngineError, EngineResult, ErrorStage};
use crate::field::WindFieldConfig;
use crate::particle::ParticleEmitter25D;
use crate::spatial::{Camera25DConfig, WorldPos25D};
use crate::style::StyleDnaV5;
use crate::tilemap::MultiLayerTileMap;
use crate::water::WaterZone25D;

pub const CURRENT_SCHEMA_VERSION: u32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyKind {
    Static,
    Kinematic,
    #[default]
    Dynamic,
    Trigger,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneMetadata {
    pub name: String,
    pub script_entry: String,
    pub revision: u64,
}

impl Default for SceneMetadata {
    fn default() -> Self {
        Self {
            name: "untitled_arpg_scene".to_string(),
            script_entry: "scripts/main.luau".to_string(),
            revision: 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntityPlacement {
    pub name: String,
    pub asset_key: String,
    pub anim_set_key: Option<String>,
    pub pos: WorldPos25D,
    pub facing: Facing8,
    pub body_kind: BodyKind,
    pub collider: Collider2D,
    pub tags: Vec<String>,
    pub is_player: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PointLight25D {
    pub name: String,
    pub pos: WorldPos25D,
    pub color_rgb: [f32; 3],
    pub intensity: f32,
    pub radius: f32,
    pub flicker_amp: f32,
    pub flicker_hz: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneDocument {
    pub schema_version: u32,
    pub metadata: SceneMetadata,
    pub camera_config: Camera25DConfig,
    pub style_dna: StyleDnaV5,
    pub tilemap: MultiLayerTileMap,
    pub placements: BTreeMap<u32, EntityPlacement>,
    pub lights: BTreeMap<u32, PointLight25D>,
    pub water_zones: BTreeMap<u32, WaterZone25D>,
    pub emitters: BTreeMap<u32, ParticleEmitter25D>,
    pub wind_config: WindFieldConfig,
}

impl Default for SceneDocument {
    fn default() -> Self {
        Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            metadata: SceneMetadata::default(),
            camera_config: Camera25DConfig::default(),
            style_dna: StyleDnaV5::default(),
            tilemap: MultiLayerTileMap::default(),
            placements: BTreeMap::new(),
            lights: BTreeMap::new(),
            water_zones: BTreeMap::new(),
            emitters: BTreeMap::new(),
            wind_config: WindFieldConfig::default(),
        }
    }
}

#[derive(Deserialize)]
struct SchemaVersionProbe {
    #[serde(default)]
    schema_version: u32,
}

impl SceneDocument {
    /// Fail-fast loader: rejects any legacy `<= v3` or unknown schema version before full parsing.
    pub fn from_json_str(raw: &str) -> EngineResult<Self> {
        let probe: SchemaVersionProbe = serde_json::from_str(raw)?;
        if probe.schema_version != CURRENT_SCHEMA_VERSION {
            tracing::warn!(
                error_code = "E_UNSUPPORTED_SCHEMA",
                found = probe.schema_version,
                expected = CURRENT_SCHEMA_VERSION,
                "rejected incompatible scene schema version"
            );
            return Err(EngineError::UnsupportedSchemaVersion {
                found: probe.schema_version,
                expected: CURRENT_SCHEMA_VERSION,
            });
        }
        let doc: Self = serde_json::from_str(raw)?;
        doc.validate()?;
        Ok(doc)
    }

    pub fn to_json_pretty(&self) -> EngineResult<String> {
        self.validate()?;
        Ok(serde_json::to_string_pretty(self)?)
    }

    pub fn validate(&self) -> EngineResult<()> {
        if self.schema_version != CURRENT_SCHEMA_VERSION {
            return Err(EngineError::UnsupportedSchemaVersion {
                found: self.schema_version,
                expected: CURRENT_SCHEMA_VERSION,
            });
        }
        if self.metadata.name.trim().is_empty() {
            return Err(EngineError::Validation {
                stage: ErrorStage::Schema,
                message: "scene metadata.name must not be empty".to_string(),
            });
        }
        self.camera_config.validate()?;
        self.tilemap.validate()?;
        Ok(())
    }
}
