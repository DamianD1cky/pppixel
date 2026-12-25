use std::path::PathBuf;

use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorStage {
    Schema,
    Archive,
    Baker,
    QualityGate,
    Asset,
    Spatial,
    Sim,
    Script,
    Store,
    Io,
}

impl ErrorStage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Schema => "schema",
            Self::Archive => "archive",
            Self::Baker => "baker",
            Self::QualityGate => "quality_gate",
            Self::Asset => "asset",
            Self::Spatial => "spatial",
            Self::Sim => "sim",
            Self::Script => "script",
            Self::Store => "store",
            Self::Io => "io",
        }
    }
}

#[derive(Debug, Error)]
pub enum EngineError {
    #[error("unsupported scene schema version {found} (expected {expected}); legacy <= v3 voxel schemas are not supported")]
    UnsupportedSchemaVersion { found: u32, expected: u32 },

    #[error("incompatible PPPAK archive version {found} (expected {expected}); legacy <= v2 archives are not supported")]
    IncompatibleArchiveVersion { found: u32, expected: u32 },

    #[error("invalid archive format: {reason}")]
    InvalidArchive { reason: String },

    #[error("path traversal rejected for '{path}' outside project root '{root}'")]
    PathTraversal { path: PathBuf, root: PathBuf },

    #[error("asset not found: '{id}'")]
    AssetNotFound { id: String },

    #[error("scene swatch pool overflow: requested {requested} slots exceeds hard cap {max_slots}")]
    SwatchPoolOverflow { requested: usize, max_slots: usize },

    #[error("atlas page overflow for asset '{asset_id}' ({width}x{height} exceeds max page {max_page}x{max_page})")]
    AtlasOverflow {
        asset_id: String,
        width: u32,
        height: u32,
        max_page: u32,
    },

    #[error("quality gate '{gate}' failed for '{asset_id}': {detail}")]
    QualityGateFailed {
        gate: String,
        asset_id: String,
        detail: String,
    },

    #[error("invalid 2.5D blueprint '{path}': {reason}")]
    InvalidBlueprint { path: String, reason: String },

    #[error("invalid asset input '{path}': {reason}")]
    InvalidAssetInput { path: String, reason: String },

    #[error("revision conflict: expected {expected}, actual {actual}")]
    RevisionConflict { expected: u64, actual: u64 },

    #[error("validation error ({stage:?}): {message}")]
    Validation { stage: ErrorStage, message: String },

    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    #[error("io error at '{path}': {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

pub type EngineResult<T> = Result<T, EngineError>;

impl EngineError {
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::UnsupportedSchemaVersion { .. } => "E_UNSUPPORTED_SCHEMA",
            Self::IncompatibleArchiveVersion { .. } => "E_INCOMPATIBLE_ARCHIVE",
            Self::InvalidArchive { .. } => "E_INVALID_ARCHIVE",
            Self::PathTraversal { .. } => "E_PATH_TRAVERSAL",
            Self::AssetNotFound { .. } => "E_ASSET_NOT_FOUND",
            Self::SwatchPoolOverflow { .. } => "E_SWATCH_OVERFLOW",
            Self::AtlasOverflow { .. } => "E_ATLAS_OVERFLOW",
            Self::QualityGateFailed { .. } => "E_QUALITY_GATE_FAILED",
            Self::InvalidBlueprint { .. } => "E_INVALID_BLUEPRINT",
            Self::InvalidAssetInput { .. } => "E_INVALID_ASSET_INPUT",
            Self::RevisionConflict { .. } => "E_REVISION_CONFLICT",
            Self::Validation { .. } => "E_VALIDATION",
            Self::Serialization(_) => "E_SERIALIZATION",
            Self::Io { .. } => "E_IO",
        }
    }

    pub fn stage(&self) -> ErrorStage {
        match self {
            Self::UnsupportedSchemaVersion { .. } => ErrorStage::Schema,
            Self::IncompatibleArchiveVersion { .. } | Self::InvalidArchive { .. } => {
                ErrorStage::Archive
            }
            Self::PathTraversal { .. } | Self::RevisionConflict { .. } => ErrorStage::Store,
            Self::AssetNotFound { .. } | Self::SwatchPoolOverflow { .. } => ErrorStage::Asset,
            Self::AtlasOverflow { .. }
            | Self::InvalidBlueprint { .. }
            | Self::InvalidAssetInput { .. } => ErrorStage::Baker,
            Self::QualityGateFailed { .. } => ErrorStage::QualityGate,
            Self::Validation { stage, .. } => *stage,
            Self::Serialization(_) => ErrorStage::Schema,
            Self::Io { .. } => ErrorStage::Io,
        }
    }

    pub fn is_retryable(&self) -> bool {
        matches!(self, Self::RevisionConflict { .. })
    }
}
