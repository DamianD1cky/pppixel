use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

pub use pppixel_core::{ProjectManifest, ProjectSceneEntry};
use pppixel_core::{StyleDna, World, CURRENT_SCHEMA_VERSION, FIXED_PHYSICS_DT};
use pppixel_script::{
    compute_world_state_hash, step_world_fixed, LuauRuntime, ScriptConfig, ScriptInput,
};
use serde::{Deserialize, Serialize};

pub mod window;

const PPPAK_MAGIC: &[u8; 4] = b"PPPK";
const PPPAK_VERSION_V1: u32 = 1;
const PPPAK_VERSION_V2: u32 = 2;
const ENTRY_FLAG_UTF8_TEXT: u8 = 0;
const ENTRY_FLAG_RAW_BINARY: u8 = 1;

#[derive(Clone, Debug)]
pub struct LoadedProjectScene {
    pub title: String,
    pub scene_name: String,
    pub world: World,
    pub script_source: Option<String>,
    pub script_path: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryPayloadKind {
    Utf8Text,
    RawBinary,
}

impl EntryPayloadKind {
    fn as_flag(self) -> u8 {
        match self {
            Self::Utf8Text => ENTRY_FLAG_UTF8_TEXT,
            Self::RawBinary => ENTRY_FLAG_RAW_BINARY,
        }
    }

    fn from_flag(flag: u8) -> Result<Self, String> {
        match flag {
            ENTRY_FLAG_UTF8_TEXT => Ok(Self::Utf8Text),
            ENTRY_FLAG_RAW_BINARY => Ok(Self::RawBinary),
            other => Err(format!("Unsupported PPPAK v2 entry flags: {other}")),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackedEntry {
    pub rel_path: String,
    pub kind: EntryPayloadKind,
    pub data: Vec<u8>,
}

impl PackedEntry {
    pub fn as_utf8(&self) -> Result<&str, String> {
        std::str::from_utf8(&self.data)
            .map_err(|e| format!("Archive entry '{}' is not valid UTF-8: {e}", self.rel_path))
    }
}

#[derive(Clone, Debug)]
pub struct PackedArchive {
    pub version: u32,
    pub manifest: ProjectManifest,
    pub entries: Vec<PackedEntry>,
}

impl PackedArchive {
    pub fn find_entry(&self, rel_path: &str) -> Option<&PackedEntry> {
        let needle = normalize_rel_string(rel_path).ok()?;
        self.entries.iter().find(|entry| entry.rel_path == needle)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PackedFileV1 {
    rel_path: String,
    content: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PackedArchivePayloadV1 {
    manifest: ProjectManifest,
    files: Vec<PackedFileV1>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SimulationReport {
    pub schema_version: u32,
    pub template_name: String,
    pub frames_simulated: u32,
    pub elapsed_sim_time: f32,
    pub entity_count: usize,
    pub light_count: usize,
    pub zone_count: usize,
    pub collision_count: usize,
    pub state_hash: String,
    pub script_executed: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub script_logs: Vec<String>,
}

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

pub fn validate_relative_path(rel: &str) -> Result<PathBuf, String> {
    let candidate = Path::new(rel);
    if candidate.is_absolute() {
        return Err(format!("Absolute path not allowed in archive: {rel}"));
    }
    let mut clean = PathBuf::new();
    for comp in candidate.components() {
        match comp {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("Path traversal rejected: {rel}"));
            }
        }
    }
    if clean.as_os_str().is_empty() {
        return Err("Empty archive path rejected".to_string());
    }
    Ok(clean)
}

fn normalize_rel_string(rel: &str) -> Result<String, String> {
    let clean = validate_relative_path(rel)?;
    let mut parts = Vec::new();
    for comp in clean.components() {
        if let Component::Normal(part) = comp {
            let text = part
                .to_str()
                .ok_or_else(|| format!("Non-UTF-8 path component in archive path: {rel}"))?;
            parts.push(text);
        }
    }
    if parts.is_empty() {
        return Err("Empty archive path rejected".to_string());
    }
    Ok(parts.join("/"))
}

fn classify_asset_kind(rel_path: &str, bytes: &[u8]) -> Result<EntryPayloadKind, String> {
    let ext = Path::new(rel_path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    match ext.as_deref() {
        Some("vox") => Ok(EntryPayloadKind::RawBinary),
        Some("json" | "wgsl" | "luau" | "lua" | "ts" | "js" | "txt" | "toml" | "md") => {
            std::str::from_utf8(bytes)
                .map_err(|e| format!("Text asset '{rel_path}' is not valid UTF-8: {e}"))?;
            Ok(EntryPayloadKind::Utf8Text)
        }
        _ => Ok(EntryPayloadKind::RawBinary),
    }
}

fn collect_dir_entries(
    project_root_canon: &Path,
    project_dir: &Path,
    sub_dir_name: &str,
    out: &mut BTreeMap<String, (EntryPayloadKind, Vec<u8>)>,
) -> Result<(), String> {
    let root = project_dir.join(sub_dir_name);
    if !root.is_dir() {
        return Ok(());
    }
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        let mut dir_entries: Vec<PathBuf> = fs::read_dir(&dir)
            .map_err(|e| format!("Failed to read directory {}: {e}", dir.display()))?
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .collect();
        dir_entries.sort();
        for path in dir_entries {
            let canon = fs::canonicalize(&path)
                .map_err(|e| format!("Failed to canonicalize {}: {e}", path.display()))?;
            if !canon.starts_with(project_root_canon) {
                return Err(format!(
                    "Asset path '{}' escapes project directory",
                    path.display()
                ));
            }
            if path.is_dir() {
                stack.push(path);
            } else if path.is_file() {
                let rel_os = path.strip_prefix(project_dir).map_err(|e| {
                    format!("Failed to compute relative path for {}: {e}", path.display())
                })?;
                let rel_raw = rel_os
                    .to_str()
                    .ok_or_else(|| format!("Non-UTF-8 path: {}", path.display()))?;
                let rel_norm = normalize_rel_string(rel_raw)?;
                let data = fs::read(&path)
                    .map_err(|e| format!("Failed to read asset {}: {e}", path.display()))?;
                let kind = classify_asset_kind(&rel_norm, &data)?;
                out.entry(rel_norm).or_insert((kind, data));
            }
        }
    }
    Ok(())
}

fn encode_pppak_v2(entries: &[PackedEntry]) -> Result<Vec<u8>, String> {
    if entries.len() > u32::MAX as usize {
        return Err("Too many entries for PPPAK v2 archive".to_string());
    }
    let mut total_size = 12usize;
    for entry in entries {
        total_size = total_size.saturating_add(2 + entry.rel_path.len() + 1 + 4 + entry.data.len() + 4);
    }
    let mut out = Vec::with_capacity(total_size);
    out.extend_from_slice(PPPAK_MAGIC);
    out.extend_from_slice(&PPPAK_VERSION_V2.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for entry in entries {
        let path_bytes = entry.rel_path.as_bytes();
        let path_len = u16::try_from(path_bytes.len())
            .map_err(|_| format!("Archive path too long (> 65535 bytes): {}", entry.rel_path))?;
        let payload_len = u32::try_from(entry.data.len())
            .map_err(|_| format!("Archive entry too large (> 4 GiB): {}", entry.rel_path))?;
        let crc = crc32_ieee(&entry.data);
        out.extend_from_slice(&path_len.to_le_bytes());
        out.extend_from_slice(path_bytes);
        out.push(entry.kind.as_flag());
        out.extend_from_slice(&payload_len.to_le_bytes());
        out.extend_from_slice(&entry.data);
        out.extend_from_slice(&crc.to_le_bytes());
    }
    Ok(out)
}

pub fn verify_and_simulate_scene(raw_json: &str, frames: u32) -> Result<SimulationReport, String> {
    verify_and_simulate_scene_with_script(raw_json, None, frames, ScriptConfig::default().seed)
}

pub fn verify_and_simulate_scene_with_script(
    raw_json: &str,
    script_source: Option<&str>,
    frames: u32,
    seed: u64,
) -> Result<SimulationReport, String> {
    let mut world = World::migrate_from_json(raw_json)?;
    if world.schema_version < CURRENT_SCHEMA_VERSION {
        return Err(format!(
            "Expected schema version >= {}, got {}",
            CURRENT_SCHEMA_VERSION, world.schema_version
        ));
    }
    let mut script_logs = Vec::new();
    let script_executed = if let Some(src) = script_source {
        let mut runtime = LuauRuntime::from_source(
            src,
            ScriptConfig {
                seed,
                ..Default::default()
            },
        )
        .map_err(|e| format!("Luau script load error: {e}"))?;
        let input = ScriptInput::default();
        for _ in 0..frames {
            let out = step_world_fixed(&mut world, &mut runtime, &input)
                .map_err(|e| format!("Luau script execution error: {e}"))?;
            for msg in out.logs {
                if script_logs.len() < 64 {
                    script_logs.push(msg);
                }
            }
        }
        let _ = runtime.call_destroy(&world);
        true
    } else {
        for _ in 0..frames {
            world.step(FIXED_PHYSICS_DT);
        }
        false
    };
    let state_hash = compute_world_state_hash(&world);
    Ok(SimulationReport {
        schema_version: world.schema_version,
        template_name: world.template_name.clone(),
        frames_simulated: frames,
        elapsed_sim_time: world.time,
        entity_count: world.entities.len(),
        light_count: world.lights.len(),
        zone_count: world.zones.len(),
        collision_count: world.collisions.len(),
        state_hash,
        script_executed,
        script_logs,
    })
}

pub fn pack_project_dir(project_dir: &Path) -> Result<Vec<u8>, String> {
    let project_root_canon = fs::canonicalize(project_dir)
        .map_err(|e| format!("Failed to resolve project dir {}: {e}", project_dir.display()))?;
    let manifest_path = project_dir.join("project.pppixel.json");
    let manifest_raw = fs::read_to_string(&manifest_path)
        .map_err(|e| format!("Failed to read {}: {e}", manifest_path.display()))?;
    let manifest: ProjectManifest = serde_json::from_str(&manifest_raw)
        .map_err(|e| format!("Invalid project.pppixel.json: {e}"))?;
    manifest.validate()?;

    let mut entry_map: BTreeMap<String, (EntryPayloadKind, Vec<u8>)> = BTreeMap::new();
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|e| format!("Failed to serialize project manifest: {e}"))?;
    entry_map.insert(
        "project.pppixel.json".to_string(),
        (EntryPayloadKind::Utf8Text, manifest_bytes),
    );

    if !manifest.style_dna.trim().is_empty() {
        let style_rel = validate_relative_path(&manifest.style_dna)?;
        let style_path = project_dir.join(&style_rel);
        if style_path.is_file() {
            let style_raw = fs::read_to_string(&style_path)
                .map_err(|e| format!("Failed to read style DNA {}: {e}", style_path.display()))?;
            let style: StyleDna = serde_json::from_str(&style_raw)
                .map_err(|e| format!("Invalid style DNA {}: {e}", manifest.style_dna))?;
            style
                .validate()
                .map_err(|errs| format!("Invalid style DNA {}: {}", manifest.style_dna, errs.join("; ")))?;
            let style_norm = normalize_rel_string(&manifest.style_dna)?;
            entry_map.insert(style_norm, (EntryPayloadKind::Utf8Text, style_raw.into_bytes()));
        }
    }

    for entry in &manifest.scenes {
        let scene_rel = validate_relative_path(&entry.scene_file)?;
        let scene_norm = normalize_rel_string(&entry.scene_file)?;
        let scene_raw = fs::read_to_string(project_dir.join(&scene_rel))
            .map_err(|e| format!("Missing scene file {}: {e}", entry.scene_file))?;
        let migrated = World::migrate_from_json(&scene_raw)?;
        let persistent_json = migrated
            .to_persistent_json()
            .map_err(|e| format!("Failed to serialize scene {}: {e}", entry.name))?;
        entry_map.insert(
            scene_norm,
            (EntryPayloadKind::Utf8Text, persistent_json.into_bytes()),
        );

        if !entry.script_file.trim().is_empty() {
            let script_rel = validate_relative_path(&entry.script_file)?;
            let script_norm = normalize_rel_string(&entry.script_file)?;
            let script_raw = fs::read_to_string(project_dir.join(&script_rel))
                .map_err(|e| format!("Missing script file {}: {e}", entry.script_file))?;
            entry_map.insert(
                script_norm,
                (EntryPayloadKind::Utf8Text, script_raw.into_bytes()),
            );
        }
    }

    collect_dir_entries(&project_root_canon, project_dir, "assets", &mut entry_map)?;
    collect_dir_entries(&project_root_canon, project_dir, "shaders", &mut entry_map)?;

    let entries: Vec<PackedEntry> = entry_map
        .into_iter()
        .map(|(rel_path, (kind, data))| PackedEntry {
            rel_path,
            kind,
            data,
        })
        .collect();
    encode_pppak_v2(&entries)
}

fn unpack_archive_v1(bytes: &[u8]) -> Result<PackedArchive, String> {
    if bytes.len() < 16 {
        return Err("PPPAK v1 archive truncated (< 16 bytes)".to_string());
    }
    let payload_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    let expected_crc = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
    if bytes.len() != 16 + payload_len {
        return Err(format!(
            "Archive payload length mismatch: header={payload_len}, actual={}",
            bytes.len() - 16
        ));
    }
    let payload_slice = &bytes[16..];
    let actual_crc = crc32_ieee(payload_slice);
    if actual_crc != expected_crc {
        return Err(format!(
            "Archive CRC32 checksum mismatch: expected={expected_crc:#010x}, actual={actual_crc:#010x}"
        ));
    }
    let payload: PackedArchivePayloadV1 = serde_json::from_slice(payload_slice)
        .map_err(|e| format!("Corrupted archive JSON payload: {e}"))?;
    payload.manifest.validate()?;

    let mut entries = Vec::with_capacity(payload.files.len() + 1);
    let manifest_bytes = serde_json::to_vec_pretty(&payload.manifest)
        .map_err(|e| format!("Failed to serialize v1 manifest: {e}"))?;
    entries.push(PackedEntry {
        rel_path: "project.pppixel.json".to_string(),
        kind: EntryPayloadKind::Utf8Text,
        data: manifest_bytes,
    });
    for file in &payload.files {
        let norm = normalize_rel_string(&file.rel_path)?;
        entries.push(PackedEntry {
            rel_path: norm,
            kind: EntryPayloadKind::Utf8Text,
            data: file.content.as_bytes().to_vec(),
        });
    }
    Ok(PackedArchive {
        version: PPPAK_VERSION_V1,
        manifest: payload.manifest,
        entries,
    })
}

fn unpack_archive_v2(bytes: &[u8]) -> Result<PackedArchive, String> {
    if bytes.len() < 12 {
        return Err("PPPAK v2 archive truncated (< 12 bytes)".to_string());
    }
    let entry_count = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    let mut cursor = 12usize;
    let mut entries = Vec::with_capacity(entry_count.min(4096));
    let mut seen_paths = HashSet::with_capacity(entry_count.min(4096));

    for index in 0..entry_count {
        if cursor + 2 > bytes.len() {
            return Err(format!("PPPAK v2 truncated reading path_len at entry {index}"));
        }
        let path_len = u16::from_le_bytes([bytes[cursor], bytes[cursor + 1]]) as usize;
        cursor += 2;

        if cursor + path_len + 1 + 4 > bytes.len() {
            return Err(format!("PPPAK v2 truncated reading header at entry {index}"));
        }
        let path_raw = std::str::from_utf8(&bytes[cursor..cursor + path_len])
            .map_err(|e| format!("Invalid UTF-8 path at entry {index}: {e}"))?;
        let rel_path = normalize_rel_string(path_raw)?;
        if !seen_paths.insert(rel_path.clone()) {
            return Err(format!("Duplicate archive entry path: {rel_path}"));
        }
        cursor += path_len;

        let kind = EntryPayloadKind::from_flag(bytes[cursor])?;
        cursor += 1;

        let payload_len = u32::from_le_bytes([
            bytes[cursor],
            bytes[cursor + 1],
            bytes[cursor + 2],
            bytes[cursor + 3],
        ]) as usize;
        cursor += 4;

        let end_payload = cursor
            .checked_add(payload_len)
            .ok_or_else(|| format!("PPPAK v2 payload_len overflow at entry '{rel_path}'"))?;
        let end_crc = end_payload
            .checked_add(4)
            .ok_or_else(|| format!("PPPAK v2 crc offset overflow at entry '{rel_path}'"))?;
        if end_crc > bytes.len() {
            return Err(format!(
                "PPPAK v2 truncated payload/CRC at entry '{rel_path}'"
            ));
        }
        let payload_slice = &bytes[cursor..end_payload];
        let expected_crc = u32::from_le_bytes([
            bytes[end_payload],
            bytes[end_payload + 1],
            bytes[end_payload + 2],
            bytes[end_payload + 3],
        ]);
        let actual_crc = crc32_ieee(payload_slice);
        if actual_crc != expected_crc {
            return Err(format!(
                "Archive entry '{rel_path}' CRC32 checksum mismatch: expected={expected_crc:#010x}, actual={actual_crc:#010x}"
            ));
        }
        if kind == EntryPayloadKind::Utf8Text {
            std::str::from_utf8(payload_slice).map_err(|e| {
                format!("UTF-8 text entry '{rel_path}' contains invalid UTF-8: {e}")
            })?;
        }
        entries.push(PackedEntry {
            rel_path,
            kind,
            data: payload_slice.to_vec(),
        });
        cursor = end_crc;
    }

    if cursor != bytes.len() {
        return Err(format!(
            "PPPAK v2 archive has {} unexpected trailing bytes",
            bytes.len() - cursor
        ));
    }

    let manifest_entry = entries
        .iter()
        .find(|entry| entry.rel_path == "project.pppixel.json")
        .ok_or_else(|| "PPPAK v2 archive missing project.pppixel.json".to_string())?;
    let manifest: ProjectManifest = serde_json::from_str(manifest_entry.as_utf8()?)
        .map_err(|e| format!("Invalid project.pppixel.json in archive: {e}"))?;
    manifest.validate()?;

    Ok(PackedArchive {
        version: PPPAK_VERSION_V2,
        manifest,
        entries,
    })
}

pub fn unpack_archive_bytes(bytes: &[u8]) -> Result<PackedArchive, String> {
    if bytes.len() < 12 {
        return Err("Archive truncated (< 12 bytes)".to_string());
    }
    if &bytes[0..4] != PPPAK_MAGIC {
        return Err("Invalid PPPK magic header".to_string());
    }
    let version = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    match version {
        PPPAK_VERSION_V1 => unpack_archive_v1(bytes),
        PPPAK_VERSION_V2 => unpack_archive_v2(bytes),
        other => Err(format!("Unsupported PPPK archive version: {other}")),
    }
}

pub fn unpack_archive_to_dir(bytes: &[u8], out_dir: &Path) -> Result<ProjectManifest, String> {
    let archive = unpack_archive_bytes(bytes)?;
    fs::create_dir_all(out_dir)
        .map_err(|e| format!("Failed to create output dir {}: {e}", out_dir.display()))?;
    let mut wrote_manifest = false;
    for entry in &archive.entries {
        let rel = validate_relative_path(&entry.rel_path)?;
        if entry.rel_path == "project.pppixel.json" {
            wrote_manifest = true;
        }
        let target = out_dir.join(rel);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create dir {}: {e}", parent.display()))?;
        }
        fs::write(&target, &entry.data)
            .map_err(|e| format!("Failed to write {}: {e}", target.display()))?;
    }
    if !wrote_manifest {
        let manifest_text = serde_json::to_string_pretty(&archive.manifest)
            .map_err(|e| format!("Failed to format manifest: {e}"))?;
        fs::write(out_dir.join("project.pppixel.json"), manifest_text)
            .map_err(|e| format!("Failed to write manifest: {e}"))?;
    }
    Ok(archive.manifest)
}

fn discover_project_root(scene_path: &Path) -> Option<PathBuf> {
    let parent = scene_path.parent()?;
    if parent.join("project.pppixel.json").is_file() || parent.join("style.dna.json").is_file() {
        return Some(parent.to_path_buf());
    }
    if let Some(grandparent) = parent.parent() {
        if grandparent.join("project.pppixel.json").is_file()
            || grandparent.join("style.dna.json").is_file()
        {
            return Some(grandparent.to_path_buf());
        }
    }
    Some(parent.to_path_buf())
}

pub fn load_world_from_source(
    source_path: &Path,
    scene_override: Option<&str>,
) -> Result<LoadedProjectScene, String> {
    let bytes = fs::read(source_path)
        .map_err(|e| format!("Failed to read {}: {e}", source_path.display()))?;

    let is_pppak = bytes.len() >= 4 && &bytes[0..4] == PPPAK_MAGIC
        || source_path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.eq_ignore_ascii_case("pppak"))
            .unwrap_or(false);

    if is_pppak {
        let archive = unpack_archive_bytes(&bytes)?;
        let target_name = scene_override.unwrap_or(&archive.manifest.active_scene_name);
        let entry = archive
            .manifest
            .scenes
            .iter()
            .find(|scene| scene.name == target_name)
            .or_else(|| archive.manifest.scenes.first())
            .ok_or_else(|| "Archive contains no scenes".to_string())?;
        let scene_file = archive
            .find_entry(&entry.scene_file)
            .ok_or_else(|| format!("Scene payload '{}' missing in archive", entry.scene_file))?;
        let mut world = World::migrate_from_json(scene_file.as_utf8()?)?;

        if !archive.manifest.style_dna.trim().is_empty() {
            if let Some(style_entry) = archive.find_entry(&archive.manifest.style_dna) {
                let style: StyleDna = serde_json::from_str(style_entry.as_utf8()?)
                    .map_err(|e| format!("Invalid style DNA in archive: {e}"))?;
                style
                    .validate()
                    .map_err(|errs| format!("Invalid style DNA in archive: {}", errs.join("; ")))?;
                world.style = style;
            }
        }

        for packed in &archive.entries {
            if packed.rel_path.to_ascii_lowercase().ends_with(".vox") {
                let asset_id = world.alloc_asset_id();
                world.vox_registry.register_from_vox_bytes(
                    packed.rel_path.clone(),
                    asset_id,
                    &packed.data,
                )?;
                if let Some(model) = world.vox_registry.get_mut(&packed.rel_path) {
                    model.bind_to_palette(&world.style.palette);
                }
            }
        }

        let (script_source, script_path) = if !entry.script_file.trim().is_empty()
            && entry.script_file.to_ascii_lowercase().ends_with(".luau")
        {
            if let Some(script_entry) = archive.find_entry(&entry.script_file) {
                (
                    Some(script_entry.as_utf8()?.to_string()),
                    Some(entry.script_file.clone()),
                )
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };

        return Ok(LoadedProjectScene {
            title: archive.manifest.project_name,
            scene_name: entry.name.clone(),
            world,
            script_source,
            script_path,
        });
    }

    let raw_json = String::from_utf8(bytes)
        .map_err(|e| format!("Scene file {} is not valid UTF-8: {e}", source_path.display()))?;
    let mut world = World::migrate_from_json(&raw_json)?;
    let mut script_source = None;
    let mut script_path = None;

    if let Some(project_root) = discover_project_root(source_path) {
        let style_path = project_root.join("style.dna.json");
        if style_path.is_file() {
            if let Ok(style_raw) = fs::read_to_string(&style_path) {
                if let Ok(style) = serde_json::from_str::<StyleDna>(&style_raw) {
                    if style.validate().is_ok() {
                        world.style = style;
                    }
                }
            }
        }
        let manifest_path = project_root.join("project.pppixel.json");
        if manifest_path.is_file() {
            if let Ok(manifest_raw) = fs::read_to_string(&manifest_path) {
                if let Ok(manifest) = serde_json::from_str::<ProjectManifest>(&manifest_raw) {
                    let scene_canon = fs::canonicalize(source_path).ok();
                    for sc in &manifest.scenes {
                        let candidate_scene = project_root.join(&sc.scene_file);
                        let matches = scene_canon.as_ref().is_some_and(|c| {
                            fs::canonicalize(&candidate_scene).ok().as_ref() == Some(c)
                        });
                        if matches
                            && !sc.script_file.trim().is_empty()
                            && sc.script_file.to_ascii_lowercase().ends_with(".luau")
                        {
                            if let Ok(rel) = validate_relative_path(&sc.script_file) {
                                let full_script = project_root.join(rel);
                                if let Ok(src) = fs::read_to_string(&full_script) {
                                    script_source = Some(src);
                                    script_path = Some(sc.script_file.clone());
                                }
                            }
                            break;
                        }
                    }
                }
            }
        }
        if script_source.is_none() {
            if let Some(stem) = source_path.file_stem().and_then(|s| s.to_str()) {
                let clean_stem = stem.strip_suffix(".scene").unwrap_or(stem);
                let fallback = project_root.join("scripts").join(format!("{clean_stem}.luau"));
                if fallback.is_file() {
                    if let Ok(src) = fs::read_to_string(&fallback) {
                        script_source = Some(src);
                        script_path = Some(format!("scripts/{clean_stem}.luau"));
                    }
                }
            }
        }
        let referenced_assets: Vec<String> = world
            .entities
            .iter()
            .filter_map(|ent| ent.vox_asset.clone())
            .filter(|path| !path.starts_with("embedded://"))
            .collect();
        for asset_path in referenced_assets {
            if world.vox_registry.contains(&asset_path) {
                continue;
            }
            let rel = validate_relative_path(&asset_path)?;
            let full_path = project_root.join(rel);
            if full_path.is_file() {
                let vox_bytes = fs::read(&full_path)
                    .map_err(|e| format!("Failed to read vox asset {}: {e}", full_path.display()))?;
                let asset_id = world.alloc_asset_id();
                world.vox_registry.register_from_vox_bytes(
                    asset_path.clone(),
                    asset_id,
                    &vox_bytes,
                )?;
                if let Some(model) = world.vox_registry.get_mut(&asset_path) {
                    model.bind_to_palette(&world.style.palette);
                }
            }
        }
    }

    let fallback_name = source_path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("Scene")
        .to_string();
    Ok(LoadedProjectScene {
        title: fallback_name.clone(),
        scene_name: fallback_name,
        world,
        script_source,
        script_path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};
    use pppixel_core::{VoxelModel, PROJECT_FORMAT_ID};

    fn make_temp_dir(prefix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("pppixel_{prefix}_{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn deterministic_headless_simulation_matches_across_runs() {
        let scene = World::from_template("night_raid").to_persistent_json().unwrap();
        let rep_a = verify_and_simulate_scene(&scene, 120).unwrap();
        let rep_b = verify_and_simulate_scene(&scene, 120).unwrap();
        assert_eq!(rep_a.schema_version, CURRENT_SCHEMA_VERSION);
        assert_eq!(rep_a.entity_count, rep_b.entity_count);
        assert!((rep_a.elapsed_sim_time - rep_b.elapsed_sim_time).abs() < 1e-5);
        assert!(rep_a.elapsed_sim_time > 1.9);
    }

    #[test]
    fn pppak_v2_mixed_text_and_binary_roundtrip_and_crc32_guard() {
        let src = make_temp_dir("pack_src");
        fs::create_dir_all(src.join("scenes")).unwrap();
        fs::create_dir_all(src.join("scripts")).unwrap();
        fs::create_dir_all(src.join("assets/vox")).unwrap();
        fs::create_dir_all(src.join("shaders")).unwrap();

        let mut world = World::from_template("arpg");
        world.add_vox_asset_entity("assets/vox/chest.vox", 4.0, 5.0, 0.0, 1.0);
        let scene_json = world.to_persistent_json().unwrap();
        fs::write(src.join("scenes/main.scene.json"), &scene_json).unwrap();
        fs::write(src.join("scripts/main.luau"), "--!strict\nreturn {}").unwrap();

        let style = StyleDna::preset_neon_noir();
        fs::write(
            src.join("style.dna.json"),
            serde_json::to_string_pretty(&style).unwrap(),
        )
        .unwrap();

        let vox_model = VoxelModel::sample_chest(501);
        let vox_bytes = vox_model.to_vox_bytes();
        fs::write(src.join("assets/vox/chest.vox"), &vox_bytes).unwrap();
        fs::write(
            src.join("shaders/custom.wgsl"),
            "@vertex fn vs_main() -> @builtin(position) vec4<f32> { return vec4<f32>(0.0); }",
        )
        .unwrap();

        let manifest = ProjectManifest {
            format: PROJECT_FORMAT_ID.to_string(),
            schema_version: CURRENT_SCHEMA_VERSION,
            project_name: "Demo".to_string(),
            style_dna: "style.dna.json".to_string(),
            active_scene_name: "Main".to_string(),
            scenes: vec![ProjectSceneEntry {
                name: "Main".to_string(),
                scene_file: "scenes/main.scene.json".to_string(),
                script_file: "scripts/main.luau".to_string(),
            }],
            revision: 3,
        };
        fs::write(
            src.join("project.pppixel.json"),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();

        let mut packed = pack_project_dir(&src).unwrap();
        assert_eq!(&packed[0..4], b"PPPK");
        assert_eq!(u32::from_le_bytes([packed[4], packed[5], packed[6], packed[7]]), 2);

        let parsed = unpack_archive_bytes(&packed).unwrap();
        assert_eq!(parsed.version, 2);
        let vox_entry = parsed.find_entry("assets/vox/chest.vox").expect("missing vox entry");
        assert_eq!(vox_entry.kind, EntryPayloadKind::RawBinary);
        assert_eq!(vox_entry.data, vox_bytes);
        let shader_entry = parsed.find_entry("shaders/custom.wgsl").expect("missing wgsl entry");
        assert_eq!(shader_entry.kind, EntryPayloadKind::Utf8Text);

        let out = make_temp_dir("pack_out");
        let extracted = unpack_archive_to_dir(&packed, &out).unwrap();
        assert_eq!(extracted.project_name, "Demo");
        assert!(out.join("scenes/main.scene.json").exists());
        assert!(out.join("scripts/main.luau").exists());
        assert!(out.join("style.dna.json").exists());
        assert_eq!(fs::read(out.join("assets/vox/chest.vox")).unwrap(), vox_bytes);
        assert!(out.join("shaders/custom.wgsl").exists());

        // Corrupt a payload byte (5 bytes before EOF, right before trailing 4-byte CRC32)
        let corrupt_idx = packed.len() - 5;
        packed[corrupt_idx] ^= 0x55;
        let err = unpack_archive_bytes(&packed).unwrap_err();
        assert!(err.contains("CRC32"));

        let _ = fs::remove_dir_all(&src);
        let _ = fs::remove_dir_all(&out);
    }

    #[test]
    fn pppak_v1_archive_remains_backward_compatible() {
        let scene_json = World::from_template("arpg").to_persistent_json().unwrap();
        let legacy_payload = serde_json::json!({
            "manifest": {
                "format": "pppixel-project",
                "schema_version": 2,
                "projectName": "LegacyGame",
                "activeSceneName": "Main",
                "scenes": [
                    {
                        "name": "Main",
                        "sceneFile": "scenes/main.scene.json",
                        "scriptFile": "scripts/main.ts"
                    }
                ]
            },
            "files": [
                { "rel_path": "scenes/main.scene.json", "content": scene_json },
                { "rel_path": "scripts/main.ts", "content": "export function onUpdate() {}" }
            ]
        });
        let payload_bytes = serde_json::to_vec(&legacy_payload).unwrap();
        let crc = crc32_ieee(&payload_bytes);
        let mut v1_bytes = Vec::with_capacity(16 + payload_bytes.len());
        v1_bytes.extend_from_slice(PPPAK_MAGIC);
        v1_bytes.extend_from_slice(&1u32.to_le_bytes());
        v1_bytes.extend_from_slice(&(payload_bytes.len() as u32).to_le_bytes());
        v1_bytes.extend_from_slice(&crc.to_le_bytes());
        v1_bytes.extend_from_slice(&payload_bytes);

        let unpacked = unpack_archive_bytes(&v1_bytes).unwrap();
        assert_eq!(unpacked.version, 1);
        assert_eq!(unpacked.manifest.project_name, "LegacyGame");
        assert!(unpacked.find_entry("scenes/main.scene.json").is_some());
        assert!(unpacked.find_entry("scripts/main.ts").is_some());
    }

    #[test]
    fn path_traversal_is_rejected() {
        assert!(validate_relative_path("../escape.txt").is_err());
        assert!(validate_relative_path("/etc/passwd").is_err());
        assert!(validate_relative_path("scenes/level1.scene.json").is_ok());
    }

    #[test]
    fn load_world_from_source_hydrates_style_dna_and_vox_registry() {
        let src = make_temp_dir("load_source");
        fs::create_dir_all(src.join("scenes")).unwrap();
        fs::create_dir_all(src.join("scripts")).unwrap();
        fs::create_dir_all(src.join("assets/vox")).unwrap();

        let mut world = World::from_template("night_raid");
        let prop_id = world.add_vox_asset_entity("assets/vox/chest.vox", 6.0, 6.0, 0.0, 1.0);
        let scene_json = world.to_persistent_json().unwrap();
        let scene_path = src.join("scenes/raid.scene.json");
        fs::write(&scene_path, &scene_json).unwrap();
        fs::write(src.join("scripts/raid.luau"), "return {}").unwrap();

        let style = StyleDna::preset_dungeon_ember();
        fs::write(
            src.join("style.dna.json"),
            serde_json::to_string_pretty(&style).unwrap(),
        )
        .unwrap();

        let vox_bytes = VoxelModel::sample_chest(77).to_vox_bytes();
        fs::write(src.join("assets/vox/chest.vox"), &vox_bytes).unwrap();

        let manifest = ProjectManifest {
            format: PROJECT_FORMAT_ID.to_string(),
            schema_version: CURRENT_SCHEMA_VERSION,
            project_name: "Night Raid Native".to_string(),
            style_dna: "style.dna.json".to_string(),
            active_scene_name: "Raid".to_string(),
            scenes: vec![ProjectSceneEntry {
                name: "Raid".to_string(),
                scene_file: "scenes/raid.scene.json".to_string(),
                script_file: "scripts/raid.luau".to_string(),
            }],
            revision: 1,
        };
        fs::write(
            src.join("project.pppixel.json"),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();

        let from_json = load_world_from_source(&scene_path, None).unwrap();
        assert_eq!(from_json.world.template_name, "night_raid");
        assert_eq!(from_json.world.style.name, "dungeon-ember");
        assert!(from_json.world.vox_registry.contains("assets/vox/chest.vox"));
        let prop_json = from_json
            .world
            .entities
            .iter()
            .find(|e| e.id == prop_id)
            .unwrap();
        assert!(from_json.world.resolve_entity_vox(prop_json).is_some());

        let pak_bytes = pack_project_dir(&src).unwrap();
        let pak_path = src.join("bundle.pppak");
        fs::write(&pak_path, &pak_bytes).unwrap();
        let from_pak = load_world_from_source(&pak_path, None).unwrap();
        assert_eq!(from_pak.title, "Night Raid Native");
        assert_eq!(from_pak.scene_name, "Raid");
        assert_eq!(from_pak.world.template_name, "night_raid");
        assert_eq!(from_pak.world.style.name, "dungeon-ember");
        assert_eq!(from_pak.world.entities.len(), from_json.world.entities.len());
        assert!(from_pak.world.vox_registry.contains("assets/vox/chest.vox"));
        let prop_pak = from_pak
            .world
            .entities
            .iter()
            .find(|e| e.id == prop_id)
            .unwrap();
        assert!(from_pak.world.resolve_entity_vox(prop_pak).is_some());

        let _ = fs::remove_dir_all(&src);
    }
}
