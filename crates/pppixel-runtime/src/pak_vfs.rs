use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::path::{Component, Path, PathBuf};

use pppixel_core::{sha256_bytes, EngineError, EngineResult, CURRENT_SCHEMA_VERSION};

pub const PPPAK_MAGIC: [u8; 4] = *b"PPPK";
pub const PPPAK_VERSION_V3: u32 = 3;
/// Hard per-entry decompressed size cap (256 MiB) preventing Zstd decompression bombs.
pub const MAX_ENTRY_DECOMPRESSED_BYTES: u64 = 256 * 1024 * 1024;

/// Lightweight read-only `PPPAK v3` VFS used by `pppixel-runtime` and `pppixel-player`
/// so desktop players never need to link `pppixel-baker`.
#[derive(Debug, Clone)]
pub struct PakVfs {
    schema_version: u32,
    baker_version: String,
    entries: BTreeMap<String, Vec<u8>>,
    source_path: Option<PathBuf>,
}

impl PakVfs {
    pub fn from_file(path: &Path) -> EngineResult<Self> {
        let bytes = std::fs::read(path).map_err(|source| EngineError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let mut vfs = Self::from_bytes(&bytes)?;
        vfs.source_path = Some(path.to_path_buf());
        Ok(vfs)
    }

    pub fn source_path(&self) -> Option<&Path> {
        self.source_path.as_deref()
    }

    /// Fail-fast decoder wire-compatible with `pppixel-baker::pak::PppakV3Archive`.
    pub fn from_bytes(bytes: &[u8]) -> EngineResult<Self> {
        let mut pos = 0usize;
        let magic = take_slice(bytes, &mut pos, 4)?;
        if magic != PPPAK_MAGIC {
            return Err(EngineError::InvalidArchive {
                reason: "invalid PPPAK magic header".to_string(),
            });
        }
        let version = take_u32(bytes, &mut pos)?;
        if version != PPPAK_VERSION_V3 {
            return Err(EngineError::IncompatibleArchiveVersion {
                found: version,
                expected: PPPAK_VERSION_V3,
            });
        }
        let schema_version = take_u32(bytes, &mut pos)?;
        if schema_version != CURRENT_SCHEMA_VERSION {
            return Err(EngineError::UnsupportedSchemaVersion {
                found: schema_version,
                expected: CURRENT_SCHEMA_VERSION,
            });
        }
        let bv_len = take_u16(bytes, &mut pos)? as usize;
        let bv_bytes = take_slice(bytes, &mut pos, bv_len)?;
        let baker_version =
            String::from_utf8(bv_bytes.to_vec()).map_err(|err| EngineError::InvalidArchive {
                reason: format!("invalid UTF-8 baker_version: {err}"),
            })?;
        let count = take_u32(bytes, &mut pos)? as usize;
        let mut entries = BTreeMap::new();

        for _ in 0..count {
            let plen = take_u16(bytes, &mut pos)? as usize;
            let pbytes = take_slice(bytes, &mut pos, plen)?;
            let rel_path =
                String::from_utf8(pbytes.to_vec()).map_err(|err| EngineError::InvalidArchive {
                    reason: format!("invalid UTF-8 entry path: {err}"),
                })?;
            validate_archive_rel_path(&rel_path)?;
            if entries.contains_key(&rel_path) {
                return Err(EngineError::InvalidArchive {
                    reason: format!("duplicate PPPAK v3 entry path '{rel_path}'"),
                });
            }

            let raw_len = take_u64(bytes, &mut pos)?;
            if raw_len > MAX_ENTRY_DECOMPRESSED_BYTES {
                return Err(EngineError::InvalidArchive {
                    reason: format!(
                        "entry '{rel_path}' declared raw_len {raw_len} exceeds limit {MAX_ENTRY_DECOMPRESSED_BYTES}"
                    ),
                });
            }
            let comp_len_u64 = take_u64(bytes, &mut pos)?;
            let comp_len = usize::try_from(comp_len_u64).map_err(|_| EngineError::InvalidArchive {
                reason: format!("compressed length {comp_len_u64} overflows usize"),
            })?;
            let expected_sha = take_slice(bytes, &mut pos, 32)?;
            let comp_slice = take_slice(bytes, &mut pos, comp_len)?;

            let decoder =
                zstd::stream::read::Decoder::new(Cursor::new(comp_slice)).map_err(|err| {
                    EngineError::InvalidArchive {
                        reason: format!("zstd decoder init failed for '{rel_path}': {err}"),
                    }
                })?;
            let mut raw = Vec::with_capacity((raw_len as usize).min(1024 * 1024));
            decoder
                .take(raw_len.saturating_add(1))
                .read_to_end(&mut raw)
                .map_err(|err| EngineError::InvalidArchive {
                    reason: format!("zstd decompression failed for '{rel_path}': {err}"),
                })?;
            if raw.len() as u64 != raw_len {
                return Err(EngineError::InvalidArchive {
                    reason: format!(
                        "decompressed size mismatch for '{rel_path}': expected {raw_len}, got {}",
                        raw.len()
                    ),
                });
            }
            let actual_sha = sha256_bytes(&raw);
            if actual_sha.as_slice() != expected_sha {
                return Err(EngineError::InvalidArchive {
                    reason: format!("SHA-256 checksum mismatch for '{rel_path}'"),
                });
            }
            entries.insert(rel_path, raw);
        }

        if pos != bytes.len() {
            return Err(EngineError::InvalidArchive {
                reason: format!(
                    "unexpected {} trailing bytes at end of PPPAK v3 archive",
                    bytes.len() - pos
                ),
            });
        }

        Ok(Self {
            schema_version,
            baker_version,
            entries,
            source_path: None,
        })
    }

    pub fn schema_version(&self) -> u32 {
        self.schema_version
    }

    pub fn baker_version(&self) -> &str {
        &self.baker_version
    }

    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }

    pub fn contains(&self, rel_path: &str) -> bool {
        self.entries.contains_key(rel_path)
    }

    pub fn get(&self, rel_path: &str) -> EngineResult<&[u8]> {
        validate_archive_rel_path(rel_path)?;
        self.entries
            .get(rel_path)
            .map(Vec::as_slice)
            .ok_or_else(|| EngineError::AssetNotFound {
                id: rel_path.to_string(),
            })
    }

    pub fn get_str(&self, rel_path: &str) -> EngineResult<&str> {
        let raw = self.get(rel_path)?;
        std::str::from_utf8(raw).map_err(|err| EngineError::InvalidArchive {
            reason: format!("entry '{rel_path}' is not valid UTF-8: {err}"),
        })
    }

    pub fn list_prefix(&self, prefix: &str) -> Vec<&str> {
        self.entries
            .keys()
            .filter(|k| k.starts_with(prefix))
            .map(String::as_str)
            .collect()
    }

    pub fn entries(&self) -> &BTreeMap<String, Vec<u8>> {
        &self.entries
    }
}

pub(crate) fn validate_archive_rel_path(rel_path: &str) -> EngineResult<()> {
    if rel_path.is_empty()
        || rel_path.contains('\\')
        || rel_path.contains('\0')
        || rel_path.starts_with('/')
        || rel_path.ends_with('/')
        || rel_path.contains("//")
    {
        return Err(EngineError::PathTraversal {
            path: rel_path.into(),
            root: Path::new("<pppak>").to_path_buf(),
        });
    }
    let mut seg_count = 0usize;
    for comp in Path::new(rel_path).components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                if s.is_empty() || s == "." || s == ".." || (seg_count == 0 && s.contains(':')) {
                    return Err(EngineError::PathTraversal {
                        path: rel_path.into(),
                        root: Path::new("<pppak>").to_path_buf(),
                    });
                }
                seg_count += 1;
            }
            _ => {
                return Err(EngineError::PathTraversal {
                    path: rel_path.into(),
                    root: Path::new("<pppak>").to_path_buf(),
                });
            }
        }
    }
    if seg_count == 0 {
        return Err(EngineError::PathTraversal {
            path: rel_path.into(),
            root: Path::new("<pppak>").to_path_buf(),
        });
    }
    Ok(())
}

fn take_slice<'a>(bytes: &'a [u8], pos: &mut usize, len: usize) -> EngineResult<&'a [u8]> {
    let end = pos
        .checked_add(len)
        .filter(|&e| e <= bytes.len())
        .ok_or_else(|| EngineError::InvalidArchive {
            reason: "unexpected EOF while decoding PPPAK v3".to_string(),
        })?;
    let slice = &bytes[*pos..end];
    *pos = end;
    Ok(slice)
}

fn take_u16(bytes: &[u8], pos: &mut usize) -> EngineResult<u16> {
    let s = take_slice(bytes, pos, 2)?;
    Ok(u16::from_le_bytes([s[0], s[1]]))
}

fn take_u32(bytes: &[u8], pos: &mut usize) -> EngineResult<u32> {
    let s = take_slice(bytes, pos, 4)?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn take_u64(bytes: &[u8], pos: &mut usize) -> EngineResult<u64> {
    let s = take_slice(bytes, pos, 8)?;
    Ok(u64::from_le_bytes([
        s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
    ]))
}
