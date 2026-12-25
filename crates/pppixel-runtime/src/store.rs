use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use pppixel_core::{
    safe_resolve_in_project, sha256_hex, AnimAssetSet, AssetRegistry, CompiledAsset25D,
    CompiledTileSet, EngineError, EngineResult, ErrorStage, ProjectManifestV5, SceneDocument,
    SceneSwatchTable, SurfaceEncoding, SwatchEntry,
};
use pppixel_gfx::{AtlasPageColorInput, AtlasPageUpload, GpuAtlasManager};
use serde::{Deserialize, Serialize};

use crate::pak_vfs::PakVfs;

pub const BAKED_BUNDLE_REL_PATH: &str = "assets/baked/bundle.json";
pub const BAKED_BUNDLE_VERSION: u32 = 1;

static TMP_WRITE_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BakedAtlasPageRef {
    pub page_index: u16,
    pub width: u32,
    pub height: u32,
    pub encoding: SurfaceEncoding,
    pub color_file: String,
    pub normal_mat_file: String,
    pub height_file: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BakedBundleMeta {
    pub version: u32,
    pub swatch_entries: Vec<SwatchEntry>,
    pub assets: Vec<CompiledAsset25D>,
    pub tilesets: Vec<CompiledTileSet>,
    pub anim_sets: BTreeMap<String, AnimAssetSet>,
    pub pages: Vec<BakedAtlasPageRef>,
}

impl Default for BakedBundleMeta {
    fn default() -> Self {
        Self {
            version: BAKED_BUNDLE_VERSION,
            swatch_entries: Vec::new(),
            assets: Vec::new(),
            tilesets: Vec::new(),
            anim_sets: BTreeMap::new(),
            pages: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum LoadedAtlasColor {
    Indexed16(Vec<u16>),
    DirectRgba8(Vec<[u8; 4]>),
}

#[derive(Debug, Clone)]
pub struct LoadedAtlasPage {
    pub width: u32,
    pub height: u32,
    pub color: LoadedAtlasColor,
    pub normal_mat_rgba: Vec<[u8; 4]>,
    pub height_u8: Vec<u8>,
}

#[derive(Debug, Clone, Default)]
pub struct LoadedBakedBundle {
    pub registry: AssetRegistry,
    pub anim_sets: BTreeMap<String, AnimAssetSet>,
    pub pages: Vec<LoadedAtlasPage>,
}

impl LoadedBakedBundle {
    /// Uploads all loaded atlas pages and the scene swatch table onto `GpuAtlasManager`.
    pub fn upload_to_gpu(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        atlas: &mut GpuAtlasManager,
    ) -> EngineResult<()> {
        if !self.pages.is_empty() {
            let uploads: Vec<AtlasPageUpload<'_>> = self
                .pages
                .iter()
                .map(|p| AtlasPageUpload {
                    width: p.width,
                    height: p.height,
                    color: match &p.color {
                        LoadedAtlasColor::Indexed16(v) => AtlasPageColorInput::Indexed16(v),
                        LoadedAtlasColor::DirectRgba8(v) => AtlasPageColorInput::DirectRgba8(v),
                    },
                    normal_mat_rgba: &p.normal_mat_rgba,
                    height_u8: &p.height_u8,
                })
                .collect();
            atlas.upload_pages(device, queue, &uploads)?;
        }
        atlas.sync_swatch_table(device, queue, &mut self.registry.swatch_table, true);
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedFile {
    pub rel_path: String,
    pub previous_sha256: Option<String>,
    pub current_sha256: String,
}

/// Unified content-addressed project store shared by `pppixeld`, `pppixel-cli`, and `pppixel-studio`.
/// Replaces wall-clock debounce with exact SHA-256 content diffing, atomic rename writes,
/// and optimistic concurrency via monotonic `revision`.
#[derive(Debug, Clone)]
pub struct ProjectStore {
    root: PathBuf,
    file_hashes: BTreeMap<String, String>,
    scene_revisions: BTreeMap<String, u64>,
}

impl ProjectStore {
    pub fn open(root: impl AsRef<Path>) -> EngineResult<Self> {
        let root_path = root.as_ref().to_path_buf();
        if !root_path.exists() {
            return Err(EngineError::Io {
                path: root_path,
                source: std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "project root directory does not exist",
                ),
            });
        }
        Ok(Self {
            root: root_path,
            file_hashes: BTreeMap::new(),
            scene_revisions: BTreeMap::new(),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn cached_hash(&self, rel_path: &str) -> Option<&str> {
        let norm = normalize_rel(rel_path);
        self.file_hashes.get(&norm).map(String::as_str)
    }

    pub fn cached_scene_revision(&self, rel_path: &str) -> Option<u64> {
        let norm = normalize_rel(rel_path);
        self.scene_revisions.get(&norm).copied()
    }

    pub fn resolve(&self, rel_path: &str) -> EngineResult<PathBuf> {
        safe_resolve_in_project(&self.root, Path::new(rel_path))
    }

    pub fn read_bytes(&mut self, rel_path: &str) -> EngineResult<Vec<u8>> {
        let abs = self.resolve(rel_path)?;
        let bytes = std::fs::read(&abs).map_err(|source| EngineError::Io { path: abs, source })?;
        self.file_hashes
            .insert(normalize_rel(rel_path), sha256_hex(&bytes));
        Ok(bytes)
    }

    pub fn read_string(&mut self, rel_path: &str) -> EngineResult<String> {
        let bytes = self.read_bytes(rel_path)?;
        String::from_utf8(bytes).map_err(|err| EngineError::Validation {
            stage: ErrorStage::Store,
            message: format!("file '{rel_path}' is not valid UTF-8: {err}"),
        })
    }

    /// Atomic write: creates a sibling temporary file, writes bytes, fsyncs, and atomically renames.
    pub fn atomic_write_bytes(&mut self, rel_path: &str, bytes: &[u8]) -> EngineResult<String> {
        let abs = self.resolve(rel_path)?;
        let parent = abs.parent().ok_or_else(|| EngineError::Validation {
            stage: ErrorStage::Store,
            message: format!("path '{rel_path}' has no parent directory"),
        })?;
        std::fs::create_dir_all(parent).map_err(|source| EngineError::Io {
            path: parent.to_path_buf(),
            source,
        })?;

        let seq = TMP_WRITE_SEQ.fetch_add(1, Ordering::Relaxed);
        let file_name = abs
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("payload");
        let tmp_path = parent.join(format!(
            ".{file_name}.pppixel_tmp_{}_{}",
            std::process::id(),
            seq
        ));

        let write_res = (|| -> std::io::Result<()> {
            let mut file = std::fs::File::create(&tmp_path)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            Ok(())
        })();
        if let Err(source) = write_res {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(EngineError::Io {
                path: tmp_path,
                source,
            });
        }
        std::fs::rename(&tmp_path, &abs).map_err(|source| {
            let _ = std::fs::remove_file(&tmp_path);
            EngineError::Io {
                path: abs.clone(),
                source,
            }
        })?;

        let digest = sha256_hex(bytes);
        self.file_hashes
            .insert(normalize_rel(rel_path), digest.clone());
        Ok(digest)
    }

    pub fn load_project(&mut self) -> EngineResult<ProjectManifestV5> {
        let raw = self.read_string("project.json")?;
        let manifest: ProjectManifestV5 = serde_json::from_str(&raw)?;
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn save_project(
        &mut self,
        manifest: &mut ProjectManifestV5,
        expected_revision: Option<u64>,
    ) -> EngineResult<u64> {
        manifest.validate()?;
        let abs = self.resolve("project.json")?;
        let disk_revision = if abs.exists() {
            let raw = std::fs::read_to_string(&abs)
                .map_err(|source| EngineError::Io { path: abs, source })?;
            let disk: ProjectManifestV5 = serde_json::from_str(&raw)?;
            Some(disk.revision)
        } else {
            None
        };
        if let Some(expected) = expected_revision {
            let actual = disk_revision.unwrap_or(0);
            if actual != expected {
                return Err(EngineError::RevisionConflict { expected, actual });
            }
        }
        let base_rev = disk_revision.unwrap_or(0).max(manifest.revision);
        manifest.revision = base_rev.saturating_add(1);
        let json = serde_json::to_string_pretty(manifest)?;
        self.atomic_write_bytes("project.json", json.as_bytes())?;
        Ok(manifest.revision)
    }

    pub fn load_scene(&mut self, rel_path: &str) -> EngineResult<SceneDocument> {
        let raw = self.read_string(rel_path)?;
        let doc = SceneDocument::from_json_str(&raw)?;
        self.scene_revisions
            .insert(normalize_rel(rel_path), doc.metadata.revision);
        Ok(doc)
    }

    /// Optimistic-concurrency scene save. Rejects writes when `expected_revision` disagrees with
    /// the current on-disk `SceneDocument.metadata.revision`.
    pub fn save_scene(
        &mut self,
        rel_path: &str,
        doc: &mut SceneDocument,
        expected_revision: Option<u64>,
    ) -> EngineResult<u64> {
        doc.validate()?;
        let norm = normalize_rel(rel_path);
        let abs = self.resolve(&norm)?;
        let disk_revision = if abs.exists() {
            let raw = std::fs::read_to_string(&abs).map_err(|source| EngineError::Io {
                path: abs.clone(),
                source,
            })?;
            let current = SceneDocument::from_json_str(&raw)?;
            Some(current.metadata.revision)
        } else {
            None
        };
        if let Some(expected) = expected_revision {
            let actual = disk_revision.unwrap_or(0);
            if actual != expected {
                return Err(EngineError::RevisionConflict { expected, actual });
            }
        }

        let base_rev = disk_revision.unwrap_or(0).max(doc.metadata.revision);
        doc.metadata.revision = base_rev.saturating_add(1);
        let json = doc.to_json_pretty()?;
        self.atomic_write_bytes(&norm, json.as_bytes())?;
        self.scene_revisions.insert(norm, doc.metadata.revision);
        Ok(doc.metadata.revision)
    }

    /// Writes baked `AssetRegistry` metadata and raw binary atlas planes atomically.
    pub fn save_baked_bundle(
        &mut self,
        meta: &BakedBundleMeta,
        pages: &[LoadedAtlasPage],
    ) -> EngineResult<()> {
        if meta.pages.len() != pages.len() {
            return Err(EngineError::Validation {
                stage: ErrorStage::Store,
                message: format!(
                    "baked bundle page metadata count {} does not match page payload count {}",
                    meta.pages.len(),
                    pages.len()
                ),
            });
        }
        for (pref, page) in meta.pages.iter().zip(pages.iter()) {
            let color_bytes = encode_color_plane(&page.color);
            let normal_bytes = flatten_rgba4(&page.normal_mat_rgba);
            self.atomic_write_bytes(&pref.color_file, &color_bytes)?;
            self.atomic_write_bytes(&pref.normal_mat_file, &normal_bytes)?;
            self.atomic_write_bytes(&pref.height_file, &page.height_u8)?;
        }
        let json = serde_json::to_string_pretty(meta)?;
        self.atomic_write_bytes(BAKED_BUNDLE_REL_PATH, json.as_bytes())?;
        Ok(())
    }

    pub fn load_baked_bundle(&mut self) -> EngineResult<LoadedBakedBundle> {
        let abs = self.resolve(BAKED_BUNDLE_REL_PATH)?;
        if !abs.exists() {
            return Ok(LoadedBakedBundle::default());
        }
        let raw = self.read_string(BAKED_BUNDLE_REL_PATH)?;
        let meta: BakedBundleMeta = serde_json::from_str(&raw)?;
        decode_baked_bundle(meta, |rel| self.read_bytes(rel))
    }

    pub fn load_scripts_map(&mut self) -> EngineResult<BTreeMap<String, String>> {
        let scripts_root = self.resolve("scripts")?;
        if !scripts_root.exists() {
            return Ok(BTreeMap::new());
        }
        let mut rel_files = Vec::new();
        collect_files_with_ext(&self.root, &scripts_root, &["luau", "lua"], &mut rel_files)?;
        rel_files.sort();
        let mut out = BTreeMap::new();
        for rel in rel_files {
            let src = self.read_string(&rel)?;
            let stripped = rel.strip_prefix("scripts/").unwrap_or(&rel);
            let mod_key = stripped
                .strip_suffix(".luau")
                .or_else(|| stripped.strip_suffix(".lua"))
                .unwrap_or(stripped)
                .to_string();
            out.insert(mod_key, src);
        }
        Ok(out)
    }

    /// Scans watched relative paths (or the whole standard project layout) and returns ONLY files
    /// whose SHA-256 content hash changed since the last read/scan.
    pub fn scan_changes(&mut self, watched_rel_paths: Option<&[String]>) -> EngineResult<Vec<ChangedFile>> {
        let paths = match watched_rel_paths {
            Some(list) => list.iter().map(|s| normalize_rel(s)).collect::<Vec<_>>(),
            None => self.discover_watched_files()?,
        };
        let current_set: std::collections::BTreeSet<String> = paths.iter().cloned().collect();
        let mut changed = Vec::new();
        for rel in paths {
            let abs = match self.resolve(&rel) {
                Ok(p) if p.exists() && p.is_file() => p,
                _ => continue,
            };
            let bytes = std::fs::read(&abs).map_err(|source| EngineError::Io { path: abs, source })?;
            let current = sha256_hex(&bytes);
            let prev = self.file_hashes.get(&rel).cloned();
            if prev.as_deref() != Some(current.as_str()) {
                self.file_hashes.insert(rel.clone(), current.clone());
                changed.push(ChangedFile {
                    rel_path: rel,
                    previous_sha256: prev,
                    current_sha256: current,
                });
            }
        }
        // Detect deleted files that were previously hashed.
        let deleted: Vec<String> = self
            .file_hashes
            .keys()
            .filter(|k| {
                if watched_rel_paths.is_some() {
                    current_set.contains(*k)
                        && !self
                            .resolve(k)
                            .map(|p| p.exists() && p.is_file())
                            .unwrap_or(false)
                } else {
                    !current_set.contains(*k)
                        && !self
                            .resolve(k)
                            .map(|p| p.exists() && p.is_file())
                            .unwrap_or(false)
                }
            })
            .cloned()
            .collect();
        for rel in deleted {
            let prev = self.file_hashes.remove(&rel);
            changed.push(ChangedFile {
                rel_path: rel,
                previous_sha256: prev,
                current_sha256: String::new(),
            });
        }
        Ok(changed)
    }

    fn discover_watched_files(&self) -> EngineResult<Vec<String>> {
        let mut out = Vec::new();
        for top in ["project.json", "style.dna.json", BAKED_BUNDLE_REL_PATH] {
            if let Ok(p) = self.resolve(top) {
                if p.exists() && p.is_file() {
                    out.push(top.to_string());
                }
            }
        }
        for (dir, exts) in [
            ("scenes", &["json"][..]),
            ("scripts", &["luau", "lua"][..]),
            ("assets/sources", &["png", "json", "aseprite", "ase", "tmj"][..]),
        ] {
            if let Ok(abs) = self.resolve(dir) {
                if abs.exists() && abs.is_dir() {
                    collect_files_with_ext(&self.root, &abs, exts, &mut out)?;
                }
            }
        }
        out.sort();
        out.dedup();
        Ok(out)
    }
}

/// Unified read-only project source abstracting a loose directory or a packed `PPPAK v3` archive.
#[derive(Debug, Clone)]
pub enum ProjectSource {
    Directory(PathBuf),
    Pak(PakVfs),
}

impl ProjectSource {
    pub fn read_bytes(&self, rel_path: &str) -> EngineResult<Vec<u8>> {
        let norm = normalize_rel(rel_path);
        match self {
            Self::Directory(root) => {
                let abs = safe_resolve_in_project(root, Path::new(&norm))?;
                std::fs::read(&abs).map_err(|source| EngineError::Io { path: abs, source })
            }
            Self::Pak(vfs) => Ok(vfs.get(&norm)?.to_vec()),
        }
    }

    pub fn read_string(&self, rel_path: &str) -> EngineResult<String> {
        let bytes = self.read_bytes(rel_path)?;
        String::from_utf8(bytes).map_err(|err| EngineError::Validation {
            stage: ErrorStage::Store,
            message: format!("file '{rel_path}' is not valid UTF-8: {err}"),
        })
    }

    pub fn exists(&self, rel_path: &str) -> bool {
        let norm = normalize_rel(rel_path);
        match self {
            Self::Directory(root) => safe_resolve_in_project(root, Path::new(&norm))
                .map(|p| p.exists())
                .unwrap_or(false),
            Self::Pak(vfs) => vfs.contains(&norm),
        }
    }

    pub fn load_project(&self) -> EngineResult<ProjectManifestV5> {
        let raw = self.read_string("project.json")?;
        let manifest: ProjectManifestV5 = serde_json::from_str(&raw)?;
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn load_scene(&self, rel_path: &str) -> EngineResult<SceneDocument> {
        let raw = self.read_string(rel_path)?;
        SceneDocument::from_json_str(&raw)
    }

    pub fn load_baked_bundle(&self) -> EngineResult<LoadedBakedBundle> {
        if !self.exists(BAKED_BUNDLE_REL_PATH) {
            return Ok(LoadedBakedBundle::default());
        }
        let raw = self.read_string(BAKED_BUNDLE_REL_PATH)?;
        let meta: BakedBundleMeta = serde_json::from_str(&raw)?;
        decode_baked_bundle(meta, |rel| self.read_bytes(rel))
    }

    pub fn load_scripts_map(&self) -> EngineResult<BTreeMap<String, String>> {
        match self {
            Self::Directory(root) => {
                let mut store = ProjectStore::open(root)?;
                store.load_scripts_map()
            }
            Self::Pak(vfs) => {
                let mut out = BTreeMap::new();
                for rel in vfs.list_prefix("scripts/") {
                    if !(rel.ends_with(".luau") || rel.ends_with(".lua")) {
                        continue;
                    }
                    let src = vfs.get_str(rel)?.to_string();
                    let mod_key = rel
                        .strip_prefix("scripts/")
                        .unwrap_or(rel)
                        .trim_end_matches(".luau")
                        .trim_end_matches(".lua")
                        .to_string();
                    out.insert(mod_key, src);
                }
                Ok(out)
            }
        }
    }
}

fn decode_baked_bundle<F>(meta: BakedBundleMeta, mut reader: F) -> EngineResult<LoadedBakedBundle>
where
    F: FnMut(&str) -> EngineResult<Vec<u8>>,
{
    if meta.version != BAKED_BUNDLE_VERSION {
        return Err(EngineError::Validation {
            stage: ErrorStage::Asset,
            message: format!(
                "unsupported baked bundle version {} (expected {})",
                meta.version, BAKED_BUNDLE_VERSION
            ),
        });
    }
    let mut registry = AssetRegistry::new();
    if !meta.swatch_entries.is_empty() {
        let mut swatches = SceneSwatchTable::new();
        swatches.entries = meta.swatch_entries;
        swatches.arena_dirty_start = 0;
        registry.swatch_table = swatches;
    }
    for asset in meta.assets {
        registry.register_asset(asset);
    }
    for ts in meta.tilesets {
        registry.register_tileset(ts);
    }
    registry.anim_sets = meta.anim_sets.clone();

    let mut pages = Vec::with_capacity(meta.pages.len());
    for pref in &meta.pages {
        let px_count = (pref.width as usize)
            .checked_mul(pref.height as usize)
            .ok_or_else(|| EngineError::Validation {
                stage: ErrorStage::Asset,
                message: format!(
                    "atlas page dimensions {}x{} overflow usize",
                    pref.width, pref.height
                ),
            })?;
        let color_raw = reader(&pref.color_file)?;
        let normal_raw = reader(&pref.normal_mat_file)?;
        let height_u8 = reader(&pref.height_file)?;
        let color = decode_color_plane(pref.encoding, &color_raw, px_count)?;
        let normal_mat_rgba = unflatten_rgba4(&normal_raw, px_count, &pref.normal_mat_file)?;
        if height_u8.len() != px_count {
            return Err(EngineError::Validation {
                stage: ErrorStage::Asset,
                message: format!(
                    "height plane '{}' length {} != expected {} pixels",
                    pref.height_file,
                    height_u8.len(),
                    px_count
                ),
            });
        }
        pages.push(LoadedAtlasPage {
            width: pref.width,
            height: pref.height,
            color,
            normal_mat_rgba,
            height_u8,
        });
    }

    Ok(LoadedBakedBundle {
        registry,
        anim_sets: meta.anim_sets,
        pages,
    })
}

fn encode_color_plane(color: &LoadedAtlasColor) -> Vec<u8> {
    match color {
        LoadedAtlasColor::Indexed16(vals) => {
            let mut out = Vec::with_capacity(vals.len() * 2);
            for &v in vals {
                out.extend_from_slice(&v.to_le_bytes());
            }
            out
        }
        LoadedAtlasColor::DirectRgba8(vals) => flatten_rgba4(vals),
    }
}

fn decode_color_plane(
    encoding: SurfaceEncoding,
    raw: &[u8],
    px_count: usize,
) -> EngineResult<LoadedAtlasColor> {
    match encoding {
        SurfaceEncoding::Indexed16 => {
            let expected_bytes = px_count.checked_mul(2).ok_or_else(|| EngineError::Validation {
                stage: ErrorStage::Asset,
                message: "indexed16 plane size overflow".to_string(),
            })?;
            if raw.len() != expected_bytes {
                return Err(EngineError::Validation {
                    stage: ErrorStage::Asset,
                    message: format!(
                        "indexed16 plane length {} != expected {} bytes",
                        raw.len(),
                        expected_bytes
                    ),
                });
            }
            let mut vals = Vec::with_capacity(px_count);
            for &chunk in raw.as_chunks::<2>().0 {
                vals.push(u16::from_le_bytes(chunk));
            }
            Ok(LoadedAtlasColor::Indexed16(vals))
        }
        SurfaceEncoding::DirectRgba8 => Ok(LoadedAtlasColor::DirectRgba8(unflatten_rgba4(
            raw,
            px_count,
            "color.direct_rgba8",
        )?)),
    }
}

fn flatten_rgba4(vals: &[[u8; 4]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(vals.len() * 4);
    for px in vals {
        out.extend_from_slice(px);
    }
    out
}

fn unflatten_rgba4(raw: &[u8], px_count: usize, label: &str) -> EngineResult<Vec<[u8; 4]>> {
    let expected_bytes = px_count.checked_mul(4).ok_or_else(|| EngineError::Validation {
        stage: ErrorStage::Asset,
        message: format!("plane '{label}' byte length overflow"),
    })?;
    if raw.len() != expected_bytes {
        return Err(EngineError::Validation {
            stage: ErrorStage::Asset,
            message: format!(
                "plane '{label}' length {} != expected {} bytes",
                raw.len(),
                expected_bytes
            ),
        });
    }
    let mut out = Vec::with_capacity(px_count);
    for &chunk in raw.as_chunks::<4>().0 {
        out.push(chunk);
    }
    Ok(out)
}

fn normalize_rel(rel: &str) -> String {
    rel.replace('\\', "/").trim_start_matches("./").to_string()
}

fn collect_files_with_ext(
    project_root: &Path,
    dir: &Path,
    exts: &[&str],
    out: &mut Vec<String>,
) -> EngineResult<()> {
    let entries = std::fs::read_dir(dir).map_err(|source| EngineError::Io {
        path: dir.to_path_buf(),
        source,
    })?;
    let canonical_root = project_root
        .canonicalize()
        .unwrap_or_else(|_| project_root.to_path_buf());
    for entry in entries {
        let entry = entry.map_err(|source| EngineError::Io {
            path: dir.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path).map_err(|source| EngineError::Io {
            path: path.clone(),
            source,
        })?;
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            collect_files_with_ext(project_root, &path, exts, out)?;
        } else if meta.is_file() {
            let matches = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| exts.iter().any(|allowed| e.eq_ignore_ascii_case(allowed)))
                .unwrap_or(false);
            if matches {
                let canonical = path.canonicalize().unwrap_or(path);
                if let Ok(rel) = canonical.strip_prefix(&canonical_root) {
                    out.push(rel.to_string_lossy().replace('\\', "/"));
                }
            }
        }
    }
    Ok(())
}
