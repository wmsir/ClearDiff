use std::cmp::{Ordering, Reverse};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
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
use unicode_normalization::UnicodeNormalization;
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

/// Wildcard glob rewrite rule aligning left paths/names to right paths/names
/// (for example `*.gif` -> `*.png` or `v1_*` -> `v2_*`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlignmentOverrideRule {
    pub left_pattern: String,
    pub right_pattern: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

/// Explicit user-pinned file pairing created via "Align With...".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManualAlignmentPair {
    pub left_rel: String,
    pub right_rel: String,
}

/// Controls how archive containers and structured office documents are treated during folder compare.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ArchiveCompareMode {
    /// Treat archive files (`.zip`, `.jar`, `.apk`, `.rar`, etc.) as expandable virtual folders.
    #[default]
    Expand,
    /// Treat archive containers and office documents strictly as single opaque binary files.
    Binary,
    /// Treat supported office/PDF documents by their extracted body text even under binary criteria.
    DocumentText,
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
    /// Compare file extended attributes (`xattr` on Unix/macOS) and NTFS Alternate Data Streams (`ADS` on Windows).
    #[serde(default)]
    pub compare_extended_attrs: bool,
    /// Compare symbolic links by their raw link targets without dereferencing unsafe loops.
    #[serde(default)]
    pub compare_symlinks: bool,
    /// Optional password for decrypting password-protected ZIP / 7z / RAR archives during comparison.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_password: Option<String>,
    /// Wildcard glob rewrite rules normalizing left match keys to align with right keys.
    #[serde(default)]
    pub alignment_overrides: Vec<AlignmentOverrideRule>,
    /// Explicit user-pinned "Align With..." forced file pairings.
    #[serde(default)]
    pub manual_alignments: Vec<ManualAlignmentPair>,
    /// Normalize comparison keys using Unicode NFC so macOS NFD and Windows/Linux NFC filenames align cleanly.
    #[serde(default = "default_true")]
    pub normalize_unicode_filenames: bool,
    /// Flatten all subdirectories and align strictly by normalized basename (disambiguating duplicates).
    #[serde(default)]
    pub ignore_folder_structure: bool,
    /// Optional content keyword that text files (<= 4 MiB) must contain to be included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_include_keyword: Option<String>,
    /// Optional content keyword that excludes matching text files (<= 4 MiB).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_exclude_keyword: Option<String>,
    /// Whether content keyword filtering is case-sensitive (default `false`).
    #[serde(default)]
    pub content_keyword_case_sensitive: bool,
    /// Controls whether archives/documents are expanded, compared as binary blobs, or compared as extracted text.
    #[serde(default)]
    pub archive_compare_mode: ArchiveCompareMode,
    /// Relative paths manually ignored in the current folder session (downgraded so Next Diff skips them).
    #[serde(default)]
    pub ignored_rel_paths: Vec<String>,
    /// Ignore an exact ±1 hour (3600s, within `timestamp_tolerance_secs`) difference caused by DST shifts.
    #[serde(default)]
    pub ignore_dst_one_hour: bool,
    /// Hour offset (`-24..=24`) added to left timestamps before comparing with right timestamps
    /// (useful for cross-timezone NAS/FTP or Windows/Linux mounts).
    #[serde(default)]
    pub timezone_offset_hours: i32,
    /// Compare Windows RHSA (`ReadOnly | Hidden | System | Archive`, mask `0x27`) file attributes.
    #[serde(default)]
    pub compare_win_attributes: bool,
    /// Respect root and nested `.gitignore` rules during folder traversal, pruning ignored directories early.
    #[serde(default)]
    pub respect_gitignore: bool,
}

fn default_ts_tol() -> i64 {
    2
}

fn default_true() -> bool {
    true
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
            compare_extended_attrs: false,
            compare_symlinks: false,
            archive_password: None,
            alignment_overrides: Vec::new(),
            manual_alignments: Vec::new(),
            normalize_unicode_filenames: true,
            ignore_folder_structure: false,
            content_include_keyword: None,
            content_exclude_keyword: None,
            content_keyword_case_sensitive: false,
            archive_compare_mode: ArchiveCompareMode::Expand,
            ignored_rel_paths: Vec::new(),
            ignore_dst_one_hour: false,
            timezone_offset_hours: 0,
            compare_win_attributes: false,
            respect_gitignore: false,
        }
    }
}

/// Windows file attribute bit for Read-Only (`FILE_ATTRIBUTE_READONLY`).
pub const WIN_ATTR_READONLY: u32 = 0x01;
/// Windows file attribute bit for Hidden (`FILE_ATTRIBUTE_HIDDEN`).
pub const WIN_ATTR_HIDDEN: u32 = 0x02;
/// Windows file attribute bit for System (`FILE_ATTRIBUTE_SYSTEM`).
pub const WIN_ATTR_SYSTEM: u32 = 0x04;
/// Windows file attribute bit for Archive (`FILE_ATTRIBUTE_ARCHIVE`).
pub const WIN_ATTR_ARCHIVE: u32 = 0x20;
/// Bitmask covering Windows RHSA (`ReadOnly | Hidden | System | Archive = 0x27`) attributes.
pub const WIN_ATTR_RHSA_MASK: u32 =
    WIN_ATTR_READONLY | WIN_ATTR_HIDDEN | WIN_ATTR_SYSTEM | WIN_ATTR_ARCHIVE;

/// Formats a Windows RHSA attribute bitmask (`0x01`=R, `0x02`=H, `0x04`=S, `0x20`=A) into a
/// compact display string such as `"RHSA"`, `"RA"`, or `""` when none of the four bits are set.
pub fn format_win_attributes(mask: u32) -> String {
    let mut out = String::with_capacity(4);
    if (mask & WIN_ATTR_READONLY) != 0 {
        out.push('R');
    }
    if (mask & WIN_ATTR_HIDDEN) != 0 {
        out.push('H');
    }
    if (mask & WIN_ATTR_SYSTEM) != 0 {
        out.push('S');
    }
    if (mask & WIN_ATTR_ARCHIVE) != 0 {
        out.push('A');
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FolderDiffStatus {
    #[default]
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
    /// Masked Windows RHSA (`0x27`) file attributes on Windows; `None` on non-Windows or archives.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub win_attributes: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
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
    /// When the right side was aligned from a different relative path (via manual alignment,
    /// alignment override, NFC/NFD normalization, or flattened structure), records its actual path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aligned_right_rel_path: Option<String>,
    /// True when this row was explicitly paired via user "Align With..." manual alignment.
    #[serde(default)]
    pub manually_aligned: bool,
    /// True when this row was manually ignored in the current folder session.
    #[serde(default)]
    pub manually_ignored: bool,
    /// When `ignore_folder_structure` encounters multiple files sharing the same basename,
    /// records the shared normalized basename group while `name` carries the `[parent_dir]` suffix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duplicate_name_group: Option<String>,
    /// True when `compare_extended_attrs` is enabled and local file extended attributes / ADS differ.
    #[serde(default)]
    pub extended_attr_diff: bool,
    /// Sorted list of extended attribute / NTFS ADS names detected on the left local file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_extended_attrs: Vec<String>,
    /// Sorted list of extended attribute / NTFS ADS names detected on the right local file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub right_extended_attrs: Vec<String>,
    /// True when `compare_win_attributes` is enabled and both sides have differing Windows RHSA bits.
    #[serde(default)]
    pub win_attr_diff: bool,
}

/// Convenient alias for callers referencing `FolderEntry`.
pub type FolderEntry = FolderEntryNode;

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

#[cfg(windows)]
fn extract_win_attributes(meta: Option<&std::fs::Metadata>) -> Option<u32> {
    use std::os::windows::fs::MetadataExt;
    meta.map(|m| m.file_attributes() & WIN_ATTR_RHSA_MASK)
}

#[cfg(not(windows))]
fn extract_win_attributes(_meta: Option<&std::fs::Metadata>) -> Option<u32> {
    None
}

fn compare_win_attributes_meta(l: &SideFileMeta, r: &SideFileMeta) -> Option<String> {
    match (l.win_attributes, r.win_attributes) {
        (Some(la), Some(ra)) if (la & WIN_ATTR_RHSA_MASK) != (ra & WIN_ATTR_RHSA_MASK) => {
            let ls = format_win_attributes(la);
            let rs = format_win_attributes(ra);
            let l_disp = if ls.is_empty() { "-" } else { ls.as_str() };
            let r_disp = if rs.is_empty() { "-" } else { rs.as_str() };
            Some(format!(
                "文件属性不同 ({l_disp} ≠ {r_disp}) / File attributes differ ({l_disp} vs {r_disp})"
            ))
        }
        _ => None,
    }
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

    let mut gitignore = opts
        .respect_gitignore
        .then(|| crate::gitignore::GitIgnoreMatcher::from_root(root));

    let it = walker.into_iter().filter_entry(move |entry| {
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
        if let Some(ref mut gi) = gitignore {
            let is_dir = entry.file_type().is_dir();
            if gi.is_ignored_direct(&rel_str, is_dir) {
                return false;
            }
            if is_dir {
                gi.load_dir_gitignore(&rel_str, entry.path());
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
            let win_attributes = extract_win_attributes(sym_meta.as_ref());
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
                        win_attributes,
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
                        let win_attributes = extract_win_attributes(Some(m));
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
                                    win_attributes,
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
        let win_attributes = extract_win_attributes(meta.as_ref());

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
                    win_attributes,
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

fn doc_name_of_item(item: &ScannedItem) -> &str {
    if !item.rel_path.is_empty() {
        item.rel_path.as_str()
    } else {
        cleardiff_core::split_archive_virtual_path(&item.meta.full_path)
            .map(|(_, inner)| inner)
            .unwrap_or(item.meta.full_path.as_str())
    }
}

fn compare_documents_extracted_cancellable(
    left: &ScannedItem,
    right: &ScannedItem,
    opts: &FolderCompareOptions,
    newer_status: FolderDiffStatus,
    cancel: Option<&AtomicBool>,
) -> CoreResult<Option<(FolderDiffStatus, Option<String>)>> {
    const MAX_DOC_EXTRACT_BYTES: u64 = 16 * 1024 * 1024;
    let left_doc_name = doc_name_of_item(left);
    let right_doc_name = doc_name_of_item(right);
    let both_documents = cleardiff_core::document::document_format_of_name(left_doc_name).is_some()
        && cleardiff_core::document::document_format_of_name(right_doc_name).is_some();
    if !both_documents
        || left.meta.size > MAX_DOC_EXTRACT_BYTES
        || right.meta.size > MAX_DOC_EXTRACT_BYTES
    {
        return Ok(None);
    }

    if left.meta.size == right.meta.size {
        if let (Some(hl), Some(hr)) = (left.sha256, right.sha256) {
            if hl == hr {
                return Ok(Some((FolderDiffStatus::Same, None)));
            }
        }
    }
    let res = match (
        read_item_bytes_with_password(left, opts.archive_password.as_deref()),
        read_item_bytes_with_password(right, opts.archive_password.as_deref()),
    ) {
        (Ok(bl), Ok(br)) => {
            if is_cancelled(cancel) {
                return Err(CoreError::Cancelled);
            }
            if bl == br {
                return Ok(Some((FolderDiffStatus::Same, None)));
            }
            let ext_l = cleardiff_core::document::extract_document_bytes(left_doc_name, &bl);
            let ext_r = cleardiff_core::document::extract_document_bytes(right_doc_name, &br);
            match (ext_l, ext_r) {
                (Ok(Some(dl)), Ok(Some(dr))) => {
                    let mut fast_opts = opts.text_rules.clone();
                    fast_opts.compute_inline = false;
                    let diff = diff_texts(&dl.text, &dr.text, &fast_opts);
                    if diff.stats.total_hunks == 0 {
                        (FolderDiffStatus::Same, Some("文档正文按规则一致".into()))
                    } else {
                        (
                            newer_status,
                            Some(format!("{} 处文档正文差异", diff.stats.total_hunks)),
                        )
                    }
                }
                _ => (newer_status, Some("二进制不同".into())),
            }
        }
        (Err(e), _) | (_, Err(e)) => (FolderDiffStatus::Error, Some(e.to_string())),
    };
    Ok(Some(res))
}

/// Computes the effective signed timestamp difference (`left - right`) in seconds after applying:
/// 1. `opts.timezone_offset_hours` clamped to `-24..=24` (added to the left timestamp),
/// 2. `opts.timestamp_tolerance_secs` (clamped `>= 0`), and
/// 3. optional ±1 hour DST shift tolerance (`opts.ignore_dst_one_hour`), treating
///    `|(adjusted_left_secs - right_secs).abs() - 3600| <= timestamp_tolerance_secs` as equal (`0`).
///
/// Returns `0` when the timestamps are effectively equal under `opts`, a positive value when
/// left is newer, and a negative value when right is newer.
pub fn effective_timestamp_diff_secs(
    left_ms: i64,
    right_ms: i64,
    opts: &FolderCompareOptions,
) -> i64 {
    let tz_hours = opts.timezone_offset_hours.clamp(-24, 24);
    let tz_ms = i128::from(tz_hours) * 3_600_000;
    let tol_ms = i128::from(opts.timestamp_tolerance_secs.max(0)) * 1_000;
    let delta_ms = i128::from(left_ms) + tz_ms - i128::from(right_ms);
    if delta_ms.abs() <= tol_ms {
        return 0;
    }
    if opts.ignore_dst_one_hour && (delta_ms.abs() - 3_600_000).abs() <= tol_ms {
        return 0;
    }
    let abs_secs = (delta_ms.abs() + 999) / 1_000;
    let signed_secs = if delta_ms < 0 { -abs_secs } else { abs_secs };
    signed_secs.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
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
    let effective_diff_secs =
        effective_timestamp_diff_secs(left.meta.modified_ms, right.meta.modified_ms, opts);
    let newer_status = if effective_diff_secs > 0 {
        FolderDiffStatus::LeftNewer
    } else if effective_diff_secs < 0 {
        FolderDiffStatus::RightNewer
    } else {
        FolderDiffStatus::Diff
    };

    // In `ArchiveCompareMode::DocumentText`, always compare office/PDF documents via extracted body text
    // regardless of the active folder comparison criteria.
    if opts.archive_compare_mode == ArchiveCompareMode::DocumentText {
        if let Some(doc_res) =
            compare_documents_extracted_cancellable(left, right, opts, newer_status, cancel)?
        {
            return Ok(doc_res);
        }
    }

    match opts.criteria {
        CompareCriteria::TimestampSize => {
            if left.meta.size == right.meta.size && effective_diff_secs == 0 {
                Ok((FolderDiffStatus::Same, None))
            } else if effective_diff_secs > 0 {
                let msg = if left.meta.size != right.meta.size {
                    "大小不同 · 左侧较新"
                } else {
                    "左侧较新"
                };
                Ok((FolderDiffStatus::LeftNewer, Some(msg.into())))
            } else if effective_diff_secs < 0 {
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

            if opts.archive_compare_mode != ArchiveCompareMode::Binary {
                if let Some(doc_res) = compare_documents_extracted_cancellable(
                    left,
                    right,
                    opts,
                    newer_status,
                    cancel,
                )? {
                    return Ok(doc_res);
                }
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

const MAX_CONTENT_KEYWORD_BYTES: u64 = 4 * 1024 * 1024;

fn normalize_match_str(raw: &str, normalize_unicode: bool) -> String {
    if normalize_unicode {
        raw.nfc().collect()
    } else {
        raw.to_string()
    }
}

fn normalize_rel_input(raw: &str) -> String {
    let replaced = raw.trim().replace('\\', "/");
    let mut s = replaced.as_str();
    while let Some(rest) = s.strip_prefix("./") {
        s = rest;
    }
    s.trim_end_matches('/').to_string()
}

struct CompiledOverrideRule {
    regex: regex::Regex,
    right_pattern: String,
    match_full_path: bool,
}

impl CompiledOverrideRule {
    fn compile(rule: &AlignmentOverrideRule, normalize_unicode: bool) -> Option<Self> {
        if !rule.enabled {
            return None;
        }
        let left_raw = normalize_match_str(&normalize_rel_input(&rule.left_pattern), normalize_unicode);
        let right_raw =
            normalize_match_str(&normalize_rel_input(&rule.right_pattern), normalize_unicode);
        if left_raw.is_empty() || right_raw.is_empty() {
            return None;
        }
        let match_full_path = left_raw.contains('/') || right_raw.contains('/');
        let mut re_src = String::with_capacity(left_raw.len() * 2 + 4);
        re_src.push('^');
        let chars: Vec<char> = left_raw.chars().collect();
        let mut idx = 0usize;
        while idx < chars.len() {
            match chars[idx] {
                '*' => {
                    if idx + 1 < chars.len() && chars[idx + 1] == '*' {
                        re_src.push_str("(.*)");
                        idx += 2;
                    } else if match_full_path {
                        re_src.push_str("([^/]*)");
                        idx += 1;
                    } else {
                        re_src.push_str("(.*)");
                        idx += 1;
                    }
                }
                '?' => {
                    if match_full_path {
                        re_src.push_str("([^/])");
                    } else {
                        re_src.push_str("(.)");
                    }
                    idx += 1;
                }
                ch => {
                    let mut tmp = [0u8; 4];
                    re_src.push_str(&regex::escape(ch.encode_utf8(&mut tmp)));
                    idx += 1;
                }
            }
        }
        re_src.push('$');

        let regex = regex::RegexBuilder::new(&re_src)
            .size_limit(256 * 1024)
            .build()
            .ok()?;
        Some(Self {
            regex,
            right_pattern: right_raw,
            match_full_path,
        })
    }

    fn apply(&self, norm_path: &str, is_dir: bool) -> Option<String> {
        if is_dir && !self.match_full_path {
            return None;
        }
        let (prefix, target) = if self.match_full_path {
            ("", norm_path)
        } else if let Some((dir, base)) = norm_path.rsplit_once('/') {
            (dir, base)
        } else {
            ("", norm_path)
        };
        let caps = self.regex.captures(target)?;
        let rchars: Vec<char> = self.right_pattern.chars().collect();
        let mut rewritten = String::with_capacity(target.len() + self.right_pattern.len());
        let mut cap_idx = 1usize;
        let mut i = 0usize;
        while i < rchars.len() {
            match rchars[i] {
                '*' => {
                    if let Some(m) = caps.get(cap_idx) {
                        rewritten.push_str(m.as_str());
                    }
                    cap_idx += 1;
                    if i + 1 < rchars.len() && rchars[i + 1] == '*' {
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                '?' => {
                    if let Some(m) = caps.get(cap_idx) {
                        rewritten.push_str(m.as_str());
                    }
                    cap_idx += 1;
                    i += 1;
                }
                ch => {
                    rewritten.push(ch);
                    i += 1;
                }
            }
        }
        if prefix.is_empty() {
            Some(rewritten)
        } else {
            Some(format!("{prefix}/{rewritten}"))
        }
    }
}

fn apply_alignment_overrides(
    rules: &[CompiledOverrideRule],
    norm_path: &str,
    is_dir: bool,
    normalize_unicode: bool,
) -> Option<String> {
    for rule in rules {
        if let Some(rewritten) = rule.apply(norm_path, is_dir) {
            return Some(normalize_match_str(&rewritten, normalize_unicode));
        }
    }
    None
}

struct PlannedPair {
    display_rel: String,
    display_name: String,
    parent_rel: String,
    depth: usize,
    left_key: Option<String>,
    right_key: Option<String>,
    manually_aligned: bool,
    duplicate_name_group: Option<String>,
}

fn resolve_manual_key(
    raw: &str,
    map: &BTreeMap<String, ScannedItem>,
    nfc_index: &HashMap<String, Vec<String>>,
    used: &HashSet<String>,
    normalize_unicode: bool,
) -> Option<String> {
    let clean = normalize_rel_input(raw);
    if clean.is_empty() {
        return None;
    }
    if map.contains_key(&clean) && !used.contains(&clean) {
        return Some(clean);
    }
    if normalize_unicode {
        let nfc = normalize_match_str(&clean, true);
        if let Some(candidates) = nfc_index.get(&nfc) {
            if let Some(found) = candidates.iter().find(|k| !used.contains(*k)) {
                return Some(found.clone());
            }
        }
    }
    None
}

fn plan_folder_alignments(
    left_map: &BTreeMap<String, ScannedItem>,
    right_map: &BTreeMap<String, ScannedItem>,
    opts: &FolderCompareOptions,
) -> Vec<PlannedPair> {
    let norm_uni = opts.normalize_unicode_filenames;
    let compiled_overrides: Vec<CompiledOverrideRule> = opts
        .alignment_overrides
        .iter()
        .filter_map(|r| CompiledOverrideRule::compile(r, norm_uni))
        .collect();

    let mut pairs: Vec<PlannedPair> = Vec::with_capacity(left_map.len().max(right_map.len()));
    let mut used_left: HashSet<String> = HashSet::new();
    let mut used_right: HashSet<String> = HashSet::new();

    // Stage 1: Explicit manual "Align With..." forced file pairings (highest precedence).
    if !opts.manual_alignments.is_empty() {
        let mut left_nfc_idx: HashMap<String, Vec<String>> = HashMap::new();
        let mut right_nfc_idx: HashMap<String, Vec<String>> = HashMap::new();
        if norm_uni {
            for k in left_map.keys() {
                left_nfc_idx
                    .entry(normalize_match_str(k, true))
                    .or_default()
                    .push(k.clone());
            }
            for k in right_map.keys() {
                right_nfc_idx
                    .entry(normalize_match_str(k, true))
                    .or_default()
                    .push(k.clone());
            }
        }
        for manual in &opts.manual_alignments {
            let Some(l_key) = resolve_manual_key(
                &manual.left_rel,
                left_map,
                &left_nfc_idx,
                &used_left,
                norm_uni,
            ) else {
                continue;
            };
            let Some(r_key) = resolve_manual_key(
                &manual.right_rel,
                right_map,
                &right_nfc_idx,
                &used_right,
                norm_uni,
            ) else {
                continue;
            };
            used_left.insert(l_key.clone());
            used_right.insert(r_key.clone());
            let display_name = l_key.rsplit('/').next().unwrap_or(&l_key).to_string();
            let (parent_rel, depth) = if opts.ignore_folder_structure {
                (String::new(), 0)
            } else {
                (
                    l_key
                        .rsplit_once('/')
                        .map(|(p, _)| p.to_string())
                        .unwrap_or_default(),
                    l_key.matches('/').count(),
                )
            };
            pairs.push(PlannedPair {
                display_rel: l_key.clone(),
                display_name,
                parent_rel,
                depth,
                left_key: Some(l_key),
                right_key: Some(r_key),
                manually_aligned: true,
                duplicate_name_group: None,
            });
        }
    }

    // Stage 2A: Flatten subdirectories and align strictly by normalized basename.
    if opts.ignore_folder_structure {
        let mut left_groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut right_groups: BTreeMap<String, Vec<String>> = BTreeMap::new();

        for (rel, item) in left_map {
            if item.meta.is_dir || used_left.contains(rel) {
                continue;
            }
            let base = rel.rsplit('/').next().unwrap_or(rel);
            let norm_base = normalize_match_str(base, norm_uni);
            let group_key =
                apply_alignment_overrides(&compiled_overrides, &norm_base, false, norm_uni)
                    .unwrap_or(norm_base);
            left_groups.entry(group_key).or_default().push(rel.clone());
        }
        for (rel, item) in right_map {
            if item.meta.is_dir || used_right.contains(rel) {
                continue;
            }
            let base = rel.rsplit('/').next().unwrap_or(rel);
            let norm_base = normalize_match_str(base, norm_uni);
            right_groups.entry(norm_base).or_default().push(rel.clone());
        }

        let mut all_groups: BTreeSet<String> = BTreeSet::new();
        for k in left_groups.keys() {
            all_groups.insert(k.clone());
        }
        for k in right_groups.keys() {
            all_groups.insert(k.clone());
        }

        let parent_tag_of = |rel: &str| -> String {
            match rel.rsplit_once('/') {
                Some((dir, _)) if !dir.is_empty() => normalize_match_str(dir, norm_uni),
                _ => ".".to_string(),
            }
        };

        for group_key in all_groups {
            let l_list = left_groups.remove(&group_key).unwrap_or_default();
            let r_list = right_groups.remove(&group_key).unwrap_or_default();

            if l_list.len() <= 1 && r_list.len() <= 1 {
                let l_key = l_list.into_iter().next();
                let r_key = r_list.into_iter().next();
                let display_rel = l_key
                    .as_ref()
                    .or(r_key.as_ref())
                    .cloned()
                    .unwrap_or_default();
                let display_name = display_rel
                    .rsplit('/')
                    .next()
                    .unwrap_or(&display_rel)
                    .to_string();
                pairs.push(PlannedPair {
                    display_rel,
                    display_name,
                    parent_rel: String::new(),
                    depth: 0,
                    left_key: l_key,
                    right_key: r_key,
                    manually_aligned: false,
                    duplicate_name_group: None,
                });
            } else {
                // Disambiguate duplicate basenames using `[parent_dir]` suffix and flag group.
                let mut right_by_parent: BTreeMap<String, VecDeque<String>> = BTreeMap::new();
                for r_rel in r_list {
                    let ptag = parent_tag_of(&r_rel);
                    right_by_parent.entry(ptag).or_default().push_back(r_rel);
                }
                for l_rel in l_list {
                    let ptag = parent_tag_of(&l_rel);
                    let r_match = right_by_parent
                        .get_mut(&ptag)
                        .and_then(VecDeque::pop_front);
                    let orig_base = l_rel.rsplit('/').next().unwrap_or(&l_rel);
                    let display_name = format!("{orig_base} [{ptag}]");
                    pairs.push(PlannedPair {
                        display_rel: l_rel.clone(),
                        display_name,
                        parent_rel: String::new(),
                        depth: 0,
                        left_key: Some(l_rel),
                        right_key: r_match,
                        manually_aligned: false,
                        duplicate_name_group: Some(group_key.clone()),
                    });
                }
                for (ptag, queue) in right_by_parent {
                    for r_rel in queue {
                        let orig_base = r_rel.rsplit('/').next().unwrap_or(&r_rel);
                        let display_name = format!("{orig_base} [{ptag}]");
                        pairs.push(PlannedPair {
                            display_rel: r_rel.clone(),
                            display_name,
                            parent_rel: String::new(),
                            depth: 0,
                            left_key: None,
                            right_key: Some(r_rel),
                            manually_aligned: false,
                            duplicate_name_group: Some(group_key.clone()),
                        });
                    }
                }
            }
        }

        return pairs;
    }

    // Stage 2B: Standard hierarchical tree alignment with NFC normalization + glob overrides.
    let mut right_by_norm: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for r_rel in right_map.keys() {
        if used_right.contains(r_rel) {
            continue;
        }
        let r_norm = normalize_match_str(r_rel, norm_uni);
        right_by_norm.entry(r_norm).or_default().push(r_rel.clone());
    }

    let pop_right = |bucket: &mut BTreeMap<String, Vec<String>>,
                     key: &str,
                     prefer_exact: Option<&str>|
     -> Option<String> {
        let list = bucket.get_mut(key)?;
        if let Some(exact) = prefer_exact {
            if let Some(pos) = list.iter().position(|x| x == exact) {
                let picked = list.remove(pos);
                if list.is_empty() {
                    bucket.remove(key);
                }
                return Some(picked);
            }
        }
        if list.is_empty() {
            bucket.remove(key);
            return None;
        }
        let picked = list.remove(0);
        if list.is_empty() {
            bucket.remove(key);
        }
        Some(picked)
    };

    for (l_rel, l_item) in left_map {
        if used_left.contains(l_rel) {
            continue;
        }
        let l_norm = normalize_match_str(l_rel, norm_uni);
        let override_key =
            apply_alignment_overrides(&compiled_overrides, &l_norm, l_item.meta.is_dir, norm_uni);

        let r_match = override_key
            .as_deref()
            .and_then(|ok| pop_right(&mut right_by_norm, ok, None))
            .or_else(|| pop_right(&mut right_by_norm, &l_norm, Some(l_rel)));

        let display_name = l_rel.rsplit('/').next().unwrap_or(l_rel).to_string();
        let parent_rel = l_rel
            .rsplit_once('/')
            .map(|(p, _)| p.to_string())
            .unwrap_or_default();
        let depth = l_rel.matches('/').count();
        pairs.push(PlannedPair {
            display_rel: l_rel.clone(),
            display_name,
            parent_rel,
            depth,
            left_key: Some(l_rel.clone()),
            right_key: r_match,
            manually_aligned: false,
            duplicate_name_group: None,
        });
    }

    for remaining in right_by_norm.into_values() {
        for r_rel in remaining {
            let display_name = r_rel.rsplit('/').next().unwrap_or(&r_rel).to_string();
            let parent_rel = r_rel
                .rsplit_once('/')
                .map(|(p, _)| p.to_string())
                .unwrap_or_default();
            let depth = r_rel.matches('/').count();
            pairs.push(PlannedPair {
                display_rel: r_rel.clone(),
                display_name,
                parent_rel,
                depth,
                left_key: None,
                right_key: Some(r_rel),
                manually_aligned: false,
                duplicate_name_group: None,
            });
        }
    }

    pairs
}

fn is_path_manually_ignored(
    rel: &str,
    ignored_set: &HashSet<String>,
    normalize_unicode: bool,
) -> bool {
    if ignored_set.is_empty() {
        return false;
    }
    let norm = normalize_match_str(&normalize_rel_input(rel), normalize_unicode);
    let mut cur = norm.as_str();
    loop {
        if ignored_set.contains(cur) {
            return true;
        }
        match cur.rsplit_once('/') {
            Some((parent, _)) => cur = parent,
            None => break,
        }
    }
    false
}

fn read_side_text_for_keyword(
    meta: &SideFileMeta,
    archive_password: Option<&str>,
    mode: ArchiveCompareMode,
) -> Option<String> {
    if meta.is_dir || meta.size > MAX_CONTENT_KEYWORD_BYTES {
        return None;
    }
    let bytes = if meta.is_archive_entry {
        let (arch, inner) = cleardiff_core::split_archive_virtual_path(&meta.full_path)?;
        let arch_path = Path::new(arch);
        validate_path(arch_path).ok()?;
        let raw = read_archive_entry_bytes_with_password(arch_path, inner, archive_password).ok()?;
        if raw.len() as u64 > MAX_CONTENT_KEYWORD_BYTES {
            return None;
        }
        raw
    } else {
        let p = Path::new(&meta.full_path);
        validate_path(p).ok()?;
        let sym = std::fs::symlink_metadata(p).ok()?;
        if crate::ops::is_symlink_or_reparse(&sym)
            || !sym.is_file()
            || sym.len() > MAX_CONTENT_KEYWORD_BYTES
        {
            return None;
        }
        let file = File::open(p).ok()?;
        let mut raw = Vec::with_capacity((sym.len() as usize).min(256 * 1024));
        file.take(MAX_CONTENT_KEYWORD_BYTES.saturating_add(1))
            .read_to_end(&mut raw)
            .ok()?;
        if raw.len() as u64 > MAX_CONTENT_KEYWORD_BYTES {
            return None;
        }
        raw
    };

    if mode == ArchiveCompareMode::DocumentText {
        let doc_name = cleardiff_core::split_archive_virtual_path(&meta.full_path)
            .map(|(_, inner)| inner)
            .unwrap_or(meta.full_path.as_str());
        if cleardiff_core::document::document_format_of_name(doc_name).is_some() {
            if let Ok(Some(doc)) = cleardiff_core::document::extract_document_bytes(doc_name, &bytes)
            {
                return Some(doc.text);
            }
        }
    }

    if is_probably_binary(&bytes) {
        return None;
    }
    let (txt, _, _, _) = decode_bytes(&bytes, None);
    Some(txt)
}

fn text_contains_keyword(text: &str, keyword: &str, case_sensitive: bool) -> bool {
    if case_sensitive {
        text.contains(keyword)
    } else {
        text.to_lowercase().contains(keyword)
    }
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
    let scan_cb: Option<&(dyn Fn() + Sync)> =
        on_progress.as_ref().map(|_| &on_scan_item as &(dyn Fn() + Sync));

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

    let planned_pairs = plan_folder_alignments(&left_map, &right_map, opts);
    let total_keys = planned_pairs.len();
    if let Some(ref cb) = on_progress {
        cb(FolderCompareProgress {
            phase: "scan".to_string(),
            scanned: total_keys,
            done: 0,
            total: total_keys,
            current: String::new(),
        });
    }

    let ignored_set: HashSet<String> = opts
        .ignored_rel_paths
        .iter()
        .map(|raw| normalize_match_str(&normalize_rel_input(raw), opts.normalize_unicode_filenames))
        .filter(|s| !s.is_empty())
        .collect();

    let done_counter = AtomicUsize::new(0);
    // Evaluate every node in parallel via rayon
    let mut nodes: Vec<FolderEntryNode> = planned_pairs
        .par_iter()
        .map(|pair| -> CoreResult<FolderEntryNode> {
            if is_cancelled(cancel) {
                return Err(CoreError::Cancelled);
            }
            let l_opt = pair.left_key.as_ref().and_then(|k| left_map.get(k));
            let r_opt = pair.right_key.as_ref().and_then(|k| right_map.get(k));
            let is_dir = l_opt.map(|x| x.meta.is_dir).unwrap_or(false)
                || r_opt.map(|x| x.meta.is_dir).unwrap_or(false);
            let base_name = pair
                .display_rel
                .rsplit('/')
                .next()
                .unwrap_or(&pair.display_rel);
            let is_archive = match opts.archive_compare_mode {
                ArchiveCompareMode::Expand => !is_dir && archive_kind_from_name(base_name).is_some(),
                ArchiveCompareMode::Binary | ArchiveCompareMode::DocumentText => false,
            };

            let aligned_right_rel_path = match (l_opt, r_opt) {
                (Some(l), Some(r)) if pair.manually_aligned || l.rel_path != r.rel_path => {
                    Some(r.rel_path.clone())
                }
                _ => None,
            };

            let manually_ignored = is_path_manually_ignored(
                &pair.display_rel,
                &ignored_set,
                opts.normalize_unicode_filenames,
            ) || l_opt.is_some_and(|l| {
                is_path_manually_ignored(
                    &l.rel_path,
                    &ignored_set,
                    opts.normalize_unicode_filenames,
                )
            }) || r_opt.is_some_and(|r| {
                is_path_manually_ignored(
                    &r.rel_path,
                    &ignored_set,
                    opts.normalize_unicode_filenames,
                )
            });

            let mut extended_attr_diff = false;
            let mut left_extended_attrs: Vec<String> = Vec::new();
            let mut right_extended_attrs: Vec<String> = Vec::new();
            let mut win_attr_diff = false;

            let (mut status, mut detail, mut content_diff, metadata_diff_note) = match (l_opt, r_opt)
            {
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
                        let mut st = FolderDiffStatus::Same;
                        let mut meta_note: Option<String> = None;
                        if opts.compare_permissions {
                            if let Some(note) = compare_posix_permissions(&l.meta, &r.meta) {
                                st = FolderDiffStatus::Diff;
                                meta_note = Some(note);
                            }
                        }
                        if opts.compare_win_attributes {
                            if let Some(attr_note) = compare_win_attributes_meta(&l.meta, &r.meta) {
                                win_attr_diff = true;
                                st = FolderDiffStatus::Diff;
                                meta_note = match meta_note {
                                    Some(existing) => Some(format!("{existing} · {attr_note}")),
                                    None => Some(attr_note),
                                };
                            }
                        }
                        (st, meta_note.clone(), false, meta_note)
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
                            CompareCriteria::TimestampSize
                                if opts.archive_compare_mode != ArchiveCompareMode::DocumentText =>
                            {
                                l.meta.size != r.meta.size
                            }
                            _ => !matches!(st, FolderDiffStatus::Same | FolderDiffStatus::Error),
                        };
                        let mut meta_note = if opts.compare_permissions {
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
                        if opts.compare_win_attributes {
                            if let Some(attr_note) = compare_win_attributes_meta(&l.meta, &r.meta) {
                                win_attr_diff = true;
                                if st == FolderDiffStatus::Same {
                                    st = FolderDiffStatus::Diff;
                                }
                                meta_note = match meta_note {
                                    Some(existing) => Some(format!("{existing} · {attr_note}")),
                                    None => Some(attr_note.clone()),
                                };
                                det = match det {
                                    Some(existing) => Some(format!("{existing} · {attr_note}")),
                                    None => Some(attr_note),
                                };
                            }
                        }
                        if opts.compare_extended_attrs
                            && !l.meta.is_archive_entry
                            && !r.meta.is_archive_entry
                        {
                            let l_xattr =
                                crate::xattr::read_extended_attr_digest(Path::new(&l.meta.full_path))
                                    .unwrap_or_default();
                            let r_xattr =
                                crate::xattr::read_extended_attr_digest(Path::new(&r.meta.full_path))
                                    .unwrap_or_default();
                            left_extended_attrs = l_xattr.names.clone();
                            right_extended_attrs = r_xattr.names.clone();
                            if l_xattr != r_xattr {
                                extended_attr_diff = true;
                                if st == FolderDiffStatus::Same {
                                    st = FolderDiffStatus::Diff;
                                }
                                let xattr_note = format!(
                                    "扩展属性不同 (左: {} 项, 右: {} 项) / Extended attributes differ (left: {}, right: {})",
                                    l_xattr.names.len(),
                                    r_xattr.names.len(),
                                    l_xattr.names.len(),
                                    r_xattr.names.len()
                                );
                                meta_note = match meta_note {
                                    Some(existing) => Some(format!("{existing} · {xattr_note}")),
                                    None => Some(xattr_note.clone()),
                                };
                                det = match det {
                                    Some(existing) => Some(format!("{existing} · {xattr_note}")),
                                    None => Some(xattr_note),
                                };
                            }
                        }
                        (st, det, is_content_diff, meta_note)
                    }
                }
                (Some(l), None) => {
                    if opts.compare_extended_attrs && !l.meta.is_dir && !l.meta.is_archive_entry {
                        left_extended_attrs =
                            crate::xattr::read_extended_attr_digest(Path::new(&l.meta.full_path))
                                .map(|d| d.names)
                                .unwrap_or_default();
                    }
                    (FolderDiffStatus::LeftOrphan, None, false, None)
                }
                (None, Some(r)) => {
                    if opts.compare_extended_attrs && !r.meta.is_dir && !r.meta.is_archive_entry {
                        right_extended_attrs =
                            crate::xattr::read_extended_attr_digest(Path::new(&r.meta.full_path))
                                .map(|d| d.names)
                                .unwrap_or_default();
                    }
                    (FolderDiffStatus::RightOrphan, None, false, None)
                }
                (None, None) => unreachable!(),
            };

            if manually_ignored {
                status = FolderDiffStatus::Same;
                content_diff = false;
                extended_attr_diff = false;
                win_attr_diff = false;
                detail = Some("已手动忽略 / Manually ignored".into());
            }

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
                        current: pair.display_rel.clone(),
                    });
                }
            }

            Ok(FolderEntryNode {
                rel_path: pair.display_rel.clone(),
                name: pair.display_name.clone(),
                parent_rel: pair.parent_rel.clone(),
                depth: pair.depth,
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
                aligned_right_rel_path,
                manually_aligned: pair.manually_aligned,
                manually_ignored,
                duplicate_name_group: pair.duplicate_name_group.clone(),
                extended_attr_diff,
                left_extended_attrs,
                right_extended_attrs,
                win_attr_diff,
            })
        })
        .collect::<CoreResult<Vec<FolderEntryNode>>>()?;

    if is_cancelled(cancel) {
        return Err(CoreError::Cancelled);
    }

    // Sort directories before files within each parent directory (strictly transitive),
    // or by display name when folder structure is flattened.
    if opts.ignore_folder_structure {
        nodes.sort_by(|a, b| {
            cmp_case_insensitive_zero_alloc(&a.name, &b.name)
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.rel_path.cmp(&b.rel_path))
        });
    } else {
        nodes.sort_by(|a, b| compare_tree_paths(&a.rel_path, a.is_dir, &b.rel_path, b.is_dir));
    }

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

    // Optional content keyword filtering on leaf text files (bounded read <= 4 MiB, skip binary).
    let inc_kw_owned = opts
        .content_include_keyword
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(|s| {
            if opts.content_keyword_case_sensitive {
                s.to_string()
            } else {
                s.to_lowercase()
            }
        });
    let exc_kw_owned = opts
        .content_exclude_keyword
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(|s| {
            if opts.content_keyword_case_sensitive {
                s.to_string()
            } else {
                s.to_lowercase()
            }
        });
    let has_content_filter = inc_kw_owned.is_some() || exc_kw_owned.is_some();
    if has_content_filter {
        let case_sensitive = opts.content_keyword_case_sensitive;
        let archive_pw = opts.archive_password.as_deref();
        let archive_mode = opts.archive_compare_mode;
        let keep_flags: Vec<bool> = nodes
            .par_iter()
            .map(|n| {
                let is_pure_dir = n.is_dir
                    && n.left.as_ref().map(|m| m.is_dir).unwrap_or(true)
                    && n.right.as_ref().map(|m| m.is_dir).unwrap_or(true);
                if is_pure_dir {
                    return true;
                }
                let l_txt = n
                    .left
                    .as_ref()
                    .and_then(|m| read_side_text_for_keyword(m, archive_pw, archive_mode));
                let r_txt = n
                    .right
                    .as_ref()
                    .and_then(|m| read_side_text_for_keyword(m, archive_pw, archive_mode));

                if let Some(ref inc) = inc_kw_owned {
                    let matched_inc = l_txt
                        .as_deref()
                        .is_some_and(|t| text_contains_keyword(t, inc, case_sensitive))
                        || r_txt
                            .as_deref()
                            .is_some_and(|t| text_contains_keyword(t, inc, case_sensitive));
                    if !matched_inc {
                        return false;
                    }
                }
                if let Some(ref exc) = exc_kw_owned {
                    let matched_exc = l_txt
                        .as_deref()
                        .is_some_and(|t| text_contains_keyword(t, exc, case_sensitive))
                        || r_txt
                            .as_deref()
                            .is_some_and(|t| text_contains_keyword(t, exc, case_sensitive));
                    if matched_exc {
                        return false;
                    }
                }
                true
            })
            .collect();
        let mut flag_iter = keep_flags.into_iter();
        nodes.retain(|_| flag_iter.next().unwrap_or(false));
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
        if both_dirs && !node.manually_ignored {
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

    if opts.ignore_empty_dirs || has_attr_filter || has_content_filter {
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
    export_folder_diff_html_localized_with_links(title, result, locale, &HashMap::new())
}

pub(crate) fn export_folder_diff_html_localized_with_links(
    title: &str,
    result: &FolderCompareResult,
    locale: &str,
    row_links: &HashMap<usize, String>,
) -> String {
    let lbls = cleardiff_core::ReportLabels::for_locale(locale);
    let mut rows = String::with_capacity(result.entries.len() * 140);
    for (idx, e) in result.entries.iter().enumerate() {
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
        } else if let Some(aligned_r) = &e.aligned_right_rel_path {
            format!("{} (⇄ {aligned_r})", e.name)
        } else {
            e.name.clone()
        };
        let escaped_name = html_esc(&display_name);
        let name_cell = if let Some(href) = row_links.get(&idx) {
            format!(
                "<a class=\"drill-link\" href=\"{}\">{escaped_name}</a>",
                html_esc(href)
            )
        } else {
            escaped_name
        };
        rows.push_str(&format!(
            "<tr class=\"{cls}\"><td style=\"padding-left:{indent}px\">{icon} {name_cell}</td><td>{ls}</td><td class=\"st\">{lbl}</td><td>{rs}</td></tr>\n",
            cls = status_label.0,
            indent = indent + 10,
            icon = icon,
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
  a.drill-link {{ color: #60a5fa; text-decoration: none; }}
  a.drill-link:hover {{ text-decoration: underline; }}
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

pub(crate) fn read_node_text_bounded(meta: &SideFileMeta, max_bytes: u64) -> Option<String> {
    if meta.is_dir || meta.size > max_bytes {
        return None;
    }
    let bytes = if meta.is_archive_entry {
        let (arch, inner) = cleardiff_core::split_archive_virtual_path(&meta.full_path)?;
        let arch_path = Path::new(arch);
        validate_path(arch_path).ok()?;
        let raw = read_archive_entry_bytes(arch_path, inner).ok()?;
        if raw.len() as u64 > max_bytes {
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
        if crate::ops::is_symlink_or_reparse(&sym) || !sym.is_file() || sym.len() > max_bytes {
            return None;
        }
        let file = File::open(p).ok()?;
        let mut raw = Vec::with_capacity((sym.len() as usize).min(256 * 1024));
        file.take(max_bytes.saturating_add(1))
            .read_to_end(&mut raw)
            .ok()?;
        if raw.len() as u64 > max_bytes {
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

fn read_node_text_for_patch(meta: &SideFileMeta) -> Option<String> {
    read_node_text_bounded(meta, MAX_PATCH_SINGLE_FILE_BYTES)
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
                    ..Default::default()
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
                    ..Default::default()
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
                    ..Default::default()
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
            win_attributes: None,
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
            win_attributes: None,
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

    #[test]
    fn alignment_overrides_and_manual_alignments_pair_files_across_names() {
        let tmp = std::env::temp_dir().join(format!(
            "cleardiff_align_override_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let l = tmp.join("l");
        let r = tmp.join("r");
        std::fs::create_dir_all(l.join("assets")).unwrap();
        std::fs::create_dir_all(r.join("assets")).unwrap();
        std::fs::create_dir_all(l.join("src")).unwrap();
        std::fs::create_dir_all(r.join("dist")).unwrap();

        // *.gif -> *.png inside assets/
        std::fs::write(l.join("assets/logo.gif"), b"same-image-bytes").unwrap();
        std::fs::write(r.join("assets/logo.png"), b"same-image-bytes").unwrap();
        // v1_* -> v2_* at root
        std::fs::write(l.join("v1_config.toml"), b"port = 8080\n").unwrap();
        std::fs::write(r.join("v2_config.toml"), b"port = 9090\n").unwrap();
        // Path-level src/*.ts -> dist/*.js
        std::fs::write(l.join("src/app.ts"), b"const x = 1;\n").unwrap();
        std::fs::write(r.join("dist/app.js"), b"const x = 1;\n").unwrap();
        // Manual "Align With..." forced pairing
        std::fs::write(l.join("draft_a.txt"), b"hello draft\n").unwrap();
        std::fs::write(r.join("final_b.txt"), b"hello final\n").unwrap();
        // Disabled rule must NOT align
        std::fs::write(l.join("old_skip.txt"), b"skip").unwrap();
        std::fs::write(r.join("new_skip.txt"), b"skip").unwrap();

        let opts = FolderCompareOptions {
            criteria: CompareCriteria::Binary,
            alignment_overrides: vec![
                AlignmentOverrideRule {
                    left_pattern: "*.gif".into(),
                    right_pattern: "*.png".into(),
                    enabled: true,
                },
                AlignmentOverrideRule {
                    left_pattern: "v1_*".into(),
                    right_pattern: "v2_*".into(),
                    enabled: true,
                },
                AlignmentOverrideRule {
                    left_pattern: "src/*.ts".into(),
                    right_pattern: "dist/*.js".into(),
                    enabled: true,
                },
                AlignmentOverrideRule {
                    left_pattern: "old_*".into(),
                    right_pattern: "new_*".into(),
                    enabled: false,
                },
            ],
            manual_alignments: vec![ManualAlignmentPair {
                left_rel: "draft_a.txt".into(),
                right_rel: "final_b.txt".into(),
            }],
            ..Default::default()
        };

        let res = compare_folders(&l, &r, &opts).unwrap();

        let logo = res
            .entries
            .iter()
            .find(|e| e.rel_path == "assets/logo.gif")
            .unwrap();
        assert_eq!(logo.status, FolderDiffStatus::Same);
        assert_eq!(
            logo.aligned_right_rel_path.as_deref(),
            Some("assets/logo.png")
        );
        assert!(!logo.manually_aligned);

        let cfg = res
            .entries
            .iter()
            .find(|e| e.rel_path == "v1_config.toml")
            .unwrap();
        assert!(cfg.content_diff);
        assert_eq!(
            cfg.aligned_right_rel_path.as_deref(),
            Some("v2_config.toml")
        );

        let app = res
            .entries
            .iter()
            .find(|e| e.rel_path == "src/app.ts")
            .unwrap();
        assert_eq!(app.status, FolderDiffStatus::Same);
        assert_eq!(app.aligned_right_rel_path.as_deref(), Some("dist/app.js"));

        let manual = res
            .entries
            .iter()
            .find(|e| e.rel_path == "draft_a.txt")
            .unwrap();
        assert!(manual.manually_aligned);
        assert!(manual.content_diff);
        assert_eq!(
            manual.aligned_right_rel_path.as_deref(),
            Some("final_b.txt")
        );
        assert!(
            res.entries.iter().all(|e| e.rel_path != "final_b.txt"),
            "manually aligned right file must not duplicate as an orphan"
        );

        // Disabled rule leaves old_skip.txt and new_skip.txt as orphans
        assert_eq!(
            res.entries
                .iter()
                .find(|e| e.rel_path == "old_skip.txt")
                .unwrap()
                .status,
            FolderDiffStatus::LeftOrphan
        );
        assert_eq!(
            res.entries
                .iter()
                .find(|e| e.rel_path == "new_skip.txt")
                .unwrap()
                .status,
            FolderDiffStatus::RightOrphan
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn unicode_nfc_normalization_aligns_nfd_and_nfc_filenames_and_preserves_real_paths() {
        // Test directly through `plan_folder_alignments` so the test is 100% deterministic
        // even on macOS APFS/HFS+ which normalizes filenames at the OS layer.
        let nfd_rel = "cafe\u{0301}_한\u{1100}\u{1161}.txt".to_string(); // NFD e+acute + Jamo
        let nfc_rel: String = nfd_rel.nfc().collect();
        assert_ne!(nfd_rel, nfc_rel);

        let mut left_map = BTreeMap::new();
        left_map.insert(
            nfd_rel.clone(),
            ScannedItem {
                rel_path: nfd_rel.clone(),
                meta: SideFileMeta {
                    full_path: format!("/left/{nfd_rel}"),
                    size: 10,
                    ..Default::default()
                },
                source_root: PathBuf::from("/left"),
                sha256: None,
                is_binary: None,
            },
        );
        let mut right_map = BTreeMap::new();
        right_map.insert(
            nfc_rel.clone(),
            ScannedItem {
                rel_path: nfc_rel.clone(),
                meta: SideFileMeta {
                    full_path: format!("/right/{nfc_rel}"),
                    size: 10,
                    ..Default::default()
                },
                source_root: PathBuf::from("/right"),
                sha256: None,
                is_binary: None,
            },
        );

        // Default options: normalize_unicode_filenames == true
        let default_opts = FolderCompareOptions::default();
        assert!(default_opts.normalize_unicode_filenames);
        let aligned = plan_folder_alignments(&left_map, &right_map, &default_opts);
        assert_eq!(aligned.len(), 1);
        assert_eq!(aligned[0].left_key.as_deref(), Some(nfd_rel.as_str()));
        assert_eq!(aligned[0].right_key.as_deref(), Some(nfc_rel.as_str()));

        // Disabled: raw filenames stay separate
        let raw_opts = FolderCompareOptions {
            normalize_unicode_filenames: false,
            ..Default::default()
        };
        let separate = plan_folder_alignments(&left_map, &right_map, &raw_opts);
        assert_eq!(separate.len(), 2);
    }

    #[test]
    fn ignore_folder_structure_flattens_and_disambiguates_duplicate_basenames() {
        let tmp = std::env::temp_dir().join(format!(
            "cleardiff_flat_struct_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let l = tmp.join("l");
        let r = tmp.join("r");
        std::fs::create_dir_all(l.join("a/sub")).unwrap();
        std::fs::create_dir_all(l.join("b")).unwrap();
        std::fs::create_dir_all(r.join("x/deep")).unwrap();
        std::fs::create_dir_all(r.join("b")).unwrap();

        // Unique basename in different folders -> aligns cleanly
        std::fs::write(l.join("a/sub/unique.txt"), b"same body").unwrap();
        std::fs::write(r.join("x/deep/unique.txt"), b"same body").unwrap();

        // Duplicate basename `config.json` on left (`a/sub/config.json`, `b/config.json`)
        // and one on right (`b/config.json`) -> disambiguated with `[parent_dir]` & group tag!
        std::fs::write(l.join("a/sub/config.json"), b"{\"a\":1}").unwrap();
        std::fs::write(l.join("b/config.json"), b"{\"b\":2}").unwrap();
        std::fs::write(r.join("b/config.json"), b"{\"b\":2}").unwrap();

        let opts = FolderCompareOptions {
            ignore_folder_structure: true,
            ..Default::default()
        };
        let res = compare_folders(&l, &r, &opts).unwrap();
        assert!(res.entries.iter().all(|e| !e.is_dir && e.depth == 0));

        let unique = res.entries.iter().find(|e| e.name == "unique.txt").unwrap();
        assert_eq!(unique.status, FolderDiffStatus::Same);
        assert_eq!(
            unique.aligned_right_rel_path.as_deref(),
            Some("x/deep/unique.txt")
        );
        assert!(unique.duplicate_name_group.is_none());

        let dup_a = res
            .entries
            .iter()
            .find(|e| e.name == "config.json [a/sub]")
            .unwrap();
        assert_eq!(dup_a.status, FolderDiffStatus::LeftOrphan);
        assert_eq!(dup_a.duplicate_name_group.as_deref(), Some("config.json"));

        let dup_b = res
            .entries
            .iter()
            .find(|e| e.name == "config.json [b]")
            .unwrap();
        assert_eq!(dup_b.status, FolderDiffStatus::Same);
        assert_eq!(dup_b.duplicate_name_group.as_deref(), Some("config.json"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn content_keyword_filter_and_manual_ignore_and_archive_compare_modes_work() {
        let tmp = std::env::temp_dir().join(format!(
            "cleardiff_kw_ign_mode_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let l = tmp.join("l");
        let r = tmp.join("r");
        std::fs::create_dir_all(l.join("docs")).unwrap();
        std::fs::create_dir_all(r.join("docs")).unwrap();

        // 1. Content keyword filter (case-insensitive, case-sensitive, exclude, skip binary)
        std::fs::write(l.join("docs/alpha.txt"), b"Hello ClearDiff engine\n").unwrap();
        std::fs::write(r.join("docs/alpha.txt"), b"Hello ClearDiff v2\n").unwrap();
        std::fs::write(l.join("docs/beta.txt"), b"Hello DEPRECATED note\n").unwrap();
        std::fs::write(r.join("docs/beta.txt"), b"Hello DEPRECATED note\n").unwrap();
        std::fs::write(l.join("docs/blob.bin"), b"\x00\x01\x02ClearDiff\x00\xff").unwrap();
        std::fs::write(r.join("docs/blob.bin"), b"\x00\x01\x02ClearDiff\x00\xfe").unwrap();

        let kw_res = compare_folders(
            &l,
            &r,
            &FolderCompareOptions {
                content_include_keyword: Some("cleardiff".into()),
                content_exclude_keyword: Some("deprecated".into()),
                content_keyword_case_sensitive: false,
                ..Default::default()
            },
        )
        .unwrap();
        let file_rels: Vec<&str> = kw_res
            .entries
            .iter()
            .filter(|e| !e.is_dir)
            .map(|e| e.rel_path.as_str())
            .collect();
        assert_eq!(file_rels, vec!["docs/alpha.txt"]);

        // Case-sensitive miss on lowercase "cleardiff"
        let kw_cs = compare_folders(
            &l,
            &r,
            &FolderCompareOptions {
                content_include_keyword: Some("cleardiff".into()),
                content_keyword_case_sensitive: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(kw_cs.entries.is_empty());

        // 2. Manual ignored_rel_paths downgrades status to Same and clears content_diff
        let ign_res = compare_folders(
            &l,
            &r,
            &FolderCompareOptions {
                ignored_rel_paths: vec!["docs/alpha.txt".into(), "docs/blob.bin".into()],
                ..Default::default()
            },
        )
        .unwrap();
        let alpha = ign_res
            .entries
            .iter()
            .find(|e| e.rel_path == "docs/alpha.txt")
            .unwrap();
        assert!(alpha.manually_ignored);
        assert_eq!(alpha.status, FolderDiffStatus::Same);
        assert!(!alpha.content_diff);
        let docs_dir = ign_res
            .entries
            .iter()
            .find(|e| e.rel_path == "docs")
            .unwrap();
        assert_eq!(docs_dir.diff_child_count, 0);
        assert_eq!(docs_dir.status, FolderDiffStatus::Same);

        // 3. ArchiveCompareMode: Expand vs Binary vs DocumentText
        std::fs::write(l.join("pkg.zip"), b"PK\x05\x06\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00").unwrap();
        std::fs::write(r.join("pkg.zip"), b"PK\x05\x06\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00").unwrap();
        std::fs::write(
            l.join("memo.rtf"),
            br#"{\rtf1\ansi{\info{\author Alice}} Same body text}"#,
        )
        .unwrap();
        std::fs::write(
            r.join("memo.rtf"),
            br#"{\rtf1\ansi{\info{\author Bob}} Same body text}"#,
        )
        .unwrap();

        let expand_cmp = compare_folders(
            &l,
            &r,
            &FolderCompareOptions {
                criteria: CompareCriteria::Binary,
                archive_compare_mode: ArchiveCompareMode::Expand,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(
            expand_cmp
                .entries
                .iter()
                .find(|e| e.rel_path == "pkg.zip")
                .unwrap()
                .is_archive
        );

        // Binary mode: pkg.zip is NOT expandable AND memo.rtf stays Diff even under RulesBased!
        let bin_cmp = compare_folders(
            &l,
            &r,
            &FolderCompareOptions {
                criteria: CompareCriteria::RulesBased,
                archive_compare_mode: ArchiveCompareMode::Binary,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(
            !bin_cmp
                .entries
                .iter()
                .find(|e| e.rel_path == "pkg.zip")
                .unwrap()
                .is_archive
        );
        assert!(
            bin_cmp
                .entries
                .iter()
                .find(|e| e.rel_path == "memo.rtf")
                .unwrap()
                .content_diff
        );

        // DocumentText mode: memo.rtf matches extracted body text EVEN under Binary criteria!
        let doc_cmp = compare_folders(
            &l,
            &r,
            &FolderCompareOptions {
                criteria: CompareCriteria::Binary,
                archive_compare_mode: ArchiveCompareMode::DocumentText,
                ..Default::default()
            },
        )
        .unwrap();
        let memo_doc = doc_cmp
            .entries
            .iter()
            .find(|e| e.rel_path == "memo.rtf")
            .unwrap();
        assert_eq!(memo_doc.status, FolderDiffStatus::Same);
        assert!(!memo_doc.content_diff);

        // Legacy JSON deserialization compatibility check
        let legacy: FolderCompareOptions = serde_json::from_str("{}").unwrap();
        assert!(legacy.normalize_unicode_filenames);
        assert_eq!(legacy.archive_compare_mode, ArchiveCompareMode::Expand);
        assert!(!legacy.ignore_folder_structure);
        assert!(legacy.alignment_overrides.is_empty());
        assert!(legacy.manual_alignments.is_empty());
        assert!(legacy.ignored_rel_paths.is_empty());
        assert!(!legacy.ignore_dst_one_hour);
        assert_eq!(legacy.timezone_offset_hours, 0);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn dst_one_hour_and_timezone_offset_tolerance_work_in_helper_and_folder_compare() {
        let base_ms: i64 = 1_700_000_000_000;
        let one_hour_ms: i64 = 3_600_000;

        // 1. Unit-level checks for effective_timestamp_diff_secs
        let default_opts = FolderCompareOptions::default();
        assert_eq!(effective_timestamp_diff_secs(base_ms, base_ms, &default_opts), 0);
        assert_eq!(
            effective_timestamp_diff_secs(base_ms + 2_000, base_ms, &default_opts),
            0,
            "within default 2s tolerance"
        );
        assert_eq!(
            effective_timestamp_diff_secs(base_ms + one_hour_ms, base_ms, &default_opts),
            3600,
            "DST tolerance disabled by default"
        );

        let dst_opts = FolderCompareOptions {
            ignore_dst_one_hour: true,
            timestamp_tolerance_secs: 2,
            ..Default::default()
        };
        // Exact +1h and -1h
        assert_eq!(
            effective_timestamp_diff_secs(base_ms + one_hour_ms, base_ms, &dst_opts),
            0
        );
        assert_eq!(
            effective_timestamp_diff_secs(base_ms - one_hour_ms, base_ms, &dst_opts),
            0
        );
        // ±1h within ±2s tolerance (3598s and 3602s)
        assert_eq!(
            effective_timestamp_diff_secs(base_ms + one_hour_ms + 2_000, base_ms, &dst_opts),
            0
        );
        assert_eq!(
            effective_timestamp_diff_secs(base_ms + one_hour_ms - 2_000, base_ms, &dst_opts),
            0
        );
        assert_eq!(
            effective_timestamp_diff_secs(base_ms - one_hour_ms - 2_000, base_ms, &dst_opts),
            0
        );
        assert_eq!(
            effective_timestamp_diff_secs(base_ms - one_hour_ms + 2_000, base_ms, &dst_opts),
            0
        );
        // Outside ±1h ± 2s tolerance (3605s -> LeftNewer, -3595s -> RightNewer)
        assert_eq!(
            effective_timestamp_diff_secs(base_ms + one_hour_ms + 5_000, base_ms, &dst_opts),
            3605
        );
        assert_eq!(
            effective_timestamp_diff_secs(base_ms - one_hour_ms + 5_000, base_ms, &dst_opts),
            -3595
        );
        // 2h diff must NOT be masked by DST ±1h
        assert_eq!(
            effective_timestamp_diff_secs(base_ms + 2 * one_hour_ms, base_ms, &dst_opts),
            7200
        );

        // 2. Timezone offset (+8h added to left timestamp, plus clamping to -24..=24)
        let tz_plus8 = FolderCompareOptions {
            timezone_offset_hours: 8,
            timestamp_tolerance_secs: 2,
            ..Default::default()
        };
        assert_eq!(
            effective_timestamp_diff_secs(base_ms - 8 * one_hour_ms, base_ms, &tz_plus8),
            0
        );
        assert_eq!(
            effective_timestamp_diff_secs(base_ms - 7 * one_hour_ms, base_ms, &tz_plus8),
            3600
        );
        assert_eq!(
            effective_timestamp_diff_secs(base_ms - 9 * one_hour_ms, base_ms, &tz_plus8),
            -3600
        );

        // Clamping beyond ±24 hours
        let tz_over = FolderCompareOptions {
            timezone_offset_hours: 99,
            timestamp_tolerance_secs: 0,
            ..Default::default()
        };
        assert_eq!(
            effective_timestamp_diff_secs(base_ms - 24 * one_hour_ms, base_ms, &tz_over),
            0
        );
        let tz_under = FolderCompareOptions {
            timezone_offset_hours: -99,
            timestamp_tolerance_secs: 0,
            ..Default::default()
        };
        assert_eq!(
            effective_timestamp_diff_secs(base_ms + 24 * one_hour_ms, base_ms, &tz_under),
            0
        );

        // Combined timezone offset (+8h) + DST (±1h): left is 9h behind right -> adjusted -1h -> equal!
        let combined_opts = FolderCompareOptions {
            ignore_dst_one_hour: true,
            timezone_offset_hours: 8,
            timestamp_tolerance_secs: 2,
            ..Default::default()
        };
        assert_eq!(
            effective_timestamp_diff_secs(base_ms - 9 * one_hour_ms, base_ms, &combined_opts),
            0
        );

        // 3. End-to-end folder comparison with real file mtimes (TimestampSize + Binary)
        let tmp = std::env::temp_dir().join(format!(
            "cleardiff_dst_tz_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let l = tmp.join("left");
        let r = tmp.join("right");
        std::fs::create_dir_all(&l).unwrap();
        std::fs::create_dir_all(&r).unwrap();

        // dst_same.txt: identical size & content, mtime differs by exact +1h
        let l_dst = l.join("dst_same.txt");
        let r_dst = r.join("dst_same.txt");
        std::fs::write(&l_dst, b"payload-1234").unwrap();
        std::fs::write(&r_dst, b"payload-1234").unwrap();
        crate::ops::touch_path(&l_dst, Some(base_ms + one_hour_ms)).unwrap();
        crate::ops::touch_path(&r_dst, Some(base_ms)).unwrap();

        // tz_diff_content.txt: different content, left mtime is 8h behind right
        let l_tz = l.join("tz_diff_content.txt");
        let r_tz = r.join("tz_diff_content.txt");
        std::fs::write(&l_tz, b"left-version-A").unwrap();
        std::fs::write(&r_tz, b"right-versionB").unwrap();
        crate::ops::touch_path(&l_tz, Some(base_ms - 8 * one_hour_ms)).unwrap();
        crate::ops::touch_path(&r_tz, Some(base_ms)).unwrap();

        // Without DST tolerance under TimestampSize -> LeftNewer
        let strict_ts = compare_folders(
            &l,
            &r,
            &FolderCompareOptions {
                criteria: CompareCriteria::TimestampSize,
                ignore_dst_one_hour: false,
                timezone_offset_hours: 0,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            strict_ts
                .entries
                .iter()
                .find(|e| e.rel_path == "dst_same.txt")
                .unwrap()
                .status,
            FolderDiffStatus::LeftNewer
        );
        assert_eq!(
            strict_ts
                .entries
                .iter()
                .find(|e| e.rel_path == "tz_diff_content.txt")
                .unwrap()
                .status,
            FolderDiffStatus::RightNewer
        );

        // With DST ±1h under TimestampSize -> dst_same.txt becomes Same!
        let dst_ts = compare_folders(
            &l,
            &r,
            &FolderCompareOptions {
                criteria: CompareCriteria::TimestampSize,
                ignore_dst_one_hour: true,
                timezone_offset_hours: 0,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            dst_ts
                .entries
                .iter()
                .find(|e| e.rel_path == "dst_same.txt")
                .unwrap()
                .status,
            FolderDiffStatus::Same
        );

        // With TZ +8h under Binary -> tz_diff_content.txt timestamps match so status is Diff (not RightNewer)!
        let tz_bin = compare_folders(
            &l,
            &r,
            &FolderCompareOptions {
                criteria: CompareCriteria::Binary,
                ignore_dst_one_hour: false,
                timezone_offset_hours: 8,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            tz_bin
                .entries
                .iter()
                .find(|e| e.rel_path == "tz_diff_content.txt")
                .unwrap()
                .status,
            FolderDiffStatus::Diff
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn format_win_attributes_formats_all_rhsa_combinations_and_masks_other_bits() {
        assert_eq!(format_win_attributes(0), "");
        assert_eq!(format_win_attributes(WIN_ATTR_READONLY), "R");
        assert_eq!(format_win_attributes(WIN_ATTR_HIDDEN), "H");
        assert_eq!(format_win_attributes(WIN_ATTR_SYSTEM), "S");
        assert_eq!(format_win_attributes(WIN_ATTR_ARCHIVE), "A");
        assert_eq!(format_win_attributes(WIN_ATTR_READONLY | WIN_ATTR_ARCHIVE), "RA");
        assert_eq!(format_win_attributes(WIN_ATTR_RHSA_MASK), "RHSA");
        // Ignores non-RHSA bits such as DIRECTORY (0x10) or NORMAL (0x80)
        assert_eq!(format_win_attributes(0x0080 | 0x0010 | 0x0023), "RHA");

        // Pure metadata comparison helper works cross-platform
        let l = SideFileMeta {
            win_attributes: Some(WIN_ATTR_READONLY | WIN_ATTR_ARCHIVE),
            ..Default::default()
        };
        let r_same = SideFileMeta {
            win_attributes: Some(WIN_ATTR_READONLY | WIN_ATTR_ARCHIVE),
            ..Default::default()
        };
        let r_diff = SideFileMeta {
            win_attributes: Some(WIN_ATTR_HIDDEN),
            ..Default::default()
        };
        assert!(compare_win_attributes_meta(&l, &r_same).is_none());
        let note = compare_win_attributes_meta(&l, &r_diff).unwrap();
        assert!(note.contains("RA") && note.contains("H"));
    }

    #[cfg(windows)]
    #[test]
    fn compare_win_attributes_detects_rhsa_differences_on_windows() {
        let tmp = std::env::temp_dir().join(format!(
            "cleardiff_win_attr_cmp_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = crate::ops::delete_path_with_mode(&tmp, true);
        let l = tmp.join("left");
        let r = tmp.join("right");
        std::fs::create_dir_all(&l).unwrap();
        std::fs::create_dir_all(&r).unwrap();

        let lf = l.join("doc.txt");
        let rf = r.join("doc.txt");
        std::fs::write(&lf, b"same body").unwrap();
        std::fs::write(&rf, b"same body").unwrap();

        crate::ops::set_win_attributes(&lf, WIN_ATTR_READONLY | WIN_ATTR_HIDDEN | WIN_ATTR_ARCHIVE)
            .unwrap();
        crate::ops::set_win_attributes(&rf, WIN_ATTR_ARCHIVE).unwrap();

        // With compare_win_attributes = false, identical body compares as Same
        let res_off = compare_folders(&l, &r, &FolderCompareOptions::default()).unwrap();
        let node_off = res_off
            .entries
            .iter()
            .find(|e| e.rel_path == "doc.txt")
            .unwrap();
        assert_eq!(node_off.status, FolderDiffStatus::Same);
        assert!(!node_off.win_attr_diff);
        assert_eq!(
            node_off.left.as_ref().unwrap().win_attributes,
            Some(WIN_ATTR_READONLY | WIN_ATTR_HIDDEN | WIN_ATTR_ARCHIVE)
        );
        assert_eq!(
            node_off.right.as_ref().unwrap().win_attributes,
            Some(WIN_ATTR_ARCHIVE)
        );

        // With compare_win_attributes = true, RHSA mismatch flags Diff and sets win_attr_diff
        let res_on = compare_folders(
            &l,
            &r,
            &FolderCompareOptions {
                compare_win_attributes: true,
                ..Default::default()
            },
        )
        .unwrap();
        let node_on = res_on
            .entries
            .iter()
            .find(|e| e.rel_path == "doc.txt")
            .unwrap();
        assert_eq!(node_on.status, FolderDiffStatus::Diff);
        assert!(node_on.win_attr_diff);
        assert!(!node_on.content_diff);

        // Once attributes match, status returns to Same
        crate::ops::sync_win_attributes(&lf, &rf).unwrap();
        let res_synced = compare_folders(
            &l,
            &r,
            &FolderCompareOptions {
                compare_win_attributes: true,
                ..Default::default()
            },
        )
        .unwrap();
        let node_synced = res_synced
            .entries
            .iter()
            .find(|e| e.rel_path == "doc.txt")
            .unwrap();
        assert_eq!(node_synced.status, FolderDiffStatus::Same);
        assert!(!node_synced.win_attr_diff);

        // Clean up readonly/hidden files safely
        let _ = crate::ops::set_win_attributes(&lf, 0);
        let _ = crate::ops::set_win_attributes(&rf, 0);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
