use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::path::{Component, Path};

use pppixel_core::{
    sha256_bytes, EngineError, EngineResult, CURRENT_SCHEMA_VERSION,
};

use crate::BAKER_VERSION;

pub const PPPAK_MAGIC: [u8; 4] = *b"PPPK";
pub const PPPAK_VERSION_V3: u32 = 3;
const ZSTD_DETERMINISTIC_LEVEL: i32 = 3;
/// Hard per-entry decompressed size cap (256 MiB) preventing Zstd decompression bombs.
pub const MAX_ENTRY_DECOMPRESSED_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct PppakV3Archive {
    pub schema_version: u32,
    pub baker_version: String,
    pub entries: BTreeMap<String, Vec<u8>>,
}

impl PppakV3Archive {
    pub fn new() -> Self {
        Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            baker_version: BAKER_VERSION.to_string(),
            entries: BTreeMap::new(),
        }
    }

    pub fn insert(&mut self, rel_path: impl Into<String>, payload: Vec<u8>) -> EngineResult<()> {
        let rel = rel_path.into();
        validate_archive_rel_path(&rel)?;
        self.entries.insert(rel, payload);
        Ok(())
    }

    /// Encodes into deterministic `PPPAK v3` bytes using single-threaded fixed-level Zstd.
    pub fn to_bytes(&self) -> EngineResult<Vec<u8>> {
        let mut out = Vec::with_capacity(4096);
        out.extend_from_slice(&PPPAK_MAGIC);
        out.extend_from_slice(&PPPAK_VERSION_V3.to_le_bytes());
        out.extend_from_slice(&self.schema_version.to_le_bytes());

        let bv = self.baker_version.as_bytes();
        let bv_len = u16::try_from(bv.len()).map_err(|_| EngineError::InvalidArchive {
            reason: format!("baker_version length {} exceeds u16::MAX", bv.len()),
        })?;
        let entry_count = u32::try_from(self.entries.len()).map_err(|_| {
            EngineError::InvalidArchive {
                reason: format!("archive entry count {} exceeds u32::MAX", self.entries.len()),
            }
        })?;
        out.extend_from_slice(&bv_len.to_le_bytes());
        out.extend_from_slice(bv);
        out.extend_from_slice(&entry_count.to_le_bytes());

        for (rel_path, raw) in &self.entries {
            validate_archive_rel_path(rel_path)?;
            let compressed = zstd::stream::encode_all(Cursor::new(raw), ZSTD_DETERMINISTIC_LEVEL)
                .map_err(|err| EngineError::InvalidArchive {
                    reason: format!("zstd compression failed for '{rel_path}': {err}"),
                })?;
            let digest = sha256_bytes(raw);
            let path_bytes = rel_path.as_bytes();
            let path_len = u16::try_from(path_bytes.len()).map_err(|_| {
                EngineError::InvalidArchive {
                    reason: format!("entry path '{rel_path}' exceeds u16::MAX bytes"),
                }
            })?;

            out.extend_from_slice(&path_len.to_le_bytes());
            out.extend_from_slice(path_bytes);
            out.extend_from_slice(&(raw.len() as u64).to_le_bytes());
            out.extend_from_slice(&(compressed.len() as u64).to_le_bytes());
            out.extend_from_slice(&digest);
            out.extend_from_slice(&compressed);
        }
        Ok(out)
    }

    /// Fail-fast decoder: rejects legacy `PPPAK <= v2`, invalid magic, path traversal, or SHA-256 mismatch.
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
                        "entry '{rel_path}' declared raw_len {raw_len} exceeds safety limit {MAX_ENTRY_DECOMPRESSED_BYTES}"
                    ),
                });
            }
            let comp_len_u64 = take_u64(bytes, &mut pos)?;
            let comp_len = usize::try_from(comp_len_u64).map_err(|_| EngineError::InvalidArchive {
                reason: format!("compressed length {comp_len_u64} overflows platform usize"),
            })?;
            let expected_sha = take_slice(bytes, &mut pos, 32)?;
            let comp_slice = take_slice(bytes, &mut pos, comp_len)?;

            // Bounded streaming Zstd decompression prevents decompression bombs before OOM.
            let decoder = zstd::stream::read::Decoder::new(Cursor::new(comp_slice)).map_err(|err| {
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
        })
    }
}

impl Default for PppakV3Archive {
    fn default() -> Self {
        Self::new()
    }
}

/// Pure lexical archive path validation (zero CWD/filesystem coupling).
fn validate_archive_rel_path(rel_path: &str) -> EngineResult<()> {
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
