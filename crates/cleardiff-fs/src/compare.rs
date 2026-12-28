use std::cmp::{Ordering, Reverse};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs::File;
use std::io::{BufReader, ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering as AtomicOrdering};
use std::sync::Mutex;
use std::time::{Duration, Instant, UNIX_EPOCH};

use cleardiff_core::{
    archive_kind_from_name, clean_display_path, decode_bytes, decode_bytes_raw, is_archive_path,
    is_probably_binary, is_snapshot_path, validate_path, CoreError, CoreResult,
};
use cleardiff_diff::{diff_texts, TextDiffOptions};
use globset::{Glob, GlobSet, GlobSetBuilder};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use crate::archive::{
    read_archive_entry_bytes, read_archive_entry_bytes_with_password, scan_archive_with_password,
    MAX_ARCHIVE_ENTRY_BYTES,
};
use crate::ops::is_symlink_or_reparse;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum CompareCriteria {
    TimestampSize,
    #[default]
    Binary,
    Crc32,
    Sha256,
    RulesBased,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderCompareOptions {
    #[serde(default)]
    pub criteria: CompareCriteria,
    #[serde(default = "default_ts_tol")]
    pub timestamp_tolerance_secs: i64,
    #[serde(default)]
    pub include_masks: Vec<String>,
    #[serde(default)]
    pub exclude_masks: Vec<String>,
    #[serde(default)]
    pub ignore_empty_dirs: bool,
    #[serde(default)]
    pub follow_symlinks: bool,
    #[serde(default)]
    pub max_depth: Option<usize>,
    #[serde(default)]
    pub text_rules: TextDiffOptions,
    /// Opt-in detection of renamed/moved files by pairing left-orphans and right-orphans
    /// that share identical file size and SHA-256 content hash.
    #[serde(default)]
    pub detect_renames: bool,
    /// Optional minimum file size filter in bytes (inclusive; matches when either side satisfies).
    #[serde(default)]
    pub min_size_bytes: Option<u64>,
    /// Optional maximum file size filter in bytes (inclusive; matches when either side satisfies).
    #[serde(default)]
    pub max_size_bytes: Option<u64>,
    /// Optional minimum modified timestamp filter in Unix epoch milliseconds (inclusive).
    #[serde(default)]
    pub modified_after_ms: Option<i64>,
    /// Optional maximum modified timestamp filter in Unix epoch milliseconds (inclusive).
    #[serde(default)]
    pub modified_before_ms: Option<i64>,
    /// Compare POSIX permission / executable bits on Unix platforms.
    #[serde(default)]
    pub compare_permissions: bool,
    /// Compare symbolic links by their raw link targets without dereferencing unsafe loops.
    #[serde(default)]
    pub compare_symlinks: bool,
    /// Optional password for decrypting password-protected ZIP / 7z archives during comparison.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_password: Option<String>,
}

fn default_ts_tol() -> i64 {
    2
}

impl Default for FolderCompareOptions {
    fn default() -> Self {
        Self {
            criteria: CompareCriteria::Binary,
            timestamp_tolerance_secs: 2,
            include_masks: Vec::new(),
            exclude_masks: vec![".git".into(), ".DS_Store".into(), "Thumbs.db".into()],
            ignore_empty_dirs: false,
            follow_symlinks: false,
            max_depth: None,
            text_rules: TextDiffOptions::default(),
            detect_renames: false,
            min_size_bytes: None,
            max_size_bytes: None,
            modified_after_ms: None,
            modified_before_ms: None,
            compare_permissions: false,
            compare_symlinks: false,
            archive_password: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FolderDiffStatus {
    Same,
    Diff,
    LeftNewer,
    RightNewer,
    LeftOrphan,
    RightOrphan,
    Renamed,
    Error,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SideFileMeta {
    pub full_path: String,
    pub size: u64,
    pub modified_ms: i64,
    pub is_dir: bool,
    pub is_archive_entry: bool,
    pub crc32: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_executable: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub posix_mode: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symlink_target: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderEntryNode {
    pub rel_path: String,
    pub name: String,
    pub parent_rel: String,
    pub depth: usize,
    pub is_dir: bool,
    pub is_archive: bool,
    pub status: FolderDiffStatus,
    pub left: Option<SideFileMeta>,
    pub right: Option<SideFileMeta>,
    pub detail: Option<String>,
    /// When `status == FolderDiffStatus::Renamed`, points to the linked partner row's `rel_path`
    /// on the opposite side.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paired_rel_path: Option<String>,
    /// True when both sides exist and file contents are confirmed different (or for a directory,
    /// when any nested descendant has content differences).
    #[serde(default)]
    pub content_diff: bool,
    /// For directories, total number of non-identical descendant files nested inside.
    #[serde(default)]
    pub diff_child_count: usize,
    /// Optional human-readable note when POSIX permissions or symlink targets differ.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata_diff_note: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FolderCompareStats {
    pub total_items: usize,
    pub same_files: usize,
    pub diff_files: usize,
    /// Total paired files whose contents differ (including LeftNewer / RightNewer with content changes).
    pub content_diff_files: usize,
    pub left_newer_files: usize,
    pub right_newer_files: usize,
    pub left_orphan_files: usize,
    pub right_orphan_files: usize,
    /// Number of renamed/moved file pairs detected when `detect_renames` is enabled.
    pub renamed_files: usize,
    pub total_left_bytes: u64,
    pub total_right_bytes: u64,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderCompareResult {
    pub left_root: String,
    pub right_root: String,
    pub left_is_archive: bool,
    pub right_is_archive: bool,
    pub entries: Vec<FolderEntryNode>,
    pub stats: FolderCompareStats,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateGroup {
    pub sha256: String,
    pub size: u64,
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderCompareProgress {
    pub phase: String,
    pub scanned: usize,
    pub done: usize,
    pub total: usize,
    pub current: String,
}

#[inline]
fn is_cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|flag| flag.load(AtomicOrdering::Relaxed))
}

#[derive(Debug, Clone)]
pub(crate) struct ScannedItem {
    pub rel_path: String,
    pub meta: SideFileMeta,
    pub source_root: PathBuf,
    /// Precomputed SHA-256 digest populated during single-pass sequential archive scans
    /// (`.tar`, `.tar.gz`, `.gz`, `.7z`) to avoid O(N × ArchiveSize) re-decompression.
    pub sha256: Option<[u8; 32]>,
    /// Precomputed binary-sniff flag (first 8 KB) populated during sequential archive scans.
    pub is_binary: Option<bool>,
}

pub(crate) fn build_globset(patterns: &[String]) -> Option<GlobSet> {
    let mut builder = GlobSetBuilder::new();
    let mut added = 0usize;
    for raw in patterns {
        let pat = raw.trim();
        if pat.is_empty() {
            continue;
        }
        // Match both bare name and nested path
        if let Ok(g) = Glob::new(pat) {
            builder.add(g);
            added += 1;
        }
        if !pat.contains('/') {
            if let Ok(g) = Glob::new(&format!("**/{pat}")) {
                builder.add(g);
                added += 1;
            }
            if !pat.contains('*') {
                if let Ok(g) = Glob::new(&format!("**/{pat}/**")) {
                    builder.add(g);
                    added += 1;
                }
            }
        }
    }
    if added == 0 {
        None
    } else {
        builder.build().ok()
    }
}

pub(crate) fn scan_directory(
    root: &Path,
    opts: &FolderCompareOptions,
    include_set: Option<&GlobSet>,
    exclude_set: Option<&GlobSet>,
) -> CoreResult<BTreeMap<String, ScannedItem>> {
    scan_directory_cancellable(root, opts, include_set, exclude_set, None, None)
}

#[cfg(unix)]
fn extract_posix_mode_and_exec(
    meta: Option<&std::fs::Metadata>,
    is_dir: bool,
) -> (Option<u32>, Option<bool>) {
    use std::os::unix::fs::PermissionsExt;
    let Some(m) = meta else {
        return (None, None);
    };
    let mode = m.permissions().mode() & 0o7777;
    let is_exec = if is_dir {
        None
    } else {
        Some((mode & 0o111) != 0)
    };
    (Some(mode), is_exec)
}

#[cfg(not(unix))]
fn extract_posix_mode_and_exec(
    _meta: Option<&std::fs::Metadata>,
    _is_dir: bool,
) -> (Option<u32>, Option<bool>) {
    (None, None)
}

fn compare_posix_permissions(l: &SideFileMeta, r: &SideFileMeta) -> Option<String> {
    match (l.posix_mode, r.posix_mode) {
        (Some(lm), Some(rm)) if (lm & 0o7777) != (rm & 0o7777) => {
            let l_bits = lm & 0o7777;
            let r_bits = rm & 0o7777;
            Some(format!(
                "权限不同 ({l_bits:04o} ≠ {r_bits:04o}) / Permissions differ ({l_bits:04o} vs {r_bits:04o})"
            ))
        }
        _ => match (l.is_executable, r.is_executable) {
            (Some(le), Some(re)) if le != re => Some(format!(
                "可执行权限不同 ({} ≠ {}) / Executable bit differs ({le} vs {re})",
                if le { "+x" } else { "-x" },
                if re { "+x" } else { "-x" }
            )),
            _ => None,
        },
    }
}

pub(crate) fn scan_directory_cancellable(
    root: &Path,
    opts: &FolderCompareOptions,
    include_set: Option<&GlobSet>,
    exclude_set: Option<&GlobSet>,
    cancel: Option<&AtomicBool>,
    on_item: Option<&(dyn Fn() + Sync)>,
) -> CoreResult<BTreeMap<String, ScannedItem>> {
    if is_cancelled(cancel) {
        return Err(CoreError::Cancelled);
    }
    if !root.exists() {
        return Err(CoreError::NotFound(root.display().to_string()));
    }
    if is_archive_path(root) {
        return scan_archive_with_password(
            root,
            include_set,
            exclude_set,
            opts.max_depth,
            opts.archive_password.as_deref(),
        );
    }
    if is_snapshot_path(root) {
        return crate::snapshot::scan_snapshot(root, include_set, exclude_set, opts.max_depth);
    }
    if !root.is_dir() {
        return Err(CoreError::InvalidInput(format!(
            "路径不是文件夹或受支持的压缩包 / Not a folder or supported archive: {}",
            root.display()
        )));
    }

    let mut map = BTreeMap::new();
    // Never follow symlinks into recursive directory loops when raw symlink comparison is enabled.
    let follow_links = opts.follow_symlinks && !opts.compare_symlinks;
    let mut walker = WalkDir::new(root).follow_links(follow_links);
    if let Some(d) = opts.max_depth {
        walker = walker.max_depth(d);
    }

    let it = walker.into_iter().filter_entry(|entry| {
        if is_cancelled(cancel) {
            return false;
        }
        if entry.depth() == 0 {
            return true;
        }
        let Ok(rel) = entry.path().strip_prefix(root) else {
            return true;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if let Some(ex) = exclude_set {
            if ex.is_match(&rel_str) || ex.is_match(entry.file_name().to_string_lossy().as_ref()) {
                return false;
            }
        }
        true
    });

    for entry in it.flatten() {
        if is_cancelled(cancel) {
            return Err(CoreError::Cancelled);
        }
        if entry.depth() == 0 {
            continue;
        }
        let ft = entry.file_type();
        let is_symlink_ft = ft.is_symlink();
        if is_symlink_ft {
            if !opts.compare_symlinks && !follow_links {
                continue;
            }
        } else if !ft.is_dir() && !ft.is_file() {
            // Skip FIFOs, sockets, and device nodes so we never hang.
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(root) else {
            continue;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");

        if opts.compare_symlinks && is_symlink_ft {
            if let Some(inc) = include_set {
                let name = entry.file_name().to_string_lossy();
                if !inc.is_match(&rel_str) && !inc.is_match(name.as_ref()) {
                    continue;
                }
            }
            let sym_meta = std::fs::symlink_metadata(entry.path()).ok();
            let target = std::fs::read_link(entry.path())
                .ok()
                .map(|t| t.to_string_lossy().into_owned());
            let modified_ms = sym_meta
                .as_ref()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            let target_len = target.as_ref().map_or(0, |s| s.len() as u64);
            map.insert(
                rel_str.clone(),
                ScannedItem {
                    rel_path: rel_str,
                    meta: SideFileMeta {
                        full_path: clean_display_path(entry.path()),
                        size: target_len,
                        modified_ms,
                        is_dir: false,
                        is_archive_entry: false,
                        crc32: None,
                        is_executable: None,
                        posix_mode: None,
                        symlink_target: target,
                    },
                    source_root: root.to_path_buf(),
                    sha256: None,
                    is_binary: None,
                },
            );
            if let Some(cb) = on_item {
                cb();
            }
            continue;
        }

        let is_dir = ft.is_dir();

        if !is_dir {
            if let Some(inc) = include_set {
                let name = entry.file_name().to_string_lossy();
                if !inc.is_match(&rel_str) && !inc.is_match(name.as_ref()) {
                    continue;
                }
            }
        }

        // WalkDir with follow_links(false) reuses FindNextFileW metadata on Windows and lstat on Unix.
        let meta = entry.metadata().ok();
        if !follow_links {
            if let Some(ref m) = meta {
                if is_symlink_or_reparse(m) {
                    if opts.compare_symlinks {
                        let target = std::fs::read_link(entry.path())
                            .ok()
                            .map(|t| t.to_string_lossy().into_owned());
                        let modified_ms = m
                            .modified()
                            .ok()
                            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                            .map(|d| d.as_millis() as i64)
                            .unwrap_or(0);
                        let target_len = target.as_ref().map_or(0, |s| s.len() as u64);
                        map.insert(
                            rel_str.clone(),
                            ScannedItem {
                                rel_path: rel_str,
                                meta: SideFileMeta {
                                    full_path: clean_display_path(entry.path()),
                                    size: target_len,
                                    modified_ms,
                                    is_dir: false,
                                    is_archive_entry: false,
                                    crc32: None,
                                    is_executable: None,
                                    posix_mode: None,
                                    symlink_target: target,
                                },
                                source_root: root.to_path_buf(),
                                sha256: None,
                                is_binary: None,
                            },
                        );
                        if let Some(cb) = on_item {
                            cb();
                        }
                    }
                    continue;
                }
            }
        }
        let size = meta
            .as_ref()
            .map(|m| if is_dir { 0 } else { m.len() })
            .unwrap_or(0);
        let modified_ms = meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let (posix_mode, is_executable) = extract_posix_mode_and_exec(meta.as_ref(), is_dir);

        map.insert(
            rel_str.clone(),
            ScannedItem {
                rel_path: rel_str,
                meta: SideFileMeta {
                    full_path: clean_display_path(entry.path()),
                    size,
                    modified_ms,
                    is_dir,
                    is_archive_entry: false,
                    crc32: None,
                    is_executable,
                    posix_mode,
                    symlink_target: None,
                },
                source_root: root.to_path_buf(),
                sha256: None,
                is_binary: None,
            },
        );
        if let Some(cb) = on_item {
            cb();
        }
    }

    if is_cancelled(cancel) {
        return Err(CoreError::Cancelled);
    }

    Ok(map)
}

pub(crate) fn read_item_bytes(item: &ScannedItem) -> CoreResult<Vec<u8>> {
    read_item_bytes_with_password(item, None)
}

pub(crate) fn read_item_bytes_with_password(
    item: &ScannedItem,
    password: Option<&str>,
) -> CoreResult<Vec<u8>> {
    if item.meta.is_archive_entry {
        read_archive_entry_bytes_with_password(&item.source_root, &item.rel_path, password)
    } else {
        let file = File::open(&item.meta.full_path)?;
        let mut buf = Vec::with_capacity((item.meta.size as usize).min(4 * 1024 * 1024));
        file.take(MAX_ARCHIVE_ENTRY_BYTES.saturating_add(1))
            .read_to_end(&mut buf)?;
        if buf.len() as u64 > MAX_ARCHIVE_ENTRY_BYTES {
            return Err(CoreError::FileTooLarge(format!(
                "{} 超过单文件读取上限 ({} MB)",
                item.meta.full_path,
                MAX_ARCHIVE_ENTRY_BYTES / (1024 * 1024)
            )));
        }
        Ok(buf)
    }
}

fn sniff_item_is_binary(item: &ScannedItem) -> Option<bool> {
    if let Some(b) = item.is_binary {
        return Some(b);
    }
    if item.meta.is_archive_entry {
        return None;
    }
    let mut f = File::open(&item.meta.full_path).ok()?;
    let mut buf = [0u8; 8192];
    let n = f.read(&mut buf).ok()?;
    Some(is_probably_binary(&buf[..n]))
}

/// Reads until `buf` is full or EOF is reached, avoiding false diffs on short reads (SMB/FUSE).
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

pub(crate) fn compute_file_crc32(item: &ScannedItem) -> CoreResult<u32> {
    compute_file_crc32_cancellable(item, None, None)
}

fn compute_file_crc32_cancellable(
    item: &ScannedItem,
    cancel: Option<&AtomicBool>,
    archive_password: Option<&str>,
) -> CoreResult<u32> {
    if is_cancelled(cancel) {
        return Err(CoreError::Cancelled);
    }
    if let Some(c) = item.meta.crc32 {
        return Ok(c);
    }
    if item.meta.is_archive_entry {
        let bytes = read_item_bytes_with_password(item, archive_password)?;
        return Ok(crc32fast::hash(&bytes));
    }
    let mut reader = File::open(&item.meta.full_path)?;
    let mut hasher = crc32fast::Hasher::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        if is_cancelled(cancel) {
            return Err(CoreError::Cancelled);
        }
        let n = read_chunk_full(&mut reader, &mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize())
}

pub(crate) fn compute_file_sha256(item: &ScannedItem) -> CoreResult<[u8; 32]> {
    compute_file_sha256_cancellable(item, None, None)
}

fn compute_file_sha256_cancellable(
    item: &ScannedItem,
    cancel: Option<&AtomicBool>,
    archive_password: Option<&str>,
) -> CoreResult<[u8; 32]> {
    if is_cancelled(cancel) {
        return Err(CoreError::Cancelled);
    }
    if let Some(digest) = item.sha256 {
        return Ok(digest);
    }
    if item.meta.is_archive_entry {
        let bytes = read_item_bytes_with_password(item, archive_password)?;
        let mut h = Sha256::new();
        h.update(&bytes);
        return Ok(h.finalize().into());
    }
    let mut reader = File::open(&item.meta.full_path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        if is_cancelled(cancel) {
            return Err(CoreError::Cancelled);
        }
        let n = read_chunk_full(&mut reader, &mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().into())
}

pub(crate) fn compare_binary_streams(left: &ScannedItem, right: &ScannedItem) -> CoreResult<bool> {
    compare_binary_streams_cancellable(left, right, None, None)
}

fn compare_binary_streams_cancellable(
    left: &ScannedItem,
    right: &ScannedItem,
    cancel: Option<&AtomicBool>,
    archive_password: Option<&str>,
) -> CoreResult<bool> {
    if is_cancelled(cancel) {
        return Err(CoreError::Cancelled);
    }
    if left.meta.size != right.meta.size {
        return Ok(false);
    }
    // Fast-path CRC32 rejection when both sides already have header/scan CRCs (0 bytes decompressed)
    if let (Some(cl), Some(cr)) = (left.meta.crc32, right.meta.crc32) {
        if cl != cr {
            return Ok(false);
        }
    }
    // Fast-path precomputed SHA-256 (avoids re-decompressing .tar/.tar.gz/.7z per entry)
    match (left.sha256, right.sha256) {
        (Some(hl), Some(hr)) => return Ok(hl == hr),
        (Some(hl), None) => {
            return Ok(hl == compute_file_sha256_cancellable(right, cancel, archive_password)?);
        }
        (None, Some(hr)) => {
            return Ok(compute_file_sha256_cancellable(left, cancel, archive_password)? == hr);
        }
        (None, None) => {}
    }
    if left.meta.is_archive_entry || right.meta.is_archive_entry {
        return Ok(
            read_item_bytes_with_password(left, archive_password)?
                == read_item_bytes_with_password(right, archive_password)?,
        );
    }
    let mut fl = File::open(&left.meta.full_path)?;
    let mut fr = File::open(&right.meta.full_path)?;
    let mut bl = [0u8; 64 * 1024];
    let mut br = [0u8; 64 * 1024];
    loop {
        if is_cancelled(cancel) {
            return Err(CoreError::Cancelled);
        }
        let nl = read_chunk_full(&mut fl, &mut bl)?;
        let nr = read_chunk_full(&mut fr, &mut br)?;
        if nl != nr || bl[..nl] != br[..nr] {
            return Ok(false);
        }
        if nl == 0 {
            return Ok(true);
        }
    }
}

pub(crate) fn compare_file_pair(
    left: &ScannedItem,
    right: &ScannedItem,
    opts: &FolderCompareOptions,
) -> (FolderDiffStatus, Option<String>) {
    compare_file_pair_cancellable(left, right, opts, None)
        .unwrap_or((FolderDiffStatus::Error, None))
}

fn compare_file_pair_cancellable(
    left: &ScannedItem,
    right: &ScannedItem,
    opts: &FolderCompareOptions,
    cancel: Option<&AtomicBool>,
) -> CoreResult<(FolderDiffStatus, Option<String>)> {
    if is_cancelled(cancel) {
        return Err(CoreError::Cancelled);
    }
    let tol_ms = opts.timestamp_tolerance_secs.max(0).saturating_mul(1000);
    let delta_ms = left.meta.modified_ms.saturating_sub(right.meta.modified_ms);
    let newer_status = if delta_ms > tol_ms {
        FolderDiffStatus::LeftNewer
    } else if delta_ms < -tol_ms {
        FolderDiffStatus::RightNewer
    } else {
        FolderDiffStatus::Diff
    };

    match opts.criteria {
        CompareCriteria::TimestampSize => {
            if left.meta.size == right.meta.size && delta_ms.abs() <= tol_ms {
                Ok((FolderDiffStatus::Same, None))
            } else if delta_ms > tol_ms {
                let msg = if left.meta.size != right.meta.size {
                    "大小不同 · 左侧较新"
                } else {
                    "左侧较新"
                };
                Ok((FolderDiffStatus::LeftNewer, Some(msg.into())))
            } else if delta_ms < -tol_ms {
                let msg = if left.meta.size != right.meta.size {
                    "大小不同 · 右侧较新"
                } else {
                    "右侧较新"
                };
                Ok((FolderDiffStatus::RightNewer, Some(msg.into())))
            } else {
                Ok((FolderDiffStatus::Diff, Some("文件大小不同".into())))
            }
        }
        CompareCriteria::Binary => {
            match compare_binary_streams_cancellable(
                left,
                right,
                cancel,
                opts.archive_password.as_deref(),
            ) {
                Ok(true) => Ok((FolderDiffStatus::Same, None)),
                Ok(false) => Ok((newer_status, Some("二进制内容不同".into()))),
                Err(CoreError::Cancelled) => Err(CoreError::Cancelled),
                Err(e) => Ok((FolderDiffStatus::Error, Some(e.to_string()))),
            }
        }
        CompareCriteria::Crc32 => {
            if left.meta.size != right.meta.size {
                return Ok((newer_status, Some("大小/CRC 不同".into())));
            }
            match (
                compute_file_crc32_cancellable(left, cancel, opts.archive_password.as_deref()),
                compute_file_crc32_cancellable(right, cancel, opts.archive_password.as_deref()),
            ) {
                (Ok(cl), Ok(cr)) if cl == cr => {
                    Ok((FolderDiffStatus::Same, Some(format!("CRC:{cl:08X}"))))
                }
                (Ok(cl), Ok(cr)) => Ok((newer_status, Some(format!("CRC {cl:08X} ≠ {cr:08X}")))),
                (Err(CoreError::Cancelled), _) | (_, Err(CoreError::Cancelled)) => {
                    Err(CoreError::Cancelled)
                }
                (Err(e), _) | (_, Err(e)) => Ok((FolderDiffStatus::Error, Some(e.to_string()))),
            }
        }
        CompareCriteria::Sha256 => {
            if left.meta.size != right.meta.size {
                return Ok((newer_status, Some("大小/SHA-256 不同".into())));
            }
            match (
                compute_file_sha256_cancellable(left, cancel, opts.archive_password.as_deref()),
                compute_file_sha256_cancellable(right, cancel, opts.archive_password.as_deref()),
            ) {
                (Ok(hl), Ok(hr)) if hl == hr => Ok((FolderDiffStatus::Same, None)),
                (Ok(_), Ok(_)) => Ok((newer_status, Some("SHA-256 不同".into()))),
                (Err(CoreError::Cancelled), _) | (_, Err(CoreError::Cancelled)) => {
                    Err(CoreError::Cancelled)
                }
                (Err(e), _) | (_, Err(e)) => Ok((FolderDiffStatus::Error, Some(e.to_string()))),
            }
        }
        CompareCriteria::RulesBased => {
            const MAX_RULES_BYTES: u64 = 16 * 1024 * 1024;
            fn doc_name_of(item: &ScannedItem) -> &str {
                if !item.rel_path.is_empty() {
                    item.rel_path.as_str()
                } else {
                    cleardiff_core::split_archive_virtual_path(&item.meta.full_path)
                        .map(|(_, inner)| inner)
                        .unwrap_or(item.meta.full_path.as_str())
                }
            }
            let left_doc_name = doc_name_of(left);
            let right_doc_name = doc_name_of(right);
            let both_documents = cleardiff_core::document::document_format_of_name(left_doc_name)
                .is_some()
                && cleardiff_core::document::document_format_of_name(right_doc_name).is_some();

            if both_documents
                && left.meta.size <= MAX_RULES_BYTES
                && right.meta.size <= MAX_RULES_BYTES
            {
                // Fast-path byte-identical documents using precomputed digests before extraction.
                if left.meta.size == right.meta.size {
                    if let (Some(hl), Some(hr)) = (left.sha256, right.sha256) {
                        if hl == hr {
                            return Ok((FolderDiffStatus::Same, None));
                        }
                    }
                }
                return match (
                    read_item_bytes_with_password(left, opts.archive_password.as_deref()),
                    read_item_bytes_with_password(right, opts.archive_password.as_deref()),
                ) {
                    (Ok(bl), Ok(br)) => {
                        if is_cancelled(cancel) {
                            return Err(CoreError::Cancelled);
                        }
                        if bl == br {
                            return Ok((FolderDiffStatus::Same, None));
                        }
                        let ext_l =
                            cleardiff_core::document::extract_document_bytes(left_doc_name, &bl);
                        let ext_r =
                            cleardiff_core::document::extract_document_bytes(right_doc_name, &br);
                        match (ext_l, ext_r) {
                            (Ok(Some(dl)), Ok(Some(dr))) => {
                                let mut fast_opts = opts.text_rules.clone();
                                fast_opts.compute_inline = false;
                                let diff = diff_texts(&dl.text, &dr.text, &fast_opts);
                                if diff.stats.total_hunks == 0 {
                                    Ok((FolderDiffStatus::Same, Some("文档正文按规则一致".into())))
                                } else {
                                    Ok((
                                        newer_status,
                                        Some(format!("{} 处文档正文差异", diff.stats.total_hunks)),
                                    ))
                                }
                            }
                            _ => Ok((newer_status, Some("二进制不同".into()))),
                        }
                    }
                    (Err(e), _) | (_, Err(e)) => Ok((FolderDiffStatus::Error, Some(e.to_string()))),
                };
            }

            // Fall back to binary comparison for files > 16MB or binary files (sniffing 8KB first!)
            if left.meta.size > MAX_RULES_BYTES
                || right.meta.size > MAX_RULES_BYTES
                || sniff_item_is_binary(left) == Some(true)
                || sniff_item_is_binary(right) == Some(true)
            {
                return match compare_binary_streams_cancellable(
                    left,
                    right,
                    cancel,
                    opts.archive_password.as_deref(),
                ) {
                    Ok(true) => Ok((FolderDiffStatus::Same, None)),
                    Ok(false) => Ok((newer_status, Some("二进制不同".into()))),
                    Err(CoreError::Cancelled) => Err(CoreError::Cancelled),
                    Err(e) => Ok((FolderDiffStatus::Error, Some(e.to_string()))),
                };
            }
            // Fast-path byte-identical files using precomputed digests before full decode/diff
            if left.meta.size == right.meta.size {
                if let (Some(hl), Some(hr)) = (left.sha256, right.sha256) {
                    if hl == hr {
                        return Ok((FolderDiffStatus::Same, None));
                    }
                }
            }
            match (
                read_item_bytes_with_password(left, opts.archive_password.as_deref()),
                read_item_bytes_with_password(right, opts.archive_password.as_deref()),
            ) {
                (Ok(bl), Ok(br)) => {
                    if is_cancelled(cancel) {
                        return Err(CoreError::Cancelled);
                    }
                    if bl == br {
                        return Ok((FolderDiffStatus::Same, None));
                    }
                    if is_probably_binary(&bl) || is_probably_binary(&br) {
                        return Ok((newer_status, Some("二进制不同".into())));
                    }
                    let (tl, tr) = if opts.text_rules.ignore_line_endings {
                        let (l, _, _, _) = decode_bytes(&bl, None);
                        let (r, _, _, _) = decode_bytes(&br, None);
                        (l, r)
                    } else {
                        let (l, _, _, _) = decode_bytes_raw(&bl, None);
                        let (r, _, _, _) = decode_bytes_raw(&br, None);
                        (l, r)
                    };
                    let mut fast_opts = opts.text_rules.clone();
                    fast_opts.compute_inline = false;
                    let diff = diff_texts(&tl, &tr, &fast_opts);
                    if diff.stats.total_hunks == 0 {
                        Ok((FolderDiffStatus::Same, Some("按规则一致".into())))
                    } else {
                        Ok((
                            newer_status,
                            Some(format!("{} 处文本差异", diff.stats.total_hunks)),
                        ))
                    }
                }
                (Err(e), _) | (_, Err(e)) => Ok((FolderDiffStatus::Error, Some(e.to_string()))),
            }
        }
    }
}

fn cmp_case_insensitive_zero_alloc(a: &str, b: &str) -> Ordering {
    if a.is_ascii() && b.is_ascii() {
        for (&ab, &bb) in a.as_bytes().iter().zip(b.as_bytes().iter()) {
            let ord = ab.to_ascii_lowercase().cmp(&bb.to_ascii_lowercase());
            if ord != Ordering::Equal {
                return ord;
            }
        }
        return a.len().cmp(&b.len());
    }
    let mut ai = a.chars().flat_map(|c| c.to_lowercase());
    let mut bi = b.chars().flat_map(|c| c.to_lowercase());
    loop {
        match (ai.next(), bi.next()) {
            (Some(ac), Some(bc)) => {
                let ord = ac.cmp(&bc);
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
        }
    }
}

/// Strictly transitive folder-tree comparator: directories before files within each
/// parent directory, case-insensitive name ordering with exact tie-breaker so case-colliding
/// siblings (`Docs/`, `docs/`, `Docs/a.txt`) never violate `Ord` transitivity.
/// Uses streaming `split('/')` with zero heap allocations per comparison.
pub(crate) fn compare_tree_paths(
    a_rel: &str,
    a_is_dir: bool,
    b_rel: &str,
    b_is_dir: bool,
) -> Ordering {
    let mut a_iter = a_rel.split('/').peekable();
    let mut b_iter = b_rel.split('/').peekable();
    loop {
        match (a_iter.next(), b_iter.next()) {
            (Some(ap), Some(bp)) => {
                if ap != bp {
                    let a_is_dir_here = a_iter.peek().is_some() || a_is_dir;
                    let b_is_dir_here = b_iter.peek().is_some() || b_is_dir;
                    return b_is_dir_here
                        .cmp(&a_is_dir_here)
                        .then_with(|| cmp_case_insensitive_zero_alloc(ap, bp))
                        .then_with(|| ap.cmp(bp));
                }
            }
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
        }
    }
}

/// Fast 8 KB head+tail partial hash pre-filter to eliminate non-matching large same-size files
/// without reading gigabytes of disk data.
fn partial_hash_path(path: &Path, size: u64) -> CoreResult<[u8; 32]> {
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

fn partial_hash_item(item: &ScannedItem) -> CoreResult<[u8; 32]> {
    if let Some(full) = item.sha256 {
        return Ok(full);
    }
    if item.meta.is_archive_entry {
        return compute_file_sha256(item);
    }
    partial_hash_path(Path::new(&item.meta.full_path), item.meta.size)
}

/// Pairs left-orphan and right-orphan files with identical size + SHA-256 content as
/// `FolderDiffStatus::Renamed` linked rows, returning the number of matched pairs.
fn detect_renamed_files(
    nodes: &mut [FolderEntryNode],
    left_map: &BTreeMap<String, ScannedItem>,
    right_map: &BTreeMap<String, ScannedItem>,
    cancel: Option<&AtomicBool>,
) -> CoreResult<usize> {
    if is_cancelled(cancel) {
        return Err(CoreError::Cancelled);
    }
    let mut left_by_size: BTreeMap<u64, Vec<usize>> = BTreeMap::new();
    let mut right_by_size: BTreeMap<u64, Vec<usize>> = BTreeMap::new();

    for (idx, node) in nodes.iter().enumerate() {
        if node.is_dir {
            continue;
        }
        match node.status {
            FolderDiffStatus::LeftOrphan => {
                if let Some(m) = &node.left {
                    left_by_size.entry(m.size).or_default().push(idx);
                }
            }
            FolderDiffStatus::RightOrphan => {
                if let Some(m) = &node.right {
                    right_by_size.entry(m.size).or_default().push(idx);
                }
            }
            _ => {}
        }
    }

    // Collect only indices whose size exists on BOTH sides
    let mut left_candidates: Vec<(u64, usize)> = Vec::new();
    let mut right_candidates: Vec<(u64, usize)> = Vec::new();
    for (size, l_indices) in &left_by_size {
        if let Some(r_indices) = right_by_size.get(size) {
            for &li in l_indices {
                left_candidates.push((*size, li));
            }
            for &ri in r_indices {
                right_candidates.push((*size, ri));
            }
        }
    }
    if left_candidates.is_empty() || right_candidates.is_empty() {
        return Ok(0);
    }

    // Stage 2: fast 8KB head+tail partial hash pre-filter for large disk files (> 8KB)
    let mut left_small_or_surviving: Vec<(u64, usize)> = Vec::new();
    let mut right_small_or_surviving: Vec<(u64, usize)> = Vec::new();
    let mut left_large: Vec<(u64, usize)> = Vec::new();
    let mut right_large: Vec<(u64, usize)> = Vec::new();

    for (size, idx) in left_candidates {
        let is_disk_large = size > 8192
            && left_map
                .get(&nodes[idx].rel_path)
                .is_some_and(|it| !it.meta.is_archive_entry && it.sha256.is_none());
        if is_disk_large {
            left_large.push((size, idx));
        } else {
            left_small_or_surviving.push((size, idx));
        }
    }
    for (size, idx) in right_candidates {
        let is_disk_large = size > 8192
            && right_map
                .get(&nodes[idx].rel_path)
                .is_some_and(|it| !it.meta.is_archive_entry && it.sha256.is_none());
        if is_disk_large {
            right_large.push((size, idx));
        } else {
            right_small_or_surviving.push((size, idx));
        }
    }

    if !left_large.is_empty() && !right_large.is_empty() {
        let l_part: Vec<((u64, [u8; 32]), usize)> = left_large
            .into_par_iter()
            .filter_map(|(size, idx)| {
                if is_cancelled(cancel) {
                    return None;
                }
                let item = left_map.get(&nodes[idx].rel_path)?;
                partial_hash_item(item).ok().map(|h| ((size, h), idx))
            })
            .collect();
        if is_cancelled(cancel) {
            return Err(CoreError::Cancelled);
        }
        let r_part: Vec<((u64, [u8; 32]), usize)> = right_large
            .into_par_iter()
            .filter_map(|(size, idx)| {
                if is_cancelled(cancel) {
                    return None;
                }
                let item = right_map.get(&nodes[idx].rel_path)?;
                partial_hash_item(item).ok().map(|h| ((size, h), idx))
            })
            .collect();
        if is_cancelled(cancel) {
            return Err(CoreError::Cancelled);
        }
        let r_keys: BTreeSet<(u64, [u8; 32])> = r_part.iter().map(|(k, _)| *k).collect();
        let mut l_matched_keys: BTreeSet<(u64, [u8; 32])> = BTreeSet::new();
        for (k, idx) in l_part {
            if r_keys.contains(&k) {
                l_matched_keys.insert(k);
                left_small_or_surviving.push((k.0, idx));
            }
        }
        for (k, idx) in r_part {
            if l_matched_keys.contains(&k) {
                right_small_or_surviving.push((k.0, idx));
            }
        }
    } else {
        // Mixed disk/archive same-size candidates must still be hashed directly.
        left_small_or_surviving.extend(left_large);
        right_small_or_surviving.extend(right_large);
    }

    // Stage 3: Full SHA-256 on surviving candidates in parallel (0-byte files need no I/O)
    let zero_hash = [0u8; 32];
    let left_hashed: Vec<((u64, [u8; 32]), usize)> = left_small_or_surviving
        .into_par_iter()
        .filter_map(|(size, idx)| {
            if is_cancelled(cancel) {
                return None;
            }
            if size == 0 {
                return Some(((0, zero_hash), idx));
            }
            let item = left_map.get(&nodes[idx].rel_path)?;
            compute_file_sha256_cancellable(item, cancel, None)
                .ok()
                .map(|h| ((size, h), idx))
        })
        .collect();
    if is_cancelled(cancel) {
        return Err(CoreError::Cancelled);
    }
    let right_hashed: Vec<((u64, [u8; 32]), usize)> = right_small_or_surviving
        .into_par_iter()
        .filter_map(|(size, idx)| {
            if is_cancelled(cancel) {
                return None;
            }
            if size == 0 {
                return Some(((0, zero_hash), idx));
            }
            let item = right_map.get(&nodes[idx].rel_path)?;
            compute_file_sha256_cancellable(item, cancel, None)
                .ok()
                .map(|h| ((size, h), idx))
        })
        .collect();
    if is_cancelled(cancel) {
        return Err(CoreError::Cancelled);
    }

    let mut left_buckets: BTreeMap<(u64, [u8; 32]), Vec<usize>> = BTreeMap::new();
    for (key, idx) in left_hashed {
        left_buckets.entry(key).or_default().push(idx);
    }
    let mut right_buckets: BTreeMap<(u64, [u8; 32]), Vec<usize>> = BTreeMap::new();
    for (key, idx) in right_hashed {
        right_buckets.entry(key).or_default().push(idx);
    }

    let mut pairs: Vec<(usize, usize)> = Vec::new();
    for ((size, hash), mut l_list) in left_buckets {
        let Some(mut r_list) = right_buckets.remove(&(size, hash)) else {
            continue;
        };
        l_list.sort_by(|&a, &b| nodes[a].rel_path.cmp(&nodes[b].rel_path));
        r_list.sort_by(|&a, &b| nodes[a].rel_path.cmp(&nodes[b].rel_path));

        let mut r_used = vec![false; r_list.len()];
        let mut l_unmatched: Vec<usize> = Vec::new();

        // Pass 1: prefer identical filename (pure directory move) using O(K) name index
        let mut right_by_name: std::collections::HashMap<&str, std::collections::VecDeque<usize>> =
            std::collections::HashMap::with_capacity(r_list.len());
        for (j, &ri) in r_list.iter().enumerate() {
            right_by_name
                .entry(nodes[ri].name.as_str())
                .or_default()
                .push_back(j);
        }
        for &li in &l_list {
            let l_name = nodes[li].name.as_str();
            if let Some(pos) = right_by_name.get_mut(l_name).and_then(|q| q.pop_front()) {
                r_used[pos] = true;
                pairs.push((li, r_list[pos]));
            } else {
                l_unmatched.push(li);
            }
        }

        // Pass 2: pair remaining non-empty orphans deterministically (renames / moves+renames).
        // Skip 0-byte cross-name pairing to avoid false matches between empty placeholders.
        if size > 0 {
            let r_remaining: Vec<usize> = r_list
                .iter()
                .enumerate()
                .filter_map(|(j, &ri)| (!r_used[j]).then_some(ri))
                .collect();
            for (li, ri) in l_unmatched.into_iter().zip(r_remaining) {
                pairs.push((li, ri));
            }
        }
    }

    for &(li, ri) in &pairs {
        let l_rel = nodes[li].rel_path.clone();
        let r_rel = nodes[ri].rel_path.clone();
        nodes[li].status = FolderDiffStatus::Renamed;
        nodes[li].paired_rel_path = Some(r_rel.clone());
        nodes[li].detail = Some(format!("重命名/移动 → {r_rel}"));

        nodes[ri].status = FolderDiffStatus::Renamed;
        nodes[ri].paired_rel_path = Some(l_rel.clone());
        nodes[ri].detail = Some(format!("重命名/移动 ← {l_rel}"));
    }

    Ok(pairs.len())
}

pub fn compare_folders(
    left_root: &Path,
    right_root: &Path,
    opts: &FolderCompareOptions,
) -> CoreResult<FolderCompareResult> {
    compare_folders_with_control(
        left_root,
        right_root,
        opts,
        None,
        None::<fn(FolderCompareProgress)>,
    )
}

pub fn compare_folders_with_control<F>(
    left_root: &Path,
    right_root: &Path,
    opts: &FolderCompareOptions,
    cancel: Option<&AtomicBool>,
    on_progress: Option<F>,
) -> CoreResult<FolderCompareResult>
where
    F: Fn(FolderCompareProgress) + Sync,
{
    let started = Instant::now();
    if is_cancelled(cancel) {
        return Err(CoreError::Cancelled);
    }
    validate_path(left_root)?;
    validate_path(right_root)?;

    let include_set = build_globset(&opts.include_masks);
    let exclude_set = build_globset(&opts.exclude_masks);

    const PROGRESS_INTERVAL: Duration = Duration::from_millis(80);
    let scanned_counter = AtomicUsize::new(0);
    let last_emit = Mutex::new(
        Instant::now()
            .checked_sub(Duration::from_secs(1))
            .unwrap_or_else(Instant::now),
    );
    let on_scan_item = || {
        let count = scanned_counter.fetch_add(1, AtomicOrdering::Relaxed) + 1;
        if count.trailing_zeros() >= 5 {
            if let Some(ref cb) = on_progress {
                if let Ok(mut last) = last_emit.try_lock() {
                    if last.elapsed() >= PROGRESS_INTERVAL {
                        *last = Instant::now();
                        cb(FolderCompareProgress {
                            phase: "scan".to_string(),
                            scanned: count,
                            done: 0,
                            total: 0,
                            current: String::new(),
                        });
                    }
                }
            }
        }
    };
    let scan_cb: Option<&(dyn Fn() + Sync)> = on_progress.as_ref().map(|_| &on_scan_item as &(dyn Fn() + Sync));

    let (left_res, right_res) = rayon::join(
        || {
            scan_directory_cancellable(
                left_root,
                opts,
                include_set.as_ref(),
                exclude_set.as_ref(),
                cancel,
                scan_cb,
            )
        },
        || {
            scan_directory_cancellable(
                right_root,
                opts,
                include_set.as_ref(),
                exclude_set.as_ref(),
                cancel,
                scan_cb,
            )
        },
    );
    let left_map = left_res?;
    let right_map = right_res?;
    if is_cancelled(cancel) {
        return Err(CoreError::Cancelled);
    }

    let mut all_keys: BTreeSet<String> = BTreeSet::new();
    for k in left_map.keys() {
        all_keys.insert(k.clone());
    }
    for k in right_map.keys() {
        all_keys.insert(k.clone());
    }

    let key_vec: Vec<String> = all_keys.into_iter().collect();
    let total_keys = key_vec.len();
    if let Some(ref cb) = on_progress {
        cb(FolderCompareProgress {
            phase: "scan".to_string(),
            scanned: total_keys,
            done: 0,
            total: total_keys,
            current: String::new(),
        });
    }

    let done_counter = AtomicUsize::new(0);
    // Evaluate every node in parallel via rayon
    let mut nodes: Vec<FolderEntryNode> = key_vec
        .par_iter()
        .map(|rel| -> CoreResult<FolderEntryNode> {
            if is_cancelled(cancel) {
                return Err(CoreError::Cancelled);
            }
            let l_opt = left_map.get(rel);
            let r_opt = right_map.get(rel);
            let is_dir = l_opt.map(|x| x.meta.is_dir).unwrap_or(false)
                || r_opt.map(|x| x.meta.is_dir).unwrap_or(false);
            let name = rel.rsplit('/').next().unwrap_or(rel).to_string();
            let parent_rel = rel
                .rsplit_once('/')
                .map(|(p, _)| p.to_string())
                .unwrap_or_default();
            let depth = rel.matches('/').count();
            let is_archive = !is_dir && archive_kind_from_name(&name).is_some();

            let (status, detail, content_diff, metadata_diff_note) = match (l_opt, r_opt) {
                (Some(l), Some(r)) => {
                    if opts.compare_symlinks
                        && (l.meta.symlink_target.is_some() || r.meta.symlink_target.is_some())
                    {
                        match (&l.meta.symlink_target, &r.meta.symlink_target) {
                            (Some(lt), Some(rt)) if lt == rt => (
                                FolderDiffStatus::Same,
                                Some(format!("符号链接一致 → {lt}")),
                                false,
                                None,
                            ),
                            (Some(lt), Some(rt)) => {
                                let note = format!(
                                    "符号链接目标不同: {lt} ≠ {rt} / Symlink target differs: {lt} vs {rt}"
                                );
                                (FolderDiffStatus::Diff, Some(note.clone()), true, Some(note))
                            }
                            (Some(lt), None) => {
                                let note = format!(
                                    "左侧为符号链接 (→ {lt})，右侧为普通条目 / Left is symlink (-> {lt}), right is regular entry"
                                );
                                (FolderDiffStatus::Diff, Some(note.clone()), true, Some(note))
                            }
                            (None, Some(rt)) => {
                                let note = format!(
                                    "右侧为符号链接 (→ {rt})，左侧为普通条目 / Right is symlink (-> {rt}), left is regular entry"
                                );
                                (FolderDiffStatus::Diff, Some(note.clone()), true, Some(note))
                            }
                            (None, None) => unreachable!(),
                        }
                    } else if l.meta.is_dir && r.meta.is_dir {
                        if opts.compare_permissions {
                            if let Some(note) = compare_posix_permissions(&l.meta, &r.meta) {
                                (
                                    FolderDiffStatus::Diff,
                                    Some(note.clone()),
                                    false,
                                    Some(note),
                                )
                            } else {
                                (FolderDiffStatus::Same, None, false, None)
                            }
                        } else {
                            (FolderDiffStatus::Same, None, false, None)
                        }
                    } else if l.meta.is_dir != r.meta.is_dir {
                        (
                            FolderDiffStatus::Diff,
                            Some("类型不同 (文件 vs 文件夹)".into()),
                            true,
                            None,
                        )
                    } else {
                        let (mut st, mut det) = compare_file_pair_cancellable(l, r, opts, cancel)?;
                        let is_content_diff = match opts.criteria {
                            CompareCriteria::TimestampSize => l.meta.size != r.meta.size,
                            CompareCriteria::Binary
                            | CompareCriteria::Crc32
                            | CompareCriteria::Sha256
                            | CompareCriteria::RulesBased => {
                                !matches!(st, FolderDiffStatus::Same | FolderDiffStatus::Error)
                            }
                        };
                        let meta_note = if opts.compare_permissions {
                            compare_posix_permissions(&l.meta, &r.meta)
                        } else {
                            None
                        };
                        if let Some(ref note) = meta_note {
                            if st == FolderDiffStatus::Same {
                                st = FolderDiffStatus::Diff;
                            }
                            det = match det {
                                Some(existing) => Some(format!("{existing} · {note}")),
                                None => Some(note.clone()),
                            };
                        }
                        (st, det, is_content_diff, meta_note)
                    }
                }
                (Some(_), None) => (FolderDiffStatus::LeftOrphan, None, false, None),
                (None, Some(_)) => (FolderDiffStatus::RightOrphan, None, false, None),
                (None, None) => unreachable!(),
            };

            let done = done_counter.fetch_add(1, AtomicOrdering::Relaxed) + 1;
            if let Some(ref cb) = on_progress {
                let emit_now = if done == total_keys {
                    true
                } else if let Ok(mut last) = last_emit.try_lock() {
                    if last.elapsed() >= PROGRESS_INTERVAL {
                        *last = Instant::now();
                        true
                    } else {
                        false
                    }
                } else {
                    false
                };
                if emit_now {
                    cb(FolderCompareProgress {
                        phase: "compare".to_string(),
                        scanned: total_keys,
                        done,
                        total: total_keys,
                        current: rel.clone(),
                    });
                }
            }

            Ok(FolderEntryNode {
                rel_path: rel.clone(),
                name,
                parent_rel,
                depth,
                is_dir,
                is_archive,
                status,
                left: l_opt.map(|x| x.meta.clone()),
                right: r_opt.map(|x| x.meta.clone()),
                detail,
                paired_rel_path: None,
                content_diff,
                diff_child_count: 0,
                metadata_diff_note,
            })
        })
        .collect::<CoreResult<Vec<FolderEntryNode>>>()?;

    if is_cancelled(cancel) {
        return Err(CoreError::Cancelled);
    }

    // Sort directories before files within each parent directory (strictly transitive)
    nodes.sort_by(|a, b| compare_tree_paths(&a.rel_path, a.is_dir, &b.rel_path, b.is_dir));

    // Optional size & modified-date range filtering on leaf files (a paired entry passes when
    // either side's file metadata matches the configured bounds).
    let has_attr_filter = opts.min_size_bytes.is_some()
        || opts.max_size_bytes.is_some()
        || opts.modified_after_ms.is_some()
        || opts.modified_before_ms.is_some();
    if has_attr_filter {
        let meta_matches = |m: &SideFileMeta| -> bool {
            if let Some(min_s) = opts.min_size_bytes {
                if m.size < min_s {
                    return false;
                }
            }
            if let Some(max_s) = opts.max_size_bytes {
                if m.size > max_s {
                    return false;
                }
            }
            if let Some(after) = opts.modified_after_ms {
                if m.modified_ms < after {
                    return false;
                }
            }
            if let Some(before) = opts.modified_before_ms {
                if m.modified_ms > before {
                    return false;
                }
            }
            true
        };
        nodes.retain(|n| {
            let is_pure_dir = n.is_dir
                && n.left.as_ref().map(|m| m.is_dir).unwrap_or(true)
                && n.right.as_ref().map(|m| m.is_dir).unwrap_or(true);
            if is_pure_dir {
                return true;
            }
            let l_ok = n.left.as_ref().is_some_and(|m| !m.is_dir && meta_matches(m));
            let r_ok = n.right.as_ref().is_some_and(|m| !m.is_dir && meta_matches(m));
            l_ok || r_ok
        });
    }

    // Optional renamed/moved detection before parent folder status bubbling
    let renamed_pairs = if opts.detect_renames {
        detect_renamed_files(&mut nodes, &left_map, &right_map, cancel)?
    } else {
        0
    };

    // Bubble up child diff statuses, content-diff flags, and changed child counts to parent folders
    // so collapsed folders clearly show differences.
    let mut folder_status: BTreeMap<String, FolderDiffStatus> = BTreeMap::new();
    let mut folder_content_diff: BTreeSet<String> = BTreeSet::new();
    let mut folder_diff_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut folder_has_files: BTreeSet<String> = BTreeSet::new();
    for node in &nodes {
        let is_pure_dir = node.is_dir
            && node.left.as_ref().map(|m| m.is_dir).unwrap_or(true)
            && node.right.as_ref().map(|m| m.is_dir).unwrap_or(true);
        if !is_pure_dir {
            let mut cur = node.parent_rel.as_str();
            while !cur.is_empty() {
                folder_has_files.insert(cur.to_string());
                let entry = folder_status
                    .entry(cur.to_string())
                    .or_insert(FolderDiffStatus::Same);
                *entry = merge_folder_status(*entry, node.status);
                if node.content_diff {
                    folder_content_diff.insert(cur.to_string());
                }
                if node.status != FolderDiffStatus::Same {
                    *folder_diff_counts.entry(cur.to_string()).or_insert(0) += 1;
                }
                cur = cur.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
            }
        }
    }

    for node in &mut nodes {
        let both_dirs = node.left.as_ref().is_some_and(|m| m.is_dir)
            && node.right.as_ref().is_some_and(|m| m.is_dir);
        if both_dirs {
            if let Some(&agg) = folder_status.get(&node.rel_path) {
                node.status = agg;
            }
            if folder_content_diff.contains(&node.rel_path) {
                node.content_diff = true;
            }
            if let Some(&cnt) = folder_diff_counts.get(&node.rel_path) {
                node.diff_child_count = cnt;
            }
        }
    }

    if opts.ignore_empty_dirs || has_attr_filter {
        nodes.retain(|n| {
            let is_pure_dir = n.is_dir
                && n.left.as_ref().map(|m| m.is_dir).unwrap_or(true)
                && n.right.as_ref().map(|m| m.is_dir).unwrap_or(true);
            !is_pure_dir || folder_has_files.contains(&n.rel_path)
        });
    }

    let mut stats = FolderCompareStats {
        renamed_files: renamed_pairs,
        ..Default::default()
    };
    for node in &nodes {
        let is_pure_dir = node.is_dir
            && node.left.as_ref().map(|m| m.is_dir).unwrap_or(true)
            && node.right.as_ref().map(|m| m.is_dir).unwrap_or(true);
        if is_pure_dir {
            continue;
        }
        stats.total_items += 1;
        if let Some(l) = &node.left {
            if !l.is_dir {
                stats.total_left_bytes += l.size;
            }
        }
        if let Some(r) = &node.right {
            if !r.is_dir {
                stats.total_right_bytes += r.size;
            }
        }
        if node.content_diff {
            stats.content_diff_files += 1;
        }
        match node.status {
            FolderDiffStatus::Same => stats.same_files += 1,
            FolderDiffStatus::Diff | FolderDiffStatus::Error => stats.diff_files += 1,
            FolderDiffStatus::LeftNewer => stats.left_newer_files += 1,
            FolderDiffStatus::RightNewer => stats.right_newer_files += 1,
            FolderDiffStatus::LeftOrphan => stats.left_orphan_files += 1,
            FolderDiffStatus::RightOrphan => stats.right_orphan_files += 1,
            FolderDiffStatus::Renamed => {} // Pair count tracked in `stats.renamed_files`
        }
    }
    stats.elapsed_ms = started.elapsed().as_millis() as u64;

    Ok(FolderCompareResult {
        left_root: clean_display_path(left_root),
        right_root: clean_display_path(right_root),
        left_is_archive: is_archive_path(left_root) || is_snapshot_path(left_root),
        right_is_archive: is_archive_path(right_root) || is_snapshot_path(right_root),
        entries: nodes,
        stats,
    })
}

fn merge_folder_status(current: FolderDiffStatus, child: FolderDiffStatus) -> FolderDiffStatus {
    if current == FolderDiffStatus::Same {
        return child;
    }
    if child == FolderDiffStatus::Same || current == child {
        return current;
    }
    FolderDiffStatus::Diff
}

pub fn export_folder_diff_html(title: &str, result: &FolderCompareResult) -> String {
    export_folder_diff_html_localized(title, result, "auto")
}

pub fn export_folder_diff_html_localized(
    title: &str,
    result: &FolderCompareResult,
    locale: &str,
) -> String {
    let lbls = cleardiff_core::ReportLabels::for_locale(locale);
    let mut rows = String::with_capacity(result.entries.len() * 120);
    for e in &result.entries {
        let indent = e.depth * 18;
        let icon = if e.is_dir { "📁" } else { "📄" };
        let status_label = match e.status {
            FolderDiffStatus::Same => ("same", lbls.same),
            FolderDiffStatus::Diff => ("diff", lbls.st_diff),
            FolderDiffStatus::LeftNewer => ("lnew", lbls.st_left_newer),
            FolderDiffStatus::RightNewer => ("rnew", lbls.st_right_newer),
            FolderDiffStatus::LeftOrphan => ("lorph", lbls.left_only),
            FolderDiffStatus::RightOrphan => ("rorph", lbls.right_only),
            FolderDiffStatus::Renamed => ("ren", lbls.renamed_moved),
            FolderDiffStatus::Error => ("diff", lbls.st_error),
        };
        let l_size = e
            .left
            .as_ref()
            .map(|m| {
                if m.is_dir {
                    "-".into()
                } else {
                    format!("{} B", m.size)
                }
            })
            .unwrap_or_default();
        let r_size = e
            .right
            .as_ref()
            .map(|m| {
                if m.is_dir {
                    "-".into()
                } else {
                    format!("{} B", m.size)
                }
            })
            .unwrap_or_default();
        let display_name = if let Some(partner) = &e.paired_rel_path {
            let arrow = if e.left.is_some() { "→" } else { "←" };
            format!("{} ({arrow} {})", e.name, partner)
        } else {
            e.name.clone()
        };
        rows.push_str(&format!(
            "<tr class=\"{cls}\"><td style=\"padding-left:{indent}px\">{icon} {name}</td><td>{ls}</td><td class=\"st\">{lbl}</td><td>{rs}</td></tr>\n",
            cls = status_label.0,
            indent = indent + 10,
            icon = icon,
            name = html_esc(&display_name),
            ls = l_size,
            lbl = status_label.1,
            rs = r_size,
        ));
    }

    format!(
        r#"<!DOCTYPE html>
<html lang="{html_lang}" dir="{html_dir}">
<head>
<meta charset="UTF-8" />
<title>{title}</title>
<style>
  body {{ margin: 0; font-family: -apple-system, "Segoe UI", "PingFang SC", sans-serif; background: #1e1f22; color: #dfe1e5; }}
  header {{ padding: 14px 20px; background: #2b2d30; border-bottom: 1px solid #393b40; }}
  h1 {{ margin: 0 0 6px; font-size: 16px; }}
  .meta {{ font-size: 12px; color: #9da1a8; display: flex; gap: 16px; flex-wrap: wrap; }}
  table {{ width: 100%; border-collapse: collapse; font-size: 13px; }}
  th {{ background: #25272b; text-align: left; padding: 8px 10px; border-bottom: 1px solid #393b40; }}
  td {{ padding: 5px 10px; border-bottom: 1px solid #2b2d32; }}
  tr.diff td.st {{ color: #f87171; font-weight: 600; }}
  tr.lnew td.st {{ color: #fb923c; font-weight: 600; }}
  tr.rnew td.st {{ color: #34d399; font-weight: 600; }}
  tr.lorph td.st {{ color: #a78bfa; font-weight: 600; }}
  tr.rorph td.st {{ color: #60a5fa; font-weight: 600; }}
  tr.ren td.st {{ color: #2dd4bf; font-weight: 600; }}
  tr.same td.st {{ color: #868a91; }}
</style>
</head>
<body>
<header>
  <h1>{heading} — {title}</h1>
  <div class="meta">
    <span>{left_lbl}: {left}</span>
    <span>{right_lbl}: {right}</span>
    <span>{same_lbl}: {same}</span>
    <span>{diff_lbl}: {diff}</span>
    <span>{lo_lbl}: {lo}</span>
    <span>{ro_lbl}: {ro}</span>
    <span>{ren_lbl}: {ren}</span>
  </div>
</header>
<table>
  <thead><tr><th>{col_path}</th><th>{col_left_size}</th><th>{col_status}</th><th>{col_right_size}</th></tr></thead>
  <tbody>{rows}</tbody>
</table>
</body>
</html>"#,
        html_lang = lbls.html_lang,
        html_dir = lbls.html_dir,
        heading = lbls.folder_heading,
        left_lbl = lbls.left,
        right_lbl = lbls.right,
        same_lbl = lbls.same,
        diff_lbl = lbls.diff_or_newer,
        lo_lbl = lbls.left_only,
        ro_lbl = lbls.right_only,
        ren_lbl = lbls.renamed_moved,
        col_path = lbls.col_path,
        col_left_size = lbls.col_left_size,
        col_status = lbls.col_status,
        col_right_size = lbls.col_right_size,
        title = html_esc(title),
        left = html_esc(&result.left_root),
        right = html_esc(&result.right_root),
        same = result.stats.same_files,
        diff = result.stats.diff_files
            + result.stats.left_newer_files
            + result.stats.right_newer_files,
        lo = result.stats.left_orphan_files,
        ro = result.stats.right_orphan_files,
        ren = result.stats.renamed_files,
        rows = rows,
    )
}

fn html_esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn csv_escape(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        let mut out = String::with_capacity(field.len() + 2);
        out.push('"');
        for ch in field.chars() {
            if ch == '"' {
                out.push('"');
            }
            out.push(ch);
        }
        out.push('"');
        out
    } else {
        field.to_string()
    }
}

/// Escapes a text field for CSV while neutralizing spreadsheet formula injection
/// (values starting with `=`, `+`, `-`, `@`, `\t`, `\r`, or `\n`, even after leading spaces).
fn csv_escape_safe(field: &str) -> String {
    let trimmed = field.trim_start_matches(' ');
    if trimmed.starts_with(['=', '+', '-', '@', '\t', '\r', '\n']) {
        let mut guarded = String::with_capacity(field.len() + 1);
        guarded.push('\'');
        guarded.push_str(field);
        csv_escape(&guarded)
    } else {
        csv_escape(field)
    }
}

fn format_csv_timestamp(ms: i64) -> String {
    if ms <= 0 {
        return String::new();
    }
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S UTC").to_string())
        .unwrap_or_default()
}

/// Exports a folder comparison result as UTF-8 RFC 4180 CSV with spreadsheet formula protection.
pub fn export_folder_diff_csv(result: &FolderCompareResult) -> String {
    let mut out = String::with_capacity(result.entries.len() * 96 + 96);
    out.push_str(
        "Relative Path,Type,Status,Left Size,Left Modified,Right Size,Right Modified,Detail\n",
    );
    for e in &result.entries {
        let entry_type = if e.is_dir {
            "dir"
        } else if e.is_archive {
            "archive"
        } else {
            "file"
        };
        let status = match e.status {
            FolderDiffStatus::Same => "same",
            FolderDiffStatus::Diff => "diff",
            FolderDiffStatus::LeftNewer => "leftNewer",
            FolderDiffStatus::RightNewer => "rightNewer",
            FolderDiffStatus::LeftOrphan => "leftOrphan",
            FolderDiffStatus::RightOrphan => "rightOrphan",
            FolderDiffStatus::Renamed => "renamed",
            FolderDiffStatus::Error => "error",
        };
        let left_size = e
            .left
            .as_ref()
            .filter(|m| !m.is_dir)
            .map(|m| m.size.to_string())
            .unwrap_or_default();
        let left_mod = e
            .left
            .as_ref()
            .filter(|m| !m.is_dir)
            .map(|m| format_csv_timestamp(m.modified_ms))
            .unwrap_or_default();
        let right_size = e
            .right
            .as_ref()
            .filter(|m| !m.is_dir)
            .map(|m| m.size.to_string())
            .unwrap_or_default();
        let right_mod = e
            .right
            .as_ref()
            .filter(|m| !m.is_dir)
            .map(|m| format_csv_timestamp(m.modified_ms))
            .unwrap_or_default();
        let detail = e.detail.as_deref().unwrap_or("");

        let _ = writeln!(
            out,
            "{},{},{},{},{},{},{},{}",
            csv_escape_safe(&e.rel_path),
            entry_type,
            status,
            left_size,
            csv_escape(&left_mod),
            right_size,
            csv_escape(&right_mod),
            csv_escape_safe(detail),
        );
    }
    out
}

const MAX_PATCH_SINGLE_FILE_BYTES: u64 = 2 * 1024 * 1024;

fn read_node_text_for_patch(meta: &SideFileMeta) -> Option<String> {
    if meta.is_dir || meta.size > MAX_PATCH_SINGLE_FILE_BYTES {
        return None;
    }
    let bytes = if meta.is_archive_entry {
        let (arch, inner) = cleardiff_core::split_archive_virtual_path(&meta.full_path)?;
        let arch_path = Path::new(arch);
        validate_path(arch_path).ok()?;
        let raw = read_archive_entry_bytes(arch_path, inner).ok()?;
        if raw.len() as u64 > MAX_PATCH_SINGLE_FILE_BYTES {
            return None;
        }
        raw
    } else {
        let p = Path::new(&meta.full_path);
        validate_path(p).ok()?;
        if cleardiff_core::document_format_of_path(p).is_some() {
            return None;
        }
        let sym = std::fs::symlink_metadata(p).ok()?;
        if crate::ops::is_symlink_or_reparse(&sym)
            || !sym.is_file()
            || sym.len() > MAX_PATCH_SINGLE_FILE_BYTES
        {
            return None;
        }
        let file = File::open(p).ok()?;
        let mut raw = Vec::with_capacity((sym.len() as usize).min(256 * 1024));
        file.take(MAX_PATCH_SINGLE_FILE_BYTES + 1)
            .read_to_end(&mut raw)
            .ok()?;
        if raw.len() as u64 > MAX_PATCH_SINGLE_FILE_BYTES {
            return None;
        }
        raw
    };
    if is_probably_binary(&bytes) {
        return None;
    }
    let (txt, _, _, _) = decode_bytes(&bytes, None);
    Some(txt)
}

/// Exports a combined multi-file unified diff (`.patch`) across differing text files
/// in a folder comparison result (capped at `max_files` text files and 2 MB per file).
pub fn export_folder_diff_patch(result: &FolderCompareResult, max_files: usize) -> String {
    let cap = max_files.clamp(1, 500);
    let candidates: Vec<&FolderEntryNode> = result
        .entries
        .iter()
        .filter(|e| !e.is_dir && e.status != FolderDiffStatus::Same)
        .take(cap)
        .collect();

    let chunks: Vec<String> = candidates
        .par_iter()
        .map(|e| {
            let mut chunk = String::new();
            let rel = &e.rel_path;
            let l_header = format!("a/{rel}");
            let r_header = format!("b/{rel}");
            match (&e.left, &e.right) {
                (Some(lm), Some(rm)) if !lm.is_dir && !rm.is_dir => {
                    match (read_node_text_for_patch(lm), read_node_text_for_patch(rm)) {
                        (Some(lt), Some(rt)) => {
                            let patch = cleardiff_diff::export_unified_patch(
                                &l_header, &r_header, &lt, &rt, 3,
                            );
                            if !patch.trim().is_empty() {
                                let _ = writeln!(chunk, "diff --git {l_header} {r_header}");
                                chunk.push_str(&patch);
                                if !patch.ends_with('\n') {
                                    chunk.push('\n');
                                }
                            }
                        }
                        _ => {
                            let _ =
                                writeln!(chunk, "Binary files {l_header} and {r_header} differ");
                        }
                    }
                }
                (Some(lm), None) if !lm.is_dir => {
                    if let Some(lt) = read_node_text_for_patch(lm) {
                        let patch = cleardiff_diff::export_unified_patch(
                            &l_header,
                            "/dev/null",
                            &lt,
                            "",
                            3,
                        );
                        if !patch.trim().is_empty() {
                            let _ = writeln!(chunk, "diff --git {l_header} {r_header}");
                            chunk.push_str(&patch);
                            if !patch.ends_with('\n') {
                                chunk.push('\n');
                            }
                        }
                    } else {
                        let _ = writeln!(chunk, "Only in left (binary): {rel}");
                    }
                }
                (None, Some(rm)) if !rm.is_dir => {
                    if let Some(rt) = read_node_text_for_patch(rm) {
                        let patch = cleardiff_diff::export_unified_patch(
                            "/dev/null",
                            &r_header,
                            "",
                            &rt,
                            3,
                        );
                        if !patch.trim().is_empty() {
                            let _ = writeln!(chunk, "diff --git {l_header} {r_header}");
                            chunk.push_str(&patch);
                            if !patch.ends_with('\n') {
                                chunk.push('\n');
                            }
                        }
                    } else {
                        let _ = writeln!(chunk, "Only in right (binary): {rel}");
                    }
                }
                _ => {}
            }
            chunk
        })
        .collect();

    let total_len: usize = chunks.iter().map(String::len).sum();
    let mut out = String::with_capacity(total_len.max(4096));
    for c in chunks {
        out.push_str(&c);
    }
    out
}

fn hash_path_sha256_hex_cancellable(
    path: &Path,
    cancel: Option<&AtomicBool>,
) -> CoreResult<String> {
    if is_cancelled(cancel) {
        return Err(CoreError::Cancelled);
    }
    let file = File::open(path)?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        if is_cancelled(cancel) {
            return Err(CoreError::Cancelled);
        }
        let n = read_chunk_full(&mut reader, &mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Ok(hex)
}

const EMPTY_SHA256_HEX: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

/// Finds identical files under `root` using a 3-stage pipeline:
/// (1) size grouping (0-byte files short-circuit without I/O),
/// (2) 8 KB head+tail partial-hash pre-filter for files > 8 KB, and
/// (3) full parallel streaming SHA-256 only on colliding buckets.
/// Returned groups are sorted by wasted bytes (`size * (paths.len() - 1)`) descending.
pub fn find_duplicate_files(root: &Path) -> CoreResult<Vec<DuplicateGroup>> {
    find_duplicate_files_cancellable(root, None)
}

pub fn find_duplicate_files_cancellable(
    root: &Path,
    cancel: Option<&AtomicBool>,
) -> CoreResult<Vec<DuplicateGroup>> {
    if is_cancelled(cancel) {
        return Err(CoreError::Cancelled);
    }
    validate_path(root)?;
    if !root.exists() {
        return Err(CoreError::NotFound(root.display().to_string()));
    }
    if !root.is_dir() {
        return Err(CoreError::InvalidInput(format!(
            "路径不是文件夹: {}",
            root.display()
        )));
    }

    let mut by_size: BTreeMap<u64, Vec<PathBuf>> = BTreeMap::new();
    let walker = WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|_| !is_cancelled(cancel));
    for entry in walker.flatten() {
        if is_cancelled(cancel) {
            return Err(CoreError::Cancelled);
        }
        if !entry.file_type().is_file() {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        by_size
            .entry(meta.len())
            .or_default()
            .push(entry.into_path());
    }
    if is_cancelled(cancel) {
        return Err(CoreError::Cancelled);
    }

    let mut by_hash: BTreeMap<(u64, String), Vec<String>> = BTreeMap::new();
    let mut small_candidates: Vec<(u64, PathBuf)> = Vec::new();
    let mut large_candidates: Vec<(u64, PathBuf)> = Vec::new();

    for (size, paths) in by_size {
        if paths.len() < 2 {
            continue;
        }
        if size == 0 {
            by_hash.insert(
                (0, EMPTY_SHA256_HEX.to_string()),
                paths.into_iter().map(|p| clean_display_path(&p)).collect(),
            );
        } else if size > 8192 {
            for p in paths {
                large_candidates.push((size, p));
            }
        } else {
            for p in paths {
                small_candidates.push((size, p));
            }
        }
    }

    // Stage 2: fast 8KB head+tail partial hash for large files (> 8KB)
    let large_partial: Vec<((u64, [u8; 32]), PathBuf)> = large_candidates
        .into_par_iter()
        .filter_map(|(size, path)| {
            if is_cancelled(cancel) {
                return None;
            }
            partial_hash_path(&path, size)
                .ok()
                .map(|h| ((size, h), path))
        })
        .collect();
    if is_cancelled(cancel) {
        return Err(CoreError::Cancelled);
    }
    let mut partial_buckets: BTreeMap<(u64, [u8; 32]), Vec<PathBuf>> = BTreeMap::new();
    for (k, p) in large_partial {
        partial_buckets.entry(k).or_default().push(p);
    }
    for ((size, _), paths) in partial_buckets {
        if paths.len() >= 2 {
            for p in paths {
                small_candidates.push((size, p));
            }
        }
    }

    // Stage 3: full SHA-256 only on colliding survivors
    let hashed: Vec<((u64, String), String)> = small_candidates
        .into_par_iter()
        .filter_map(|(size, path)| {
            if is_cancelled(cancel) {
                return None;
            }
            hash_path_sha256_hex_cancellable(&path, cancel)
                .ok()
                .map(|sha256| ((size, sha256), clean_display_path(&path)))
        })
        .collect();
    if is_cancelled(cancel) {
        return Err(CoreError::Cancelled);
    }

    for (key, display_path) in hashed {
        by_hash.entry(key).or_default().push(display_path);
    }

    let mut groups: Vec<DuplicateGroup> = by_hash
        .into_iter()
        .filter_map(|((size, sha256), mut paths)| {
            if paths.len() < 2 {
                return None;
            }
            paths.sort();
            Some(DuplicateGroup {
                sha256,
                size,
                paths,
            })
        })
        .collect();

    groups.sort_by_key(|g| {
        let wasted = g
            .size
            .saturating_mul(g.paths.len().saturating_sub(1) as u64);
        Reverse((wasted, g.size))
    });

    Ok(groups)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cleardiff_core::sha256_hex;

    #[test]
    fn export_folder_diff_csv_formats_headers_escapes_and_neutralizes_formulas() {
        let result = FolderCompareResult {
            left_root: "/left".into(),
            right_root: "/right".into(),
            left_is_archive: false,
            right_is_archive: false,
            entries: vec![
                FolderEntryNode {
                    rel_path: "docs".into(),
                    name: "docs".into(),
                    parent_rel: String::new(),
                    depth: 0,
                    is_dir: true,
                    is_archive: false,
                    status: FolderDiffStatus::Diff,
                    left: Some(SideFileMeta {
                        full_path: "/left/docs".into(),
                        size: 0,
                        modified_ms: 0,
                        is_dir: true,
                        is_archive_entry: false,
                        crc32: None,
                        ..Default::default()
                    }),
                    right: Some(SideFileMeta {
                        full_path: "/right/docs".into(),
                        size: 0,
                        modified_ms: 0,
                        is_dir: true,
                        is_archive_entry: false,
                        crc32: None,
                        ..Default::default()
                    }),
                    detail: None,
                    paired_rel_path: None,
                    content_diff: true,
                    diff_child_count: 1,
                    metadata_diff_note: None,
                },
                FolderEntryNode {
                    rel_path: "docs/report, \"v1\".txt".into(),
                    name: "report, \"v1\".txt".into(),
                    parent_rel: "docs".into(),
                    depth: 1,
                    is_dir: false,
                    is_archive: false,
                    status: FolderDiffStatus::LeftNewer,
                    left: Some(SideFileMeta {
                        full_path: "/left/docs/report, \"v1\".txt".into(),
                        size: 512,
                        modified_ms: 1_700_000_000_000,
                        is_dir: false,
                        is_archive_entry: false,
                        crc32: None,
                        ..Default::default()
                    }),
                    right: Some(SideFileMeta {
                        full_path: "/right/docs/report, \"v1\".txt".into(),
                        size: 256,
                        modified_ms: 1_699_000_000_000,
                        is_dir: false,
                        is_archive_entry: false,
                        crc32: None,
                        ..Default::default()
                    }),
                    detail: Some("大小, \"不同\"".into()),
                    paired_rel_path: None,
                    content_diff: true,
                    diff_child_count: 0,
                    metadata_diff_note: None,
                },
                FolderEntryNode {
                    rel_path: "=CMD()|evil.txt".into(),
                    name: "=CMD()|evil.txt".into(),
                    parent_rel: String::new(),
                    depth: 0,
                    is_dir: false,
                    is_archive: false,
                    status: FolderDiffStatus::RightOrphan,
                    left: None,
                    right: Some(SideFileMeta {
                        full_path: "/right/=CMD()|evil.txt".into(),
                        size: 1024,
                        modified_ms: 0,
                        is_dir: false,
                        is_archive_entry: false,
                        crc32: None,
                        ..Default::default()
                    }),
                    detail: Some("+SUM(A1:A2)".into()),
                    paired_rel_path: None,
                    content_diff: false,
                    diff_child_count: 0,
                    metadata_diff_note: None,
                },
            ],
            stats: FolderCompareStats::default(),
        };

        let csv = export_folder_diff_csv(&result);
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines.len(), 4);
        assert_eq!(
            lines[0],
            "Relative Path,Type,Status,Left Size,Left Modified,Right Size,Right Modified,Detail"
        );
        assert_eq!(lines[1], "docs,dir,diff,,,,,");
        assert_eq!(
            lines[2],
            "\"docs/report, \"\"v1\"\".txt\",file,leftNewer,512,2023-11-14 22:13:20 UTC,256,2023-11-03 08:26:40 UTC,\"大小, \"\"不同\"\"\""
        );
        assert_eq!(
            lines[3],
            "'=CMD()|evil.txt,file,rightOrphan,,,1024,,'+SUM(A1:A2)"
        );
    }

    #[test]
    fn tree_sort_is_strictly_transitive_for_case_colliding_siblings() {
        let items = vec![
            ("Docs", true),
            ("docs", true),
            ("Docs/a.txt", false),
            ("docs/b.txt", false),
            ("alpha.txt", false),
        ];
        // Verify transitivity and antisymmetry over all triples
        for &(a, ad) in &items {
            for &(b, bd) in &items {
                let ab = compare_tree_paths(a, ad, b, bd);
                let ba = compare_tree_paths(b, bd, a, ad);
                assert_eq!(ab, ba.reverse(), "antisymmetry failed for {a} vs {b}");
                for &(c, cd) in &items {
                    let bc = compare_tree_paths(b, bd, c, cd);
                    let ac = compare_tree_paths(a, ad, c, cd);
                    if ab == Ordering::Less && bc == Ordering::Less {
                        assert_eq!(ac, Ordering::Less, "transitivity failed: {a} < {b} < {c}");
                    }
                }
            }
        }
    }

    #[test]
    fn detects_renamed_and_moved_files_when_enabled() {
        let tmp = std::env::temp_dir().join(format!("cleardiff_rename_det_{}", std::process::id()));
        let left = tmp.join("left");
        let right = tmp.join("right");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(left.join("old_dir")).unwrap();
        std::fs::create_dir_all(right.join("new_dir")).unwrap();

        // Moved across dirs with same name
        std::fs::write(left.join("old_dir/move_me.txt"), b"moved payload 12345").unwrap();
        std::fs::write(right.join("new_dir/move_me.txt"), b"moved payload 12345").unwrap();
        // Renamed in root
        std::fs::write(left.join("before.rs"), b"fn renamed() -> i32 { 42 }").unwrap();
        std::fs::write(right.join("after.rs"), b"fn renamed() -> i32 { 42 }").unwrap();
        // Same size, DIFFERENT content -> must stay orphans
        std::fs::write(left.join("diff_a.txt"), b"AAAA").unwrap();
        std::fs::write(right.join("diff_b.txt"), b"BBBB").unwrap();
        // 0-byte with different names -> must NOT falsely pair
        std::fs::write(left.join("empty_l.txt"), b"").unwrap();
        std::fs::write(right.join("empty_r.txt"), b"").unwrap();
        // Unchanged common file
        std::fs::write(left.join("common.txt"), b"same").unwrap();
        std::fs::write(right.join("common.txt"), b"same").unwrap();

        // Off by default
        let opts_off = FolderCompareOptions {
            criteria: CompareCriteria::Binary,
            detect_renames: false,
            ..Default::default()
        };
        let res_off = compare_folders(&left, &right, &opts_off).unwrap();
        assert_eq!(res_off.stats.renamed_files, 0);
        assert_eq!(res_off.stats.left_orphan_files, 4);
        assert_eq!(res_off.stats.right_orphan_files, 4);

        // Enabled
        let opts_on = FolderCompareOptions {
            criteria: CompareCriteria::Binary,
            detect_renames: true,
            ..Default::default()
        };
        let res_on = compare_folders(&left, &right, &opts_on).unwrap();
        assert_eq!(res_on.stats.renamed_files, 2);
        assert_eq!(res_on.stats.same_files, 1);
        assert_eq!(res_on.stats.left_orphan_files, 2); // diff_a.txt + empty_l.txt
        assert_eq!(res_on.stats.right_orphan_files, 2); // diff_b.txt + empty_r.txt

        let moved_l = res_on
            .entries
            .iter()
            .find(|e| e.rel_path == "old_dir/move_me.txt")
            .unwrap();
        assert_eq!(moved_l.status, FolderDiffStatus::Renamed);
        assert_eq!(
            moved_l.paired_rel_path.as_deref(),
            Some("new_dir/move_me.txt")
        );

        let moved_r = res_on
            .entries
            .iter()
            .find(|e| e.rel_path == "new_dir/move_me.txt")
            .unwrap();
        assert_eq!(moved_r.status, FolderDiffStatus::Renamed);
        assert_eq!(
            moved_r.paired_rel_path.as_deref(),
            Some("old_dir/move_me.txt")
        );

        let renamed_l = res_on
            .entries
            .iter()
            .find(|e| e.rel_path == "before.rs")
            .unwrap();
        assert_eq!(renamed_l.status, FolderDiffStatus::Renamed);
        assert_eq!(renamed_l.paired_rel_path.as_deref(), Some("after.rs"));

        let diff_a = res_on
            .entries
            .iter()
            .find(|e| e.rel_path == "diff_a.txt")
            .unwrap();
        assert_eq!(diff_a.status, FolderDiffStatus::LeftOrphan);

        let html_zh = export_folder_diff_html_localized("Renames", &res_on, "zh-CN");
        assert!(html_zh.contains("重命名/移动"));
        let html_tw = export_folder_diff_html_localized("Renames", &res_on, "zh-TW");
        assert!(html_tw.contains("重新命名/移動"));
        let html_en = export_folder_diff_html_localized("Renames", &res_on, "en-US");
        assert!(html_en.contains("Renamed / Moved"));
        let html_ar = export_folder_diff_html_localized("Renames", &res_on, "ar-SA");
        assert!(html_ar.contains("dir=\"rtl\""));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn rules_based_respects_ignore_line_endings_and_type_collisions_keep_diff() {
        let tmp = std::env::temp_dir().join(format!("cleardiff_rules_eol_{}", std::process::id()));
        let left = tmp.join("left");
        let right = tmp.join("right");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&left).unwrap();
        std::fs::create_dir_all(right.join("collision")).unwrap();

        std::fs::write(left.join("eol.txt"), b"line1\r\nline2\r\n").unwrap();
        std::fs::write(right.join("eol.txt"), b"line1\nline2\n").unwrap();
        std::fs::write(left.join("collision"), b"i am a file").unwrap();
        std::fs::write(right.join("collision/child.txt"), b"inside dir").unwrap();

        let mut opts_ignore = FolderCompareOptions {
            criteria: CompareCriteria::RulesBased,
            ..Default::default()
        };
        opts_ignore.text_rules.ignore_line_endings = true;
        let cmp_ign = compare_folders(&left, &right, &opts_ignore).unwrap();
        let eol_ign = cmp_ign
            .entries
            .iter()
            .find(|e| e.rel_path == "eol.txt")
            .unwrap();
        assert_eq!(eol_ign.status, FolderDiffStatus::Same);

        // Collision row must retain Diff (not be clobbered by child RightOrphan status)
        let col = cmp_ign
            .entries
            .iter()
            .find(|e| e.rel_path == "collision")
            .unwrap();
        assert_eq!(col.status, FolderDiffStatus::Diff);
        assert!(cmp_ign.stats.diff_files >= 1);

        let mut opts_strict = opts_ignore.clone();
        opts_strict.text_rules.ignore_line_endings = false;
        let cmp_strict = compare_folders(&left, &right, &opts_strict).unwrap();
        let eol_strict = cmp_strict
            .entries
            .iter()
            .find(|e| e.rel_path == "eol.txt")
            .unwrap();
        assert_ne!(eol_strict.status, FolderDiffStatus::Same);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn find_duplicate_files_groups_and_sorts_by_wasted_bytes_desc() {
        let tmp = std::env::temp_dir().join(format!("cleardiff_dups_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("sub/deep")).unwrap();

        let big_data = vec![b'A'; 100]; // 2 copies -> 100 wasted bytes
        let med_data = vec![b'B'; 60]; // 3 copies -> 120 wasted bytes
        let other_60 = vec![b'C'; 60]; // same size as med_data, different content

        std::fs::write(tmp.join("big1.bin"), &big_data).unwrap();
        std::fs::write(tmp.join("sub/big2.bin"), &big_data).unwrap();

        std::fs::write(tmp.join("med1.txt"), &med_data).unwrap();
        std::fs::write(tmp.join("sub/med2.txt"), &med_data).unwrap();
        std::fs::write(tmp.join("sub/deep/med3.txt"), &med_data).unwrap();

        std::fs::write(tmp.join("same_size_diff.txt"), &other_60).unwrap();
        std::fs::write(tmp.join("unique.txt"), b"only me").unwrap();

        let groups = find_duplicate_files(&tmp).unwrap();
        assert_eq!(groups.len(), 2);

        // Group 0: 3x 60B => 120 wasted bytes
        assert_eq!(groups[0].size, 60);
        assert_eq!(groups[0].paths.len(), 3);
        assert_eq!(groups[0].sha256, sha256_hex(&med_data));

        // Group 1: 2x 100B => 100 wasted bytes
        assert_eq!(groups[1].size, 100);
        assert_eq!(groups[1].paths.len(), 2);
        assert_eq!(groups[1].sha256, sha256_hex(&big_data));

        // Verify non-duplicates are absent
        for g in &groups {
            for p in &g.paths {
                assert!(!p.ends_with("same_size_diff.txt"));
                assert!(!p.ends_with("unique.txt"));
            }
        }

        // Validation checks
        assert!(find_duplicate_files(&tmp.join("nonexistent_dir")).is_err());
        assert!(find_duplicate_files(&tmp.join("unique.txt")).is_err());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn default_compare_flags_same_size_content_diff_and_bubbles_parent_counts() {
        let tmp =
            std::env::temp_dir().join(format!("cleardiff_content_diff_{}", std::process::id()));
        let left = tmp.join("left");
        let right = tmp.join("right");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(left.join("plugins")).unwrap();
        std::fs::create_dir_all(right.join("plugins")).unwrap();

        // Identical files
        std::fs::write(left.join("same.json"), b"{\"ok\":true}").unwrap();
        std::fs::write(right.join("same.json"), b"{\"ok\":true}").unwrap();
        // Same-size 1-byte content edit inside nested folder!
        std::fs::write(left.join("plugins/config.json"), b"{\"mode\":\"A\"}").unwrap();
        std::fs::write(right.join("plugins/config.json"), b"{\"mode\":\"B\"}").unwrap();
        // Different-size edit at root
        std::fs::write(left.join("identity.json"), b"{\"name\":\"alice-new\"}").unwrap();
        std::fs::write(right.join("identity.json"), b"{\"name\":\"alice\"}").unwrap();

        let res = compare_folders(&left, &right, &FolderCompareOptions::default()).unwrap();
        assert_eq!(res.stats.same_files, 1);
        assert_eq!(res.stats.content_diff_files, 2);

        let cfg = res
            .entries
            .iter()
            .find(|e| e.rel_path == "plugins/config.json")
            .unwrap();
        assert!(cfg.content_diff);
        assert_ne!(cfg.status, FolderDiffStatus::Same);

        let dir = res
            .entries
            .iter()
            .find(|e| e.rel_path == "plugins")
            .unwrap();
        assert!(dir.content_diff);
        assert_eq!(dir.diff_child_count, 1);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn rules_based_compares_documents_by_extracted_body_text() {
        use std::io::Write as _;

        let make_docx = |doc_xml: &str, core_xml: &str| -> Vec<u8> {
            let mut cur = std::io::Cursor::new(Vec::new());
            {
                let mut w = zip::ZipWriter::new(&mut cur);
                let opts = zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated);
                w.start_file("word/document.xml", opts).unwrap();
                w.write_all(doc_xml.as_bytes()).unwrap();
                w.start_file("docProps/core.xml", opts).unwrap();
                w.write_all(core_xml.as_bytes()).unwrap();
                w.finish().unwrap();
            }
            cur.into_inner()
        };

        let tmp = std::env::temp_dir().join(format!(
            "cleardiff_rules_doc_compare_{}",
            std::process::id()
        ));
        let left = tmp.join("left");
        let right = tmp.join("right");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&left).unwrap();
        std::fs::create_dir_all(&right).unwrap();

        // RTF with different metadata/author but identical body text -> Same
        std::fs::write(
            left.join("memo.rtf"),
            br#"{\rtf1\ansi{\info{\author Alice}} Contract body\par Section 1}"#,
        )
        .unwrap();
        std::fs::write(
            right.join("memo.rtf"),
            br#"{\rtf1\ansi{\info{\author Bob}{\title Rev 2}} Contract body\par Section 1}"#,
        )
        .unwrap();

        // RTF with differing body text -> Diff / LeftNewer / RightNewer
        std::fs::write(
            left.join("changed.rtf"),
            br#"{\rtf1\ansi Line A\par Version 1}"#,
        )
        .unwrap();
        std::fs::write(
            right.join("changed.rtf"),
            br#"{\rtf1\ansi Line A\par Version 2}"#,
        )
        .unwrap();

        // DOCX with different binary container & core metadata (plus deleted revision) -> Same
        let docx_l = make_docx(
            r#"<w:document><w:body><w:p><w:r><w:t>Agreement Text</w:t></w:r></w:p></w:body></w:document>"#,
            r#"<cp:coreProperties><dc:creator>Alice</dc:creator></cp:coreProperties>"#,
        );
        let docx_r = make_docx(
            r#"<w:document><w:body><w:p><w:r><w:t>Agreement Text</w:t></w:r><w:del><w:r><w:delText>Old</w:delText></w:r></w:del></w:p></w:body></w:document>"#,
            r#"<cp:coreProperties><dc:creator>Bob</dc:creator></cp:coreProperties>"#,
        );
        assert_ne!(docx_l, docx_r);
        std::fs::write(left.join("agreement.docx"), &docx_l).unwrap();
        std::fs::write(right.join("agreement.docx"), &docx_r).unwrap();

        // Unextractable / scanned PDF falls back cleanly to binary diff
        std::fs::write(left.join("scan.pdf"), b"%PDF-1.4\nnot-real-a\x00\x01").unwrap();
        std::fs::write(right.join("scan.pdf"), b"%PDF-1.4\nnot-real-b\x00\x02").unwrap();

        let opts = FolderCompareOptions {
            criteria: CompareCriteria::RulesBased,
            ..Default::default()
        };
        let res = compare_folders(&left, &right, &opts).unwrap();

        let memo = res
            .entries
            .iter()
            .find(|e| e.rel_path == "memo.rtf")
            .unwrap();
        assert_eq!(memo.status, FolderDiffStatus::Same);
        assert!(!memo.content_diff);
        assert_eq!(memo.detail.as_deref(), Some("文档正文按规则一致"));

        let docx = res
            .entries
            .iter()
            .find(|e| e.rel_path == "agreement.docx")
            .unwrap();
        assert_eq!(docx.status, FolderDiffStatus::Same);
        assert!(!docx.content_diff);
        assert_eq!(docx.detail.as_deref(), Some("文档正文按规则一致"));

        let changed = res
            .entries
            .iter()
            .find(|e| e.rel_path == "changed.rtf")
            .unwrap();
        assert!(matches!(
            changed.status,
            FolderDiffStatus::Diff | FolderDiffStatus::LeftNewer | FolderDiffStatus::RightNewer
        ));
        assert!(changed.content_diff);
        assert!(
            changed
                .detail
                .as_deref()
                .is_some_and(|d| d.contains("处文档正文差异")),
            "detail={:?}",
            changed.detail
        );

        let scan = res
            .entries
            .iter()
            .find(|e| e.rel_path == "scan.pdf")
            .unwrap();
        assert!(matches!(
            scan.status,
            FolderDiffStatus::Diff | FolderDiffStatus::LeftNewer | FolderDiffStatus::RightNewer
        ));
        assert!(scan.content_diff);
        assert_eq!(scan.detail.as_deref(), Some("二进制不同"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn size_filter_and_multi_file_patch_export_work() {
        let tmp = std::env::temp_dir().join(format!("cleardiff_fs_filter_patch_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let l = tmp.join("l");
        let r = tmp.join("r");
        std::fs::create_dir_all(&l).unwrap();
        std::fs::create_dir_all(&r).unwrap();
        std::fs::write(l.join("tiny.txt"), "hi\n").unwrap();
        std::fs::write(r.join("tiny.txt"), "HI\n").unwrap();
        std::fs::write(l.join("big.txt"), "a".repeat(200) + "\nold\n").unwrap();
        std::fs::write(r.join("big.txt"), "a".repeat(200) + "\nnew\n").unwrap();

        let filtered = compare_folders(
            &l,
            &r,
            &FolderCompareOptions {
                min_size_bytes: Some(100),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(filtered.entries.len(), 1);
        assert_eq!(filtered.entries[0].rel_path, "big.txt");

        let patch = export_folder_diff_patch(&filtered, 50);
        assert!(patch.contains("diff --git a/big.txt b/big.txt"), "{patch}");
        assert!(patch.contains("-old") && patch.contains("+new"), "{patch}");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn posix_permission_comparison_flags_mode_and_executable_differences() {
        let m_exec = SideFileMeta {
            full_path: "/l/run.sh".into(),
            size: 12,
            modified_ms: 0,
            is_dir: false,
            is_archive_entry: false,
            crc32: None,
            is_executable: Some(true),
            posix_mode: Some(0o755),
            symlink_target: None,
        };
        let m_plain = SideFileMeta {
            full_path: "/r/run.sh".into(),
            size: 12,
            modified_ms: 0,
            is_dir: false,
            is_archive_entry: false,
            crc32: None,
            is_executable: Some(false),
            posix_mode: Some(0o644),
            symlink_target: None,
        };
        let note = compare_posix_permissions(&m_exec, &m_plain).unwrap();
        assert!(note.contains("0755") && note.contains("0644"), "{note}");
        assert!(compare_posix_permissions(&m_exec, &m_exec).is_none());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let tmp = std::env::temp_dir()
                .join(format!("cleardiff_posix_perm_{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&tmp);
            let l = tmp.join("l");
            let r = tmp.join("r");
            std::fs::create_dir_all(&l).unwrap();
            std::fs::create_dir_all(&r).unwrap();
            std::fs::write(l.join("run.sh"), "#!/bin/sh\necho hi\n").unwrap();
            std::fs::write(r.join("run.sh"), "#!/bin/sh\necho hi\n").unwrap();
            std::fs::set_permissions(l.join("run.sh"), std::fs::Permissions::from_mode(0o755))
                .unwrap();
            std::fs::set_permissions(r.join("run.sh"), std::fs::Permissions::from_mode(0o644))
                .unwrap();

            let cmp_off = compare_folders(&l, &r, &FolderCompareOptions::default()).unwrap();
            assert_eq!(cmp_off.entries[0].status, FolderDiffStatus::Same);
            assert_eq!(
                cmp_off.entries[0].left.as_ref().unwrap().is_executable,
                Some(true)
            );
            assert_eq!(
                cmp_off.entries[0].right.as_ref().unwrap().is_executable,
                Some(false)
            );

            let cmp_on = compare_folders(
                &l,
                &r,
                &FolderCompareOptions {
                    compare_permissions: true,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(cmp_on.entries[0].status, FolderDiffStatus::Diff);
            assert!(cmp_on.entries[0].metadata_diff_note.is_some());
            let _ = std::fs::remove_dir_all(&tmp);
        }
    }

    #[cfg(unix)]
    #[test]
    fn compare_symlinks_detects_target_differences_without_looping() {
        use std::os::unix::fs::symlink;
        let tmp =
            std::env::temp_dir().join(format!("cleardiff_symlink_cmp_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let l = tmp.join("l");
        let r = tmp.join("r");
        std::fs::create_dir_all(&l).unwrap();
        std::fs::create_dir_all(&r).unwrap();

        symlink("target_a.txt", l.join("same_link")).unwrap();
        symlink("target_a.txt", r.join("same_link")).unwrap();
        symlink("target_v1.txt", l.join("diff_link")).unwrap();
        symlink("target_v2.txt", r.join("diff_link")).unwrap();
        // Self-referencing directory symlink must never cause infinite recursion
        symlink(".", l.join("self_loop")).unwrap();
        symlink(".", r.join("self_loop")).unwrap();

        let cmp = compare_folders(
            &l,
            &r,
            &FolderCompareOptions {
                compare_symlinks: true,
                ..Default::default()
            },
        )
        .unwrap();

        let same = cmp
            .entries
            .iter()
            .find(|e| e.rel_path == "same_link")
            .unwrap();
        assert_eq!(same.status, FolderDiffStatus::Same);
        assert_eq!(
            same.left.as_ref().unwrap().symlink_target.as_deref(),
            Some("target_a.txt")
        );

        let diff = cmp
            .entries
            .iter()
            .find(|e| e.rel_path == "diff_link")
            .unwrap();
        assert_eq!(diff.status, FolderDiffStatus::Diff);
        assert!(diff
            .metadata_diff_note
            .as_deref()
            .is_some_and(|n| n.contains("target_v1.txt") && n.contains("target_v2.txt")));

        let loop_node = cmp
            .entries
            .iter()
            .find(|e| e.rel_path == "self_loop")
            .unwrap();
        assert_eq!(loop_node.status, FolderDiffStatus::Same);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
