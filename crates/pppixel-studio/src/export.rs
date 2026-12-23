
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use pppixel_core::sha256_hex;
use pppixel_player::{pack_project_dir, unpack_archive_bytes};
use serde::{Deserialize, Serialize};

static EXPORT_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportPppakReport {
    pub out_path: PathBuf,
    pub bytes: usize,
    pub sha256: String,
    pub entry_count: usize,
    pub version: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportNativeReport {
    pub out_dir: PathBuf,
    pub pak_path: PathBuf,
    pub pak_bytes: usize,
    pub pak_sha256: String,
    pub entry_count: usize,
    pub player_binary_copied: bool,
    pub player_binary_path: Option<PathBuf>,
    pub launcher_path: PathBuf,
    pub manifest_path: PathBuf,
}

fn atomic_write_file(target: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = target
        .parent()
        .ok_or_else(|| format!("Target '{}' has no parent directory", target.display()))?;
    fs::create_dir_all(parent)
        .map_err(|e| format!("Failed to create '{}': {e}", parent.display()))?;
    let seq = EXPORT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let fname = target
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("export");
    let tmp = parent.join(format!(".{fname}.pppixel.tmp.{}.{seq}", std::process::id()));
    {
        let mut f = File::create(&tmp)
            .map_err(|e| format!("Failed to create temp '{}': {e}", tmp.display()))?;
        f.write_all(bytes)
            .map_err(|e| format!("Failed to write temp '{}': {e}", tmp.display()))?;
        f.sync_all()
            .map_err(|e| format!("Failed to fsync temp '{}': {e}", tmp.display()))?;
    }
    fs::rename(&tmp, target).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("Atomic rename to '{}' failed: {e}", target.display())
    })
}

/// Packs a PPPixel project directory into a verified `PPPAK v2` binary archive.
pub fn export_pppak_v2(project_dir: &Path, out_path: &Path) -> Result<ExportPppakReport, String> {
    let bytes = pack_project_dir(project_dir)?;
    // Verify round-trip CRC32 and manifest integrity before writing to disk.
    let archive = unpack_archive_bytes(&bytes)?;
    let sha256 = sha256_hex(&bytes);
    atomic_write_file(out_path, &bytes)?;
    Ok(ExportPppakReport {
        out_path: out_path.to_path_buf(),
        bytes: bytes.len(),
        sha256,
        entry_count: archive.entries.len(),
        version: archive.version,
    })
}

/// Searches next to the current executable and workspace `target/` folders for `pppixel-player`.
pub fn locate_player_binary() -> Option<PathBuf> {
    let bin_name = if cfg!(windows) {
        "pppixel-player.exe"
    } else {
        "pppixel-player"
    };
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join(bin_name);
            if sibling.is_file() {
                return Some(sibling);
            }
            // Tests live in target/debug/deps/ -> check parent target/debug/
            if let Some(parent) = dir.parent() {
                let up = parent.join(bin_name);
                if up.is_file() {
                    return Some(up);
                }
            }
        }
    }
    for rel in [
        format!("target/release/{bin_name}"),
        format!("target/debug/{bin_name}"),
    ] {
        let p = PathBuf::from(rel);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Exports a standalone native game bundle containing `game.pppak`, `pppixel-player` (when built),
/// a launcher script, and `bundle_manifest.json`.
pub fn export_native_game_bundle(
    project_dir: &Path,
    out_dir: &Path,
) -> Result<ExportNativeReport, String> {
    fs::create_dir_all(out_dir)
        .map_err(|e| format!("Failed to create bundle dir '{}': {e}", out_dir.display()))?;
    let pak_path = out_dir.join("game.pppak");
    let pak = export_pppak_v2(project_dir, &pak_path)?;

    let bin_name = if cfg!(windows) {
        "pppixel-player.exe"
    } else {
        "pppixel-player"
    };
    let (player_binary_copied, player_binary_path) = match locate_player_binary() {
        Some(src) => {
            let dst = out_dir.join(bin_name);
            fs::copy(&src, &dst).map_err(|e| {
                format!(
                    "Failed to copy '{}' -> '{}': {e}",
                    src.display(),
                    dst.display()
                )
            })?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&dst, fs::Permissions::from_mode(0o755));
            }
            (true, Some(dst))
        }
        None => (false, None),
    };

    let launcher_path = if cfg!(windows) {
        let p = out_dir.join("play.bat");
        let content = "@echo off\r\n\"%~dp0pppixel-player.exe\" play \"%~dp0game.pppak\"\r\n";
        atomic_write_file(&p, content.as_bytes())?;
        p
    } else {
        let p = out_dir.join("play.sh");
        let content = "#!/usr/bin/env bash\nset -euo pipefail\nDIR=\"$(cd \"$(dirname \"$0\")\" && pwd)\"\nexec \"$DIR/pppixel-player\" play \"$DIR/game.pppak\"\n";
        atomic_write_file(&p, content.as_bytes())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&p, fs::Permissions::from_mode(0o755));
        }
        p
    };

    let manifest_path = out_dir.join("bundle_manifest.json");
    let report = ExportNativeReport {
        out_dir: out_dir.to_path_buf(),
        pak_path,
        pak_bytes: pak.bytes,
        pak_sha256: pak.sha256,
        entry_count: pak.entry_count,
        player_binary_copied,
        player_binary_path,
        launcher_path,
        manifest_path: manifest_path.clone(),
    };
    let manifest_bytes = serde_json::to_vec_pretty(&report)
        .map_err(|e| format!("Failed to serialize bundle_manifest.json: {e}"))?;
    atomic_write_file(&manifest_path, &manifest_bytes)?;
    Ok(report)
}
