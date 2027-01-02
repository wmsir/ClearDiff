//! Directory Snapshot (`.cdsnap`) creation and read-only comparison loader.
//!
//! Inspired by commercial folder-snapshot workflows: captures a directory tree's
//! relative paths, file sizes, modification timestamps, and optional CRC32 / SHA-256
//! content digests into a portable JSON snapshot so users can compare a live folder
//! (or another snapshot/archive) against a historical baseline without storing copies
//! of the original files.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use cleardiff_core::{
    atomic_write_bytes, clean_display_path, is_snapshot_path, CoreError, CoreResult,
};
use globset::GlobSet;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::compare::{
    build_globset, compute_file_crc32, compute_file_sha256, scan_directory, FolderCompareOptions,
    ScannedItem, SideFileMeta,
};

pub const SNAPSHOT_FORMAT: &str = "cleardiff-folder-snapshot";
pub const SNAPSHOT_VERSION: u32 = 1;
const MAX_SNAPSHOT_BYTES: u64 = 64 * 1024 * 1024;
const MAX_HASH_FILE_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderSnapshotEntry {
    pub rel_path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crc32: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderSnapshot {
    pub format: String,
    pub version: u32,
    pub root_label: String,
    pub created_at: String,
    pub include_hashes: bool,
    pub entries: Vec<FolderSnapshotEntry>,
}

fn hex_encode_32(bytes: &[u8; 32]) -> String {
    let mut s = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(s, "{b:02x}");
    }
    s
}

fn hex_decode_32(hex: &str) -> Option<[u8; 32]> {
    let trimmed = hex.trim();
    if trimmed.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&trimmed[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn sanitize_snapshot_rel(raw: &str) -> Option<String> {
    if raw.bytes().any(|b| b == 0 || b < 0x20 || b == 0x7f) {
        return None;
    }
    let normalized = raw.trim().replace('\\', "/");
    let trimmed = normalized.trim_start_matches("./").trim_end_matches('/');
    if trimmed.is_empty() || trimmed.starts_with('/') {
        return None;
    }
    // Reject Windows drive prefixes (e.g., "C:/foo" or "C:")
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return None;
    }
    if trimmed.split('/').any(|seg| seg.is_empty() || seg == "." || seg == "..") {
        return None;
    }
    Some(trimmed.to_string())
}

/// Captures a directory (or archive) into an in-memory `FolderSnapshot`.
pub fn create_folder_snapshot(
    root: &Path,
    include_hashes: bool,
    opts: &FolderCompareOptions,
) -> CoreResult<FolderSnapshot> {
    let inc = build_globset(&opts.include_masks);
    let exc = build_globset(&opts.exclude_masks);
    let scanned = scan_directory(root, opts, inc.as_ref(), exc.as_ref())?;
    let items: Vec<ScannedItem> = scanned.into_values().collect();

    let mut entries: Vec<FolderSnapshotEntry> = items
        .into_par_iter()
        .map(|item| {
            let (crc32, sha256) = if include_hashes
                && !item.meta.is_dir
                && item.meta.size <= MAX_HASH_FILE_BYTES
            {
                if item.meta.crc32.is_none()
                    && item.sha256.is_none()
                    && !item.meta.is_archive_entry
                {
                    // Single streaming pass computes both CRC32 and SHA-256 (avoids reading file twice)
                    match compute_file_checksum(Path::new(&item.meta.full_path)) {
                        Ok(dto) => (
                            u32::from_str_radix(&dto.crc32, 16).ok(),
                            Some(dto.sha256),
                        ),
                        Err(_) => (None, None),
                    }
                } else {
                    let c = item
                        .meta
                        .crc32
                        .or_else(|| compute_file_crc32(&item).ok());
                    let h = item
                        .sha256
                        .or_else(|| compute_file_sha256(&item).ok())
                        .map(|d| hex_encode_32(&d));
                    (c, h)
                }
            } else {
                (item.meta.crc32, item.sha256.map(|d| hex_encode_32(&d)))
            };
            FolderSnapshotEntry {
                rel_path: item.rel_path,
                is_dir: item.meta.is_dir,
                size: item.meta.size,
                modified_ms: item.meta.modified_ms,
                crc32,
                sha256,
            }
        })
        .collect();

    entries.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));

    Ok(FolderSnapshot {
        format: SNAPSHOT_FORMAT.to_string(),
        version: SNAPSHOT_VERSION,
        root_label: clean_display_path(root),
        created_at: chrono::Utc::now().to_rfc3339(),
        include_hashes,
        entries,
    })
}

/// Captures `root` and writes an atomic `.cdsnap` JSON snapshot file to `out_path`.
pub fn save_folder_snapshot(
    root: &Path,
    out_path: &Path,
    include_hashes: bool,
    opts: &FolderCompareOptions,
) -> CoreResult<FolderSnapshot> {
    let snapshot = create_folder_snapshot(root, include_hashes, opts)?;
    let json = serde_json::to_vec_pretty(&snapshot)
        .map_err(|e| CoreError::ParseError(format!("序列化快照失败 / Failed to serialize snapshot: {e}")))?;
    atomic_write_bytes(out_path, &json)?;
    Ok(snapshot)
}

/// Loads a `.cdsnap` snapshot file as a read-only `ScannedItem` tree for `compare_folders`.
pub(crate) fn scan_snapshot(
    path: &Path,
    include_set: Option<&GlobSet>,
    exclude_set: Option<&GlobSet>,
    max_depth: Option<usize>,
) -> CoreResult<BTreeMap<String, ScannedItem>> {
    if !is_snapshot_path(path) {
        return Err(CoreError::InvalidInput("Not a .cdsnap snapshot file".into()));
    }
    let file = File::open(path)?;
    let mut raw = Vec::new();
    file.take(MAX_SNAPSHOT_BYTES + 1).read_to_end(&mut raw)?;
    if raw.len() as u64 > MAX_SNAPSHOT_BYTES {
        return Err(CoreError::FileTooLarge(
            "快照文件超过 64 MB 上限 / Snapshot file exceeds 64 MB safety limit".into(),
        ));
    }
    let snap: FolderSnapshot = serde_json::from_slice(&raw).map_err(|e| {
        CoreError::ParseError(format!("快照文件解析失败 / Invalid .cdsnap file: {e}"))
    })?;
    if snap.format != SNAPSHOT_FORMAT {
        return Err(CoreError::ParseError(
            "无效的 ClearDiff 目录快照格式 / Unrecognized ClearDiff snapshot format".into(),
        ));
    }

    let snap_display = clean_display_path(path);
    const MAX_SNAPSHOT_ENTRIES: usize = 500_000;
    let mut map = BTreeMap::new();
    for entry in snap.entries.into_iter().take(MAX_SNAPSHOT_ENTRIES) {
        let Some(rel) = sanitize_snapshot_rel(&entry.rel_path) else {
            continue;
        };
        let depth = rel.split('/').count();
        if let Some(md) = max_depth {
            if depth > md {
                continue;
            }
        }
        let name = rel.rsplit('/').next().unwrap_or(&rel);
        if let Some(ex) = exclude_set {
            if ex.is_match(&rel) || ex.is_match(name) {
                continue;
            }
        }
        if !entry.is_dir {
            if let Some(inc) = include_set {
                if !inc.is_match(&rel) && !inc.is_match(name) {
                    continue;
                }
            }
        }
        let sha256 = entry.sha256.as_deref().and_then(hex_decode_32);
        map.insert(
            rel.clone(),
            ScannedItem {
                rel_path: rel.clone(),
                meta: SideFileMeta {
                    full_path: format!("{snap_display}!/{rel}"),
                    size: if entry.is_dir { 0 } else { entry.size },
                    modified_ms: entry.modified_ms,
                    is_dir: entry.is_dir,
                    is_archive_entry: true,
                    crc32: entry.crc32,
                    is_executable: None,
                    posix_mode: None,
                    symlink_target: None,
                    win_attributes: None,
                },
                source_root: path.to_path_buf(),
                sha256,
                is_binary: None,
            },
        );
    }
    Ok(map)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChecksumDto {
    pub size: u64,
    pub crc32: String,
    pub sha256: String,
}

/// Computes both CRC32 (uppercase 8-hex) and SHA-256 (lowercase 64-hex) in a single
/// streaming pass over `path`, suitable for arbitrarily large binary files.
pub fn compute_file_checksum(path: &Path) -> CoreResult<FileChecksumDto> {
    use sha2::{Digest, Sha256};
    let mut file = File::open(path)?;
    let mut crc = crc32fast::Hasher::new();
    let mut sha = Sha256::new();
    let mut buf = [0u8; 65_536];
    let mut total: u64 = 0;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        crc.update(&buf[..n]);
        sha.update(&buf[..n]);
        total += n as u64;
    }
    let crc_hex = format!("{:08X}", crc.finalize());
    let digest = sha.finalize();
    let mut sha_hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut sha_hex, "{b:02x}");
    }
    Ok(FileChecksumDto {
        size: total,
        crc32: crc_hex,
        sha256: sha_hex,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compare::{compare_folders, CompareCriteria, FolderDiffStatus};

    #[test]
    fn saves_folder_snapshot_and_detects_live_folder_drift_via_sha256() {
        let tmp = std::env::temp_dir().join(format!("cleardiff_snap_{}", std::process::id()));
        let live = tmp.join("live");
        let snap_file = tmp.join("baseline.cdsnap");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(live.join("src")).unwrap();
        std::fs::write(live.join("README.md"), b"hello baseline").unwrap();
        std::fs::write(live.join("src/main.rs"), b"fn main() { println!(\"v1\"); }").unwrap();
        std::fs::write(live.join("old.txt"), b"will be deleted").unwrap();

        let opts = FolderCompareOptions::default();
        let snap = save_folder_snapshot(&live, &snap_file, true, &opts).unwrap();
        assert_eq!(snap.format, SNAPSHOT_FORMAT);
        assert!(snap.entries.iter().any(|e| e.rel_path == "src/main.rs" && e.sha256.is_some()));

        // Mutate live folder: modify main.rs (same length!), delete old.txt, add new.txt
        std::fs::write(live.join("src/main.rs"), b"fn main() { println!(\"v2\"); }").unwrap();
        std::fs::remove_file(live.join("old.txt")).unwrap();
        std::fs::write(live.join("new.txt"), b"brand new").unwrap();

        let sha_opts = FolderCompareOptions {
            criteria: CompareCriteria::Sha256,
            ..Default::default()
        };
        let res = compare_folders(&snap_file, &live, &sha_opts).unwrap();
        assert!(res.left_is_archive);
        assert!(!res.right_is_archive);

        let by_rel: BTreeMap<_, _> = res.entries.iter().map(|e| (e.rel_path.as_str(), e)).collect();
        assert_eq!(by_rel["README.md"].status, FolderDiffStatus::Same);
        assert_ne!(by_rel["src/main.rs"].status, FolderDiffStatus::Same);
        assert_eq!(by_rel["old.txt"].status, FolderDiffStatus::LeftOrphan);
        assert_eq!(by_rel["new.txt"].status, FolderDiffStatus::RightOrphan);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn computes_streaming_crc32_and_sha256_checksums() {
        let tmp = std::env::temp_dir().join(format!("cleardiff_chk_{}.bin", std::process::id()));
        std::fs::write(&tmp, b"hello world").unwrap();
        let dto = compute_file_checksum(&tmp).unwrap();
        assert_eq!(dto.size, 11);
        assert_eq!(dto.crc32, "0D4A1185");
        assert_eq!(
            dto.sha256,
            "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9"
        );
        let _ = std::fs::remove_file(&tmp);
    }
}
