use std::fs::{self, File};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use pppixel_core::ProjectManifest;
use serde::{Deserialize, Serialize};

pub const EXIT_OK: i32 = 0;
pub const EXIT_SCHEMA_OR_ARG: i32 = 2;
pub const EXIT_ASSET_OR_CONFLICT: i32 = 3;
pub const EXIT_SIM_ASSERT: i32 = 4;
pub const EXIT_RENDER_UNAVAILABLE: i32 = 5;

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiError {
    pub code: String,
    pub message: String,
    pub hint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiEnvelope {
    pub ok: bool,
    pub revision: u64,
    pub backend: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ApiError>,
}

impl ApiEnvelope {
    pub fn ok(revision: u64, backend: impl Into<String>, data: serde_json::Value) -> Self {
        Self {
            ok: true,
            revision,
            backend: backend.into(),
            data: Some(data),
            error: None,
        }
    }

    pub fn from_failure(failure: &CliFailure) -> Self {
        Self {
            ok: false,
            revision: failure.revision,
            backend: failure.backend.clone(),
            data: None,
            error: Some(failure.error.clone()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct CliFailure {
    pub exit_code: i32,
    pub revision: u64,
    pub backend: String,
    pub error: ApiError,
}

impl CliFailure {
    pub fn new(
        exit_code: i32,
        code: impl Into<String>,
        message: impl Into<String>,
        hint: impl Into<String>,
    ) -> Self {
        Self {
            exit_code,
            revision: 0,
            backend: "cpu".to_string(),
            error: ApiError {
                code: code.into(),
                message: message.into(),
                hint: hint.into(),
            },
        }
    }

    pub fn with_revision(mut self, revision: u64) -> Self {
        self.revision = revision;
        self
    }

    pub fn with_backend(mut self, backend: impl Into<String>) -> Self {
        self.backend = backend.into();
        self
    }

    pub fn schema_error(message: impl Into<String>, hint: impl Into<String>) -> Self {
        Self::new(EXIT_SCHEMA_OR_ARG, "SCHEMA_OR_ARG_ERROR", message, hint)
    }

    pub fn asset_error(message: impl Into<String>, hint: impl Into<String>) -> Self {
        Self::new(EXIT_ASSET_OR_CONFLICT, "ASSET_VALIDATION_FAILED", message, hint)
    }

    pub fn path_escape(message: impl Into<String>) -> Self {
        Self::new(
            EXIT_ASSET_OR_CONFLICT,
            "PATH_ESCAPE",
            message,
            "Use a relative path contained inside the project root without symlinks escaping the project.",
        )
    }

    pub fn revision_conflict(expected: u64, actual: u64) -> Self {
        Self::new(
            EXIT_ASSET_OR_CONFLICT,
            "REVISION_CONFLICT",
            format!("Optimistic lock conflict: expected revision {expected}, actual revision {actual}"),
            "Re-read project.pppixel.json and retry with the latest --expected-revision.",
        )
        .with_revision(actual)
    }

    pub fn sim_error(message: impl Into<String>, hint: impl Into<String>) -> Self {
        Self::new(EXIT_SIM_ASSERT, "SIM_VERIFY_FAILED", message, hint)
    }

    pub fn render_unavailable(message: impl Into<String>) -> Self {
        Self::new(
            EXIT_RENDER_UNAVAILABLE,
            "RENDER_BACKEND_UNAVAILABLE",
            message,
            "Install a Vulkan/Metal/DX12 driver or software fallback (Mesa Lavapipe / SwiftShader / WARP).",
        )
        .with_backend("unavailable")
    }
}

/// Resolves `candidate` strictly inside `project_root`, rejecting `..`, escaping absolute paths,
/// and any symlink whose canonical target escapes `project_root`.
pub fn safe_resolve_in_project(project_root: &Path, candidate: &Path) -> Result<PathBuf, CliFailure> {
    let root_canon = fs::canonicalize(project_root).map_err(|e| {
        CliFailure::schema_error(
            format!("Project root '{}' cannot be canonicalized: {e}", project_root.display()),
            "Pass a valid --project directory or run `pppixel project init` first.",
        )
    })?;

    for comp in candidate.components() {
        if matches!(comp, Component::ParentDir) {
            return Err(CliFailure::path_escape(format!(
                "Path traversal '..' rejected: {}",
                candidate.display()
            )));
        }
    }

    let joined = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        root_canon.join(candidate)
    };

    // Check existing target or deepest existing ancestor via canonicalize so symlinks cannot escape.
    if joined.exists() || fs::symlink_metadata(&joined).is_ok() {
        let target_canon = fs::canonicalize(&joined).map_err(|e| {
            CliFailure::path_escape(format!(
                "Failed to canonicalize '{}': {e}",
                joined.display()
            ))
        })?;
        if !target_canon.starts_with(&root_canon) {
            return Err(CliFailure::path_escape(format!(
                "Target '{}' resolves outside project root '{}'",
                joined.display(),
                root_canon.display()
            )));
        }
        return Ok(target_canon);
    }

    // Walk upward to the deepest existing ancestor and verify it stays inside `root_canon`.
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cursor = joined.as_path();
    while !cursor.exists() {
        let Some(name) = cursor.file_name() else {
            return Err(CliFailure::path_escape(format!(
                "Target '{}' has no existing ancestor inside project root",
                joined.display()
            )));
        };
        tail.push(name.to_os_string());
        let Some(parent) = cursor.parent() else {
            return Err(CliFailure::path_escape(format!(
                "Target '{}' escapes filesystem root",
                joined.display()
            )));
        };
        cursor = parent;
    }

    let ancestor_canon = fs::canonicalize(cursor).map_err(|e| {
        CliFailure::path_escape(format!(
            "Failed to canonicalize ancestor '{}': {e}",
            cursor.display()
        ))
    })?;
    if !ancestor_canon.starts_with(&root_canon) {
        return Err(CliFailure::path_escape(format!(
            "Ancestor '{}' resolves outside project root '{}'",
            cursor.display(),
            root_canon.display()
        )));
    }
    let mut resolved = ancestor_canon;
    for part in tail.into_iter().rev() {
        resolved.push(part);
    }
    Ok(resolved)
}

/// Writes `bytes` to `target` using `tmp + fsync + atomic rename` to guarantee tear-free reads.
pub fn atomic_write_bytes(target: &Path, bytes: &[u8]) -> Result<(), CliFailure> {
    let parent = target.parent().ok_or_else(|| {
        CliFailure::asset_error(
            format!("Target path '{}' has no parent directory", target.display()),
            "Use a valid file path.",
        )
    })?;
    fs::create_dir_all(parent).map_err(|e| {
        CliFailure::asset_error(
            format!("Failed to create directory '{}': {e}", parent.display()),
            "Check directory permissions.",
        )
    })?;

    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let fname = target
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let tmp_path = parent.join(format!(".{fname}.pppixel.tmp.{pid}.{seq}"));

    {
        let mut file = File::create(&tmp_path).map_err(|e| {
            CliFailure::asset_error(
                format!("Failed to create temp file '{}': {e}", tmp_path.display()),
                "Check filesystem permissions and disk space.",
            )
        })?;
        file.write_all(bytes).map_err(|e| {
            let _ = fs::remove_file(&tmp_path);
            CliFailure::asset_error(
                format!("Failed to write temp file '{}': {e}", tmp_path.display()),
                "Check disk space.",
            )
        })?;
        file.sync_all().map_err(|e| {
            let _ = fs::remove_file(&tmp_path);
            CliFailure::asset_error(
                format!("Failed to fsync temp file '{}': {e}", tmp_path.display()),
                "Check filesystem health.",
            )
        })?;
    }

    fs::rename(&tmp_path, target).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        CliFailure::asset_error(
            format!(
                "Atomic rename '{}' -> '{}' failed: {e}",
                tmp_path.display(),
                target.display()
            ),
            "Ensure target is on the same filesystem and not locked.",
        )
    })?;
    Ok(())
}

/// Loads `project.pppixel.json` from `project_root`.
pub fn read_project_manifest(project_root: &Path) -> Result<ProjectManifest, CliFailure> {
    let manifest_path = safe_resolve_in_project(project_root, Path::new("project.pppixel.json"))?;
    let raw = fs::read_to_string(&manifest_path).map_err(|e| {
        CliFailure::schema_error(
            format!("Failed to read {}: {e}", manifest_path.display()),
            "Run `pppixel project init` or pass --project <dir>.",
        )
    })?;
    let manifest: ProjectManifest = serde_json::from_str(&raw).map_err(|e| {
        CliFailure::schema_error(
            format!("Invalid project.pppixel.json: {e}"),
            "Fix JSON syntax in project.pppixel.json.",
        )
    })?;
    manifest
        .validate()
        .map_err(|e| CliFailure::schema_error(e, "Fix invalid fields in project.pppixel.json."))?;
    Ok(manifest)
}

/// Checks `expected_revision` optimistic lock, increments `manifest.revision`, and atomically persists `project.pppixel.json`.
pub fn commit_project_manifest(
    project_root: &Path,
    manifest: &mut ProjectManifest,
    expected_revision: Option<u64>,
) -> Result<u64, CliFailure> {
    if let Some(expected) = expected_revision {
        if manifest.revision != expected {
            return Err(CliFailure::revision_conflict(expected, manifest.revision));
        }
    }
    manifest.revision = manifest.revision.saturating_add(1);
    let manifest_path = safe_resolve_in_project(project_root, Path::new("project.pppixel.json"))?;
    let bytes = serde_json::to_vec_pretty(manifest).map_err(|e| {
        CliFailure::schema_error(
            format!("Failed to serialize project manifest: {e}"),
            "Check project manifest fields.",
        )
    })?;
    atomic_write_bytes(&manifest_path, &bytes)?;
    Ok(manifest.revision)
}
