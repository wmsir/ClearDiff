//! Duplicate content finder and folder size breakdown insights across one or two folder roots.
//!
//! Uses a fast multi-stage deduplication pipeline:
//! 1. Bounded filesystem walk (default 50,000 files, hard cap 200,000; skips symlinks safely).
//! 2. Group candidate duplicates by exact non-zero byte size (`size_bytes > 0`) first.
//! 3. Fast 8 KiB head+tail partial SHA-256 pre-filter for large size-colliding files (`> 8 KiB`).
//! 4. Full parallel streaming SHA-256 ONLY on colliding candidates.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::fs::File;
use std::io::{BufReader, ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use cleardiff_core::{clean_display_path, resolve_user_path, CoreResult};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use crate::ops::is_symlink_or_reparse;

/// Default upper bound on scanned files when `max_files == 0`.
pub const DEFAULT_INSIGHTS_MAX_FILES: usize = 50_000;
/// Hard safety upper bound on scanned files to keep memory and latency predictable.
pub const HARD_MAX_INSIGHTS_FILES: usize = 200_000;

const MAX_DUPLICATE_GROUPS: usize = 500;
const MAX_EXTENSION_BREAKDOWN: usize = 30;
const MAX_LARGEST_FILES: usize = 50;
const MAX_LARGEST_DIRS: usize = 30;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateFileEntry {
    pub side: String,
    pub rel_path: String,
    pub full_path: String,
    pub modified_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateFileGroup {
    pub sha256: String,
    pub size_bytes: u64,
    pub wasted_bytes: u64,
    pub entries: Vec<DuplicateFileEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionSizeStat {
    pub extension: String,
    pub file_count: usize,
    pub total_bytes: u64,
    pub percent: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LargestFileEntry {
    pub side: String,
    pub rel_path: String,
    pub full_path: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LargestDirEntry {
    pub side: String,
    pub rel_path: String,
    pub file_count: usize,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FolderInsightsReport {
    pub total_files: usize,
    pub total_bytes: u64,
    pub left_bytes: u64,
    pub right_bytes: u64,
    pub duplicate_groups: Vec<DuplicateFileGroup>,
    /// Total redundant duplicate file copies across all discovered groups (`sum(entries.len() - 1)`),
    /// matching `total_wasted_bytes`.
    pub total_duplicate_files: usize,
    pub total_wasted_bytes: u64,
    pub extension_breakdown: Vec<ExtensionSizeStat>,
    pub largest_files: Vec<LargestFileEntry>,
    pub largest_dirs: Vec<LargestDirEntry>,
    pub truncated: bool,
}

struct ScannedFile {
    side: &'static str,
    rel_path: String,
    full_path: String,
    disk_path: PathBuf,
    size_bytes: u64,
    modified_ms: i64,
}

fn read_chunk_full<R: Read>(reader: &mut R, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0usize;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

fn partial_sha256(path: &Path, size: u64) -> std::io::Result<[u8; 32]> {
    let mut f = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 4096];
    let n1 = read_chunk_full(&mut f, &mut buf)?;
    hasher.update(&buf[..n1]);
    if size > 8192 {
        f.seek(SeekFrom::Start(size - 4096))?;
        let n2 = read_chunk_full(&mut f, &mut buf)?;
        hasher.update(&buf[..n2]);
    } else if size > 4096 {
        let n2 = read_chunk_full(&mut f, &mut buf)?;
        hasher.update(&buf[..n2]);
    }
    Ok(hasher.finalize().into())
}

fn full_sha256_hex(path: &Path) -> std::io::Result<String> {
    let file = File::open(path)?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = read_chunk_full(&mut reader, &mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

fn extract_normalized_extension(rel_path: &str) -> String {
    let name = rel_path.rsplit('/').next().unwrap_or(rel_path);
    match Path::new(name).extension().and_then(|e| e.to_str()) {
        Some(ext) if !ext.is_empty() => format!(".{}", ext.to_ascii_lowercase()),
        _ => "(none)".to_string(),
    }
}

fn resolve_optional_dir_root(raw: &str) -> CoreResult<Option<PathBuf>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let resolved = resolve_user_path(trimmed)?;
    if !resolved.exists() || !resolved.is_dir() {
        return Ok(None);
    }
    Ok(Some(resolved))
}

fn scan_side_files(
    root: &Path,
    side: &'static str,
    limit: usize,
    out: &mut Vec<ScannedFile>,
    side_bytes: &mut u64,
    truncated: &mut bool,
) {
    let walker = WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || !e.file_type().is_symlink());

    for entry in walker.flatten() {
        if entry.depth() == 0 {
            continue;
        }
        let ft = entry.file_type();
        if ft.is_symlink() || !ft.is_file() {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if is_symlink_or_reparse(&meta) || !meta.is_file() {
            continue;
        }
        if out.len() >= limit {
            *truncated = true;
            break;
        }
        let Ok(rel) = entry.path().strip_prefix(root) else {
            continue;
        };
        let rel_path = rel.to_string_lossy().replace('\\', "/");
        let size_bytes = meta.len();
        let modified_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let disk_path = entry.into_path();
        let full_path = clean_display_path(&disk_path);

        *side_bytes = side_bytes.saturating_add(size_bytes);
        out.push(ScannedFile {
            side,
            rel_path,
            full_path,
            disk_path,
            size_bytes,
            modified_ms,
        });
    }
}

/// Analyzes duplicate content and folder storage size breakdowns across `left_root` and `right_root`.
///
/// Works seamlessly when both roots exist or when either root is empty / non-existent.
/// Rejects path-traversal inputs (`..` or NUL bytes), skips symlinks safely, caps scanned files
/// (default `50_000`, hard cap `200_000`), and computes SHA-256 ONLY for non-empty files sharing
/// an exact byte size.
pub fn analyze_folder_insights(
    left_root: &str,
    right_root: &str,
    max_files: usize,
) -> CoreResult<FolderInsightsReport> {
    let effective_limit = if max_files == 0 {
        DEFAULT_INSIGHTS_MAX_FILES
    } else {
        max_files.min(HARD_MAX_INSIGHTS_FILES)
    };

    let left_dir = resolve_optional_dir_root(left_root)?;
    let right_dir = resolve_optional_dir_root(right_root)?;

    let mut scanned: Vec<ScannedFile> = Vec::new();
    let mut left_bytes = 0u64;
    let mut right_bytes = 0u64;
    let mut truncated = false;

    if let Some(ref dir) = left_dir {
        scan_side_files(
            dir,
            "left",
            effective_limit,
            &mut scanned,
            &mut left_bytes,
            &mut truncated,
        );
    }
    if let Some(ref dir) = right_dir {
        scan_side_files(
            dir,
            "right",
            effective_limit,
            &mut scanned,
            &mut right_bytes,
            &mut truncated,
        );
    }

    let total_files = scanned.len();
    let total_bytes = left_bytes.saturating_add(right_bytes);

    // 1. Extension breakdown, directory rollups, and size-based duplicate candidate buckets
    let mut ext_stats: HashMap<String, (usize, u64)> = HashMap::new();
    let mut dir_stats: HashMap<(&'static str, String), (usize, u64)> = HashMap::new();
    let mut by_size: BTreeMap<u64, Vec<usize>> = BTreeMap::new();

    for (idx, file) in scanned.iter().enumerate() {
        let ext = extract_normalized_extension(&file.rel_path);
        let ext_entry = ext_stats.entry(ext).or_insert((0, 0));
        ext_entry.0 = ext_entry.0.saturating_add(1);
        ext_entry.1 = ext_entry.1.saturating_add(file.size_bytes);

        if let Some((parent, _)) = file.rel_path.rsplit_once('/') {
            let mut cur = parent;
            while !cur.is_empty() {
                let d_entry = dir_stats
                    .entry((file.side, cur.to_string()))
                    .or_insert((0, 0));
                d_entry.0 = d_entry.0.saturating_add(1);
                d_entry.1 = d_entry.1.saturating_add(file.size_bytes);
                cur = cur.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
            }
        } else {
            let d_entry = dir_stats
                .entry((file.side, ".".to_string()))
                .or_insert((0, 0));
            d_entry.0 = d_entry.0.saturating_add(1);
            d_entry.1 = d_entry.1.saturating_add(file.size_bytes);
        }

        if file.size_bytes > 0 {
            by_size.entry(file.size_bytes).or_default().push(idx);
        }
    }

    // 2. Duplicate detection: only hash size-colliding non-zero files (with 8 KiB partial pre-filter)
    let mut small_candidates: Vec<usize> = Vec::new();
    let mut large_candidates: Vec<usize> = Vec::new();
    for (size, indices) in by_size {
        if indices.len() < 2 {
            continue;
        }
        if size > 8192 {
            large_candidates.extend(indices);
        } else {
            small_candidates.extend(indices);
        }
    }

    if !large_candidates.is_empty() {
        let partial_hits: Vec<((u64, [u8; 32]), usize)> = large_candidates
            .into_par_iter()
            .filter_map(|idx| {
                let f = &scanned[idx];
                partial_sha256(&f.disk_path, f.size_bytes)
                    .ok()
                    .map(|h| ((f.size_bytes, h), idx))
            })
            .collect();
        let mut partial_buckets: BTreeMap<(u64, [u8; 32]), Vec<usize>> = BTreeMap::new();
        for (key, idx) in partial_hits {
            partial_buckets.entry(key).or_default().push(idx);
        }
        for (_, indices) in partial_buckets {
            if indices.len() >= 2 {
                small_candidates.extend(indices);
            }
        }
    }

    let hashed: Vec<((u64, String), usize)> = small_candidates
        .into_par_iter()
        .filter_map(|idx| {
            let f = &scanned[idx];
            full_sha256_hex(&f.disk_path)
                .ok()
                .map(|hex| ((f.size_bytes, hex), idx))
        })
        .collect();

    let mut hash_buckets: BTreeMap<(u64, String), Vec<usize>> = BTreeMap::new();
    for (key, idx) in hashed {
        hash_buckets.entry(key).or_default().push(idx);
    }

    let mut duplicate_groups: Vec<DuplicateFileGroup> = Vec::new();
    let mut total_duplicate_files = 0usize;
    let mut total_wasted_bytes = 0u64;

    for ((size_bytes, sha256), indices) in hash_buckets {
        if indices.len() < 2 {
            continue;
        }
        let mut entries: Vec<DuplicateFileEntry> = indices
            .into_iter()
            .map(|idx| {
                let f = &scanned[idx];
                DuplicateFileEntry {
                    side: f.side.to_string(),
                    rel_path: f.rel_path.clone(),
                    full_path: f.full_path.clone(),
                    modified_ms: f.modified_ms,
                }
            })
            .collect();
        entries.sort_by(|a, b| {
            a.side
                .cmp(&b.side)
                .then_with(|| a.rel_path.cmp(&b.rel_path))
                .then_with(|| a.full_path.cmp(&b.full_path))
        });

        let extra_copies = entries.len().saturating_sub(1);
        let wasted_bytes = size_bytes.saturating_mul(extra_copies as u64);
        total_duplicate_files = total_duplicate_files.saturating_add(extra_copies);
        total_wasted_bytes = total_wasted_bytes.saturating_add(wasted_bytes);

        duplicate_groups.push(DuplicateFileGroup {
            sha256,
            size_bytes,
            wasted_bytes,
            entries,
        });
    }

    duplicate_groups.sort_by(|a, b| {
        Reverse(a.wasted_bytes)
            .cmp(&Reverse(b.wasted_bytes))
            .then_with(|| Reverse(a.size_bytes).cmp(&Reverse(b.size_bytes)))
            .then_with(|| a.sha256.cmp(&b.sha256))
    });
    duplicate_groups.truncate(MAX_DUPLICATE_GROUPS);

    // 3. Extension breakdown (top 30 by total_bytes desc)
    let mut extension_breakdown: Vec<ExtensionSizeStat> = ext_stats
        .into_iter()
        .map(|(extension, (file_count, bytes))| {
            let percent = if total_bytes > 0 {
                ((bytes as f64) * 100.0 / (total_bytes as f64) * 100.0).round() / 100.0
            } else {
                0.0
            };
            ExtensionSizeStat {
                extension,
                file_count,
                total_bytes: bytes,
                percent,
            }
        })
        .collect();
    extension_breakdown.sort_by(|a, b| {
        Reverse(a.total_bytes)
            .cmp(&Reverse(b.total_bytes))
            .then_with(|| Reverse(a.file_count).cmp(&Reverse(b.file_count)))
            .then_with(|| a.extension.cmp(&b.extension))
    });
    extension_breakdown.truncate(MAX_EXTENSION_BREAKDOWN);

    // 4. Largest files (top 50 by size_bytes desc)
    let mut file_indices: Vec<usize> = (0..scanned.len()).collect();
    file_indices.sort_by(|&ai, &bi| {
        let a = &scanned[ai];
        let b = &scanned[bi];
        Reverse(a.size_bytes)
            .cmp(&Reverse(b.size_bytes))
            .then_with(|| a.side.cmp(b.side))
            .then_with(|| a.rel_path.cmp(&b.rel_path))
    });
    file_indices.truncate(MAX_LARGEST_FILES);
    let largest_files: Vec<LargestFileEntry> = file_indices
        .into_iter()
        .map(|idx| {
            let f = &scanned[idx];
            LargestFileEntry {
                side: f.side.to_string(),
                rel_path: f.rel_path.clone(),
                full_path: f.full_path.clone(),
                size_bytes: f.size_bytes,
            }
        })
        .collect();

    // 5. Largest directories (top 30 by total_bytes desc)
    let mut largest_dirs: Vec<LargestDirEntry> = dir_stats
        .into_iter()
        .map(|((side, rel_path), (file_count, bytes))| LargestDirEntry {
            side: side.to_string(),
            rel_path,
            file_count,
            total_bytes: bytes,
        })
        .collect();
    largest_dirs.sort_by(|a, b| {
        Reverse(a.total_bytes)
            .cmp(&Reverse(b.total_bytes))
            .then_with(|| Reverse(a.file_count).cmp(&Reverse(b.file_count)))
            .then_with(|| a.side.cmp(&b.side))
            .then_with(|| a.rel_path.cmp(&b.rel_path))
    });
    largest_dirs.truncate(MAX_LARGEST_DIRS);

    Ok(FolderInsightsReport {
        total_files,
        total_bytes,
        left_bytes,
        right_bytes,
        duplicate_groups,
        total_duplicate_files,
        total_wasted_bytes,
        extension_breakdown,
        largest_files,
        largest_dirs,
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analyzes_duplicates_and_size_breakdowns_across_both_roots() {
        let tmp = std::env::temp_dir().join(format!(
            "cleardiff_insights_both_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let left = tmp.join("left");
        let right = tmp.join("right");
        std::fs::create_dir_all(left.join("media/raw")).unwrap();
        std::fs::create_dir_all(right.join("backup")).unwrap();

        // Large duplicate (> 8 KiB) across left & right + extra copy on left -> 3 copies of 12 KiB
        let big_payload = vec![0xABu8; 12 * 1024];
        std::fs::write(left.join("media/raw/clip1.bin"), &big_payload).unwrap();
        std::fs::write(left.join("media/clip2.bin"), &big_payload).unwrap();
        std::fs::write(right.join("backup/clip3.bin"), &big_payload).unwrap();

        // Same size as big_payload (12 KiB) but different middle bytes -> must NOT collide!
        let mut diff_middle = big_payload.clone();
        diff_middle[6000] = 0x55;
        std::fs::write(right.join("backup/not_dup.bin"), &diff_middle).unwrap();

        // Small duplicate (<= 8 KiB) across left & right -> 2 copies of 100 bytes
        let small_payload = vec![b'X'; 100];
        std::fs::write(left.join("notes.txt"), &small_payload).unwrap();
        std::fs::write(right.join("notes_copy.txt"), &small_payload).unwrap();

        // Zero-byte files must NOT be reported as duplicates
        std::fs::write(left.join("empty1"), b"").unwrap();
        std::fs::write(right.join("empty2"), b"").unwrap();

        let report = analyze_folder_insights(
            &left.to_string_lossy(),
            &right.to_string_lossy(),
            50_000,
        )
        .unwrap();

        assert!(!report.truncated);
        assert_eq!(report.total_files, 8);
        assert_eq!(report.left_bytes, 2 * 12 * 1024 + 100);
        assert_eq!(report.right_bytes, 2 * 12 * 1024 + 100);
        assert_eq!(report.total_bytes, report.left_bytes + report.right_bytes);

        // Exactly 2 duplicate groups, sorted by wasted_bytes desc
        assert_eq!(report.duplicate_groups.len(), 2);
        let g0 = &report.duplicate_groups[0];
        assert_eq!(g0.size_bytes, 12 * 1024);
        assert_eq!(g0.entries.len(), 3);
        assert_eq!(g0.wasted_bytes, 2 * 12 * 1024);
        assert_eq!(g0.sha256.len(), 64);

        let g1 = &report.duplicate_groups[1];
        assert_eq!(g1.size_bytes, 100);
        assert_eq!(g1.entries.len(), 2);
        assert_eq!(g1.wasted_bytes, 100);

        assert_eq!(report.total_duplicate_files, 3); // (3 - 1) + (2 - 1)
        assert_eq!(report.total_wasted_bytes, 2 * 12 * 1024 + 100);

        // Extension breakdown: .bin is largest, followed by .txt and (none)
        assert_eq!(report.extension_breakdown.len(), 3);
        assert_eq!(report.extension_breakdown[0].extension, ".bin");
        assert_eq!(report.extension_breakdown[0].file_count, 4);
        assert_eq!(report.extension_breakdown[0].total_bytes, 4 * 12 * 1024);
        assert!(report.extension_breakdown[0].percent > 99.0);
        assert_eq!(report.extension_breakdown[1].extension, ".txt");
        assert_eq!(report.extension_breakdown[2].extension, "(none)");

        // Largest files: 4 × 12 KiB files at the top
        assert_eq!(report.largest_files.len(), 8);
        assert_eq!(report.largest_files[0].size_bytes, 12 * 1024);
        assert_eq!(report.largest_files[3].size_bytes, 12 * 1024);
        assert_eq!(report.largest_files[4].size_bytes, 100);

        // Largest dirs: left/media (24 KiB) and right/backup (24 KiB) top the list
        assert!(!report.largest_dirs.is_empty());
        assert_eq!(report.largest_dirs[0].total_bytes, 2 * 12 * 1024);
        assert_eq!(report.largest_dirs[1].total_bytes, 2 * 12 * 1024);
        assert!(report
            .largest_dirs
            .iter()
            .any(|d| d.side == "left" && d.rel_path == "media/raw" && d.total_bytes == 12 * 1024));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn insights_handles_single_missing_or_empty_root_and_enforces_max_files_and_traversal_guard() {
        let tmp = std::env::temp_dir().join(format!(
            "cleardiff_insights_edge_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let only_left = tmp.join("only_left");
        std::fs::create_dir_all(&only_left).unwrap();
        for i in 0..6 {
            std::fs::write(only_left.join(format!("f{i}.log")), format!("entry-{i:02}")).unwrap();
        }

        // Works when right root is empty or non-existent
        let single = analyze_folder_insights(
            &only_left.to_string_lossy(),
            &tmp.join("does_not_exist").to_string_lossy(),
            0, // default 50_000
        )
        .unwrap();
        assert_eq!(single.total_files, 6);
        assert_eq!(single.right_bytes, 0);
        assert!(single.left_bytes > 0);
        assert!(!single.truncated);

        // Works when left is empty and right exists
        let right_only =
            analyze_folder_insights("", &only_left.to_string_lossy(), 100).unwrap();
        assert_eq!(right_only.total_files, 6);
        assert_eq!(right_only.left_bytes, 0);
        assert!(right_only.right_bytes > 0);

        // Respects max_files cap and sets truncated = true
        let capped = analyze_folder_insights(&only_left.to_string_lossy(), "", 3).unwrap();
        assert_eq!(capped.total_files, 3);
        assert!(capped.truncated);

        // Rejects path traversal inputs
        assert!(analyze_folder_insights("../escape", "", 100).is_err());
        assert!(analyze_folder_insights("", "../escape", 100).is_err());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
