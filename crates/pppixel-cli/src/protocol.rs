use pppixel_core::{EngineError, ErrorStage};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const EXIT_OK: i32 = 0;
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_REVISION_CONFLICT: i32 = 10;
pub const EXIT_QUALITY_GATE: i32 = 12;
pub const EXIT_SCHEMA_OR_ARCHIVE: i32 = 13;
pub const EXIT_ASSET_OR_BAKER: i32 = 14;
pub const EXIT_SCRIPT_OR_SIM: i32 = 15;
pub const EXIT_GPU_OR_RENDER: i32 = 16;
pub const EXIT_IO: i32 = 17;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    Human,
    Json,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiError {
    pub code: String,
    pub stage: String,
    pub message: String,
    pub retryable: bool,
}

#[derive(Debug, Clone)]
pub struct CliFailure {
    pub command: String,
    pub error: ApiError,
    pub exit_code: i32,
}

impl CliFailure {
    pub fn usage(command: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            command: command.into(),
            error: ApiError {
                code: "E_USAGE".to_string(),
                stage: "cli".to_string(),
                message: message.into(),
                retryable: false,
            },
            exit_code: EXIT_USAGE,
        }
    }

    pub fn gpu(command: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            command: command.into(),
            error: ApiError {
                code: "E_GPU".to_string(),
                stage: "render".to_string(),
                message: message.into(),
                retryable: false,
            },
            exit_code: EXIT_GPU_OR_RENDER,
        }
    }

    pub fn from_engine(command: impl Into<String>, err: &EngineError) -> Self {
        let exit_code = match err {
            EngineError::RevisionConflict { .. } => EXIT_REVISION_CONFLICT,
            EngineError::QualityGateFailed { .. } => EXIT_QUALITY_GATE,
            EngineError::UnsupportedSchemaVersion { .. }
            | EngineError::IncompatibleArchiveVersion { .. }
            | EngineError::InvalidArchive { .. }
            | EngineError::Serialization(_) => EXIT_SCHEMA_OR_ARCHIVE,
            EngineError::AssetNotFound { .. }
            | EngineError::SwatchPoolOverflow { .. }
            | EngineError::AtlasOverflow { .. }
            | EngineError::InvalidBlueprint { .. }
            | EngineError::InvalidAssetInput { .. } => EXIT_ASSET_OR_BAKER,
            EngineError::Validation {
                stage: ErrorStage::Script | ErrorStage::Sim,
                ..
            } => EXIT_SCRIPT_OR_SIM,
            EngineError::Validation { .. } => EXIT_ASSET_OR_BAKER,
            EngineError::PathTraversal { .. } | EngineError::Io { .. } => EXIT_IO,
        };
        Self {
            command: command.into(),
            error: ApiError {
                code: err.error_code().to_string(),
                stage: err.stage().as_str().to_string(),
                message: err.to_string(),
                retryable: err.is_retryable(),
            },
            exit_code,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiEnvelope {
    pub ok: bool,
    pub command: String,
    pub data: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ApiError>,
    pub retryable: bool,
    pub exit_code: i32,
}

impl ApiEnvelope {
    pub fn ok(command: impl Into<String>, data: Value) -> Self {
        Self {
            ok: true,
            command: command.into(),
            data,
            error: None,
            retryable: false,
            exit_code: EXIT_OK,
        }
    }

    pub fn from_failure(failure: &CliFailure) -> Self {
        Self {
            ok: false,
            command: failure.command.clone(),
            data: Value::Null,
            error: Some(failure.error.clone()),
            retryable: failure.error.retryable,
            exit_code: failure.exit_code,
        }
    }

    pub fn render_output(&self, format: OutputFormat) -> String {
        match format {
            OutputFormat::Json => {
                serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".to_string())
            }
            OutputFormat::Human => {
                if self.ok {
                    format_human_ok(&self.command, &self.data)
                } else if let Some(err) = &self.error {
                    format!(
                        "ERROR [{}] ({}{}): {}",
                        err.code,
                        err.stage,
                        if err.retryable { ", retryable" } else { "" },
                        err.message
                    )
                } else {
                    format!("ERROR: command '{}' failed", self.command)
                }
            }
        }
    }
}

fn format_human_ok(command: &str, data: &Value) -> String {
    let mut out = format!("OK {command}\n");
    if let Some(map) = data.as_object() {
        for (k, v) in map {
            match v {
                Value::String(s) => out.push_str(&format!("  {k}: {s}\n")),
                Value::Number(n) => out.push_str(&format!("  {k}: {n}\n")),
                Value::Bool(b) => out.push_str(&format!("  {k}: {b}\n")),
                other => out.push_str(&format!("  {k}: {other}\n")),
            }
        }
    }
    out.trim_end().to_string()
}
