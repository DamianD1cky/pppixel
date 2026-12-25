use std::path::{Path, PathBuf};

use pppixel_cli::bake_cmd::{bake_project_sources, build_desktop_bundle};
use pppixel_core::EngineResult;

#[derive(Debug, Clone)]
pub struct ExportReport {
    pub pak_path: PathBuf,
    pub pak_sha256: String,
    pub pak_bytes: usize,
    pub entry_count: usize,
    pub player_binary_copied: Option<String>,
}

/// Exports the current 2.5D project to a deterministic `PPPAK v3` desktop bundle using the
/// canonical `pppixel-cli` bundler (producing `game.pppak`, `build_manifest.json`, and
/// copying `pppixel-player` when present).
pub fn export_desktop_pppak_v3(project_root: &Path, out_dir: &Path) -> EngineResult<ExportReport> {
    if !project_root.join("assets/baked/bundle.json").is_file()
        && project_root.join("assets/sources").is_dir()
    {
        bake_project_sources(project_root)?;
    }
    let rep = build_desktop_bundle(project_root, out_dir, None, true)?;
    Ok(ExportReport {
        pak_path: PathBuf::from(rep.pak_path),
        pak_sha256: rep.pak_sha256,
        pak_bytes: rep.pak_bytes,
        entry_count: rep.entry_count,
        player_binary_copied: rep.player_binary_copied,
    })
}
