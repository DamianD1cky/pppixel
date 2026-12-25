use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{EngineError, EngineResult, ErrorStage};
use crate::scene::CURRENT_SCHEMA_VERSION;

pub const PROJECT_FORMAT_ID: &str = "pppixel-project-25d";
pub const PROJECT_SCHEMA_VERSION: u32 = CURRENT_SCHEMA_VERSION;
pub const ASSET_MANIFEST_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectSceneEntry {
    pub name: String,
    pub scene_file: String,
    pub script_file: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectManifestV5 {
    pub format: String,
    pub schema_version: u32,
    pub project_name: String,
    pub style_dna: String,
    pub active_scene_name: String,
    pub scenes: Vec<ProjectSceneEntry>,
    pub revision: u64,
}

impl ProjectManifestV5 {
    pub fn new(project_name: impl Into<String>, active_scene: impl Into<String>) -> Self {
        Self {
            format: PROJECT_FORMAT_ID.to_string(),
            schema_version: PROJECT_SCHEMA_VERSION,
            project_name: project_name.into(),
            style_dna: "style.dna.json".to_string(),
            active_scene_name: active_scene.into(),
            scenes: Vec::new(),
            revision: 1,
        }
    }

    pub fn validate(&self) -> EngineResult<()> {
        if self.schema_version != PROJECT_SCHEMA_VERSION {
            return Err(EngineError::UnsupportedSchemaVersion {
                found: self.schema_version,
                expected: PROJECT_SCHEMA_VERSION,
            });
        }
        if self.format != PROJECT_FORMAT_ID {
            return Err(EngineError::Validation {
                stage: ErrorStage::Schema,
                message: format!(
                    "unexpected project format '{}' (expected '{}')",
                    self.format, PROJECT_FORMAT_ID
                ),
            });
        }
        if self.project_name.trim().is_empty() {
            return Err(EngineError::Validation {
                stage: ErrorStage::Schema,
                message: "project_name must not be empty".to_string(),
            });
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BakedAssetManifestEntry {
    pub key: String,
    pub tier: u8,
    pub source_path: String,
    pub output_path: String,
    pub content_sha256: String,
    pub atlas_page: u16,
    pub vram_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetManifestV5 {
    pub version: u32,
    pub baker_version: String,
    pub total_vram_bytes: u64,
    pub entries: BTreeMap<String, BakedAssetManifestEntry>,
}

impl AssetManifestV5 {
    pub fn new(baker_version: impl Into<String>) -> Self {
        Self {
            version: ASSET_MANIFEST_VERSION,
            baker_version: baker_version.into(),
            total_vram_bytes: 0,
            entries: BTreeMap::new(),
        }
    }
}

/// Safely resolves `rel_path` strictly inside `project_root`, rejecting traversal (`..`) and
/// symlink escapes outside the canonicalized root.
pub fn safe_resolve_in_project(project_root: &Path, rel_path: &Path) -> EngineResult<PathBuf> {
    if rel_path.is_absolute() {
        return Err(EngineError::PathTraversal {
            path: rel_path.to_path_buf(),
            root: project_root.to_path_buf(),
        });
    }

    let mut normalized = PathBuf::new();
    for comp in rel_path.components() {
        match comp {
            Component::Normal(part) => normalized.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(EngineError::PathTraversal {
                    path: rel_path.to_path_buf(),
                    root: project_root.to_path_buf(),
                });
            }
        }
    }

    if normalized.as_os_str().is_empty() {
        return Err(EngineError::PathTraversal {
            path: rel_path.to_path_buf(),
            root: project_root.to_path_buf(),
        });
    }

    let canonical_root = project_root
        .canonicalize()
        .unwrap_or_else(|_| project_root.to_path_buf());
    let candidate = canonical_root.join(&normalized);

    // Walk each component with `symlink_metadata` so live AND dangling symlinks escaping
    // `canonical_root` are caught before any file creation occurs.
    let mut cursor = canonical_root.clone();
    for comp in normalized.components() {
        cursor.push(comp);
        match std::fs::symlink_metadata(&cursor) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    match cursor.canonicalize() {
                        Ok(resolved) if resolved.starts_with(&canonical_root) => {}
                        _ => {
                            return Err(EngineError::PathTraversal {
                                path: rel_path.to_path_buf(),
                                root: canonical_root,
                            });
                        }
                    }
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => break,
            Err(source) => {
                return Err(EngineError::Io {
                    path: cursor,
                    source,
                });
            }
        }
    }

    if !candidate.starts_with(&canonical_root) {
        return Err(EngineError::PathTraversal {
            path: rel_path.to_path_buf(),
            root: canonical_root,
        });
    }
    Ok(candidate)
}

pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];

    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 9).div_ceil(64) * 64);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut words = [0u32; 64];
    for chunk in padded.as_chunks::<64>().0 {
        for (idx, word) in words.iter_mut().enumerate().take(16) {
            let base = idx * 4;
            *word = u32::from_be_bytes([
                chunk[base],
                chunk[base + 1],
                chunk[base + 2],
                chunk[base + 3],
            ]);
        }
        for idx in 16..64 {
            let s0 = words[idx - 15].rotate_right(7)
                ^ words[idx - 15].rotate_right(18)
                ^ (words[idx - 15] >> 3);
            let s1 = words[idx - 2].rotate_right(17)
                ^ words[idx - 2].rotate_right(19)
                ^ (words[idx - 2] >> 10);
            words[idx] = words[idx - 16]
                .wrapping_add(s0)
                .wrapping_add(words[idx - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for idx in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[idx])
                .wrapping_add(words[idx]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }

    let mut out = [0u8; 32];
    for (i, word) in state.iter().enumerate() {
        out[i * 4..(i + 1) * 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

pub fn sha256_hex(data: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let bytes = sha256_bytes(data);
    let mut out = String::with_capacity(64);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}
