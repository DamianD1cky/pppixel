pub mod window;

use std::path::{Path, PathBuf};

use pppixel_core::{EngineError, EngineResult, ErrorStage};
use pppixel_runtime::{PakVfs, ProjectSource, RuntimeEngine};

#[derive(Debug, Clone)]
pub struct PlayerLaunchConfig {
    pub source_path: PathBuf,
    pub seed: u64,
    pub window_width: u32,
    pub window_height: u32,
    pub title_override: Option<String>,
}

impl Default for PlayerLaunchConfig {
    fn default() -> Self {
        Self {
            source_path: PathBuf::from("."),
            seed: 42,
            window_width: 1280,
            window_height: 720,
            title_override: None,
        }
    }
}

/// Opens either a loose 2.5D project directory or a `PPPAK v3` archive (rejecting `<= v2` fail-fast).
pub fn open_project_source(path: &Path) -> EngineResult<ProjectSource> {
    if !path.exists() {
        return Err(EngineError::Io {
            path: path.to_path_buf(),
            source: std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "project directory or .pppak archive not found",
            ),
        });
    }
    if path.is_file() {
        let vfs = PakVfs::from_file(path)?;
        return Ok(ProjectSource::Pak(vfs));
    }
    if path.is_dir() {
        let bundled_pak = path.join("game.pppak");
        if !path.join("project.json").exists() && bundled_pak.is_file() {
            let vfs = PakVfs::from_file(&bundled_pak)?;
            return Ok(ProjectSource::Pak(vfs));
        }
        return Ok(ProjectSource::Directory(path.to_path_buf()));
    }
    Err(EngineError::Validation {
        stage: ErrorStage::Store,
        message: format!("unsupported project source path '{}'", path.display()),
    })
}

/// Resolves default player source: explicit path if given, else sibling `game.pppak`, else CWD.
pub fn resolve_default_source_path(explicit: Option<PathBuf>) -> PathBuf {
    if let Some(p) = explicit {
        return p;
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling_pak = dir.join("game.pppak");
            if sibling_pak.is_file() {
                return sibling_pak;
            }
        }
    }
    PathBuf::from(".")
}

pub fn load_runtime_for_player(path: &Path, seed: u64) -> EngineResult<RuntimeEngine> {
    let source = open_project_source(path)?;
    RuntimeEngine::load_from_source(&source, seed)
}

pub fn run_player(config: PlayerLaunchConfig) -> EngineResult<()> {
    let engine = load_runtime_for_player(&config.source_path, config.seed)?;
    window::run_native_window(config, engine)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_project_source_rejects_missing_path() {
        let err = open_project_source(Path::new("/nonexistent/pppixel/path.pppak")).unwrap_err();
        assert_eq!(err.error_code(), "E_IO");
    }
}
