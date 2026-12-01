use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use cleardiff_core::{
    clean_display_path, decode_bytes, is_archive_path, is_probably_binary, validate_path,
    CoreError, CoreResult,
};
use cleardiff_diff::{diff_texts, TextDiffOptions};
use globset::{Glob, GlobSet, GlobSetBuilder};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum CompareCriteria {
    #[default]
    TimestampSize,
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
}

fn default_ts_tol() -> i64 {
    2
}

impl Default for FolderCompareOptions {
    fn default() -> Self {
        Self {
            criteria: CompareCriteria::TimestampSize,
            timestamp_tolerance_secs: 2,
            include_masks: Vec::new(),
            exclude_masks: vec![
                ".git".into(),
                ".DS_Store".into(),
                "Thumbs.db".into(),
            ],
            ignore_empty_dirs: false,
            follow_symlinks: false,
            max_depth: None,
            text_rules: TextDiffOptions::default(),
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
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SideFileMeta {
    pub full_path: String,
    pub size: u64,
    pub modified_ms: i64,
    pub is_dir: bool,
    pub is_archive_entry: bool,
    pub crc32: Option<u32>,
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
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderCompareStats {
    pub total_items: usize,
    pub same_files: usize,
    pub diff_files: usize,
    pub left_newer_files: usize,
    pub right_newer_files: usize,
    pub left_orphan_files: usize,
    pub right_orphan_files: usize,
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

#[derive(Debug, Clone)]
struct ScannedItem {
    rel_path: String,
    meta: SideFileMeta,
    source_root: PathBuf,
}

fn build_globset(patterns: &[String]) -> Option<GlobSet> {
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

fn scan_directory(
    root: &Path,
    opts: &FolderCompareOptions,
    include_set: Option<&GlobSet>,
    exclude_set: Option<&GlobSet>,
) -> CoreResult<BTreeMap<String, ScannedItem>> {
    if !root.exists() {
        return Err(CoreError::NotFound(root.display().to_string()));
    }
    if is_archive_path(root) {
        return scan_zip_archive(root, include_set, exclude_set);
    }
    if !root.is_dir() {
        return Err(CoreError::InvalidInput(format!(
            "路径不是文件夹或 ZIP 压缩包: {}",
            root.display()
        )));
    }

    let mut map = BTreeMap::new();
    let mut walker = WalkDir::new(root).follow_links(opts.follow_symlinks);
    if let Some(d) = opts.max_depth {
        walker = walker.max_depth(d);
    }

    let it = walker.into_iter().filter_entry(|entry| {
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
        if entry.depth() == 0 {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(root) else {
            continue;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        let is_dir = entry.file_type().is_dir();

        if !is_dir {
            if let Some(inc) = include_set {
                let name = entry.file_name().to_string_lossy();
                if !inc.is_match(&rel_str) && !inc.is_match(name.as_ref()) {
                    continue;
                }
            }
        }

        let meta = entry.metadata().ok();
        let size = meta.as_ref().map(|m| if is_dir { 0 } else { m.len() }).unwrap_or(0);
        let modified_ms = meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);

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
                },
                source_root: root.to_path_buf(),
            },
        );
    }

    Ok(map)
}

fn scan_zip_archive(
    archive_path: &Path,
    include_set: Option<&GlobSet>,
    exclude_set: Option<&GlobSet>,
) -> CoreResult<BTreeMap<String, ScannedItem>> {
    let file = File::open(archive_path)?;
    let mut zip = zip::ZipArchive::new(file)
        .map_err(|e| CoreError::ParseError(format!("无法读取压缩包 {}: {e}", archive_path.display())))?;
    let archive_display = clean_display_path(archive_path);
    let mut map = BTreeMap::new();

    for i in 0..zip.len() {
        let Ok(entry) = zip.by_index(i) else {
            continue;
        };
        let raw_name = entry.name().replace('\\', "/");
        let trimmed = raw_name.trim_matches('/').to_string();
        if trimmed.is_empty() || trimmed.contains("..") {
            continue;
        }
        let is_dir = entry.is_dir();
        if let Some(ex) = exclude_set {
            let file_name = trimmed.rsplit('/').next().unwrap_or(&trimmed);
            if ex.is_match(&trimmed) || ex.is_match(file_name) {
                continue;
            }
        }
        if !is_dir {
            if let Some(inc) = include_set {
                let file_name = trimmed.rsplit('/').next().unwrap_or(&trimmed);
                if !inc.is_match(&trimmed) && !inc.is_match(file_name) {
                    continue;
                }
            }
        }

        // Ensure implicit parent directories exist in the tree
        let parts: Vec<&str> = trimmed.split('/').collect();
        for p_idx in 1..parts.len() {
            let parent_rel = parts[..p_idx].join("/");
            map.entry(parent_rel.clone()).or_insert_with(|| ScannedItem {
                rel_path: parent_rel.clone(),
                meta: SideFileMeta {
                    full_path: format!("{archive_display}!/{parent_rel}"),
                    size: 0,
                    modified_ms: 0,
                    is_dir: true,
                    is_archive_entry: true,
                    crc32: None,
                },
                source_root: archive_path.to_path_buf(),
            });
        }

        let modified_ms = entry
            .last_modified()
            .and_then(|dt| {
                chrono::NaiveDate::from_ymd_opt(
                    i32::from(dt.year()),
                    u32::from(dt.month()),
                    u32::from(dt.day()),
                )
                .and_then(|d| {
                    d.and_hms_opt(
                        u32::from(dt.hour()),
                        u32::from(dt.minute()),
                        u32::from(dt.second()),
                    )
                })
                .map(|ndt| ndt.and_utc().timestamp_millis())
            })
            .unwrap_or(0);

        map.insert(
            trimmed.clone(),
            ScannedItem {
                rel_path: trimmed.clone(),
                meta: SideFileMeta {
                    full_path: format!("{archive_display}!/{trimmed}"),
                    size: if is_dir { 0 } else { entry.size() },
                    modified_ms,
                    is_dir,
                    is_archive_entry: true,
                    crc32: if is_dir { None } else { Some(entry.crc32()) },
                },
                source_root: archive_path.to_path_buf(),
            },
        );
    }

    Ok(map)
}

fn read_item_bytes(item: &ScannedItem) -> CoreResult<Vec<u8>> {
    if item.meta.is_archive_entry {
        crate::ops::read_archive_entry_bytes(&item.source_root, &item.rel_path)
    } else {
        Ok(std::fs::read(&item.meta.full_path)?)
    }
}

fn compute_file_crc32(item: &ScannedItem) -> CoreResult<u32> {
    if let Some(c) = item.meta.crc32 {
        return Ok(c);
    }
    if item.meta.is_archive_entry {
        let bytes = read_item_bytes(item)?;
        return Ok(crc32fast::hash(&bytes));
    }
    let f = File::open(&item.meta.full_path)?;
    let mut reader = BufReader::with_capacity(64 * 1024, f);
    let mut hasher = crc32fast::Hasher::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize())
}

fn compute_file_sha256(item: &ScannedItem) -> CoreResult<[u8; 32]> {
    if item.meta.is_archive_entry {
        let bytes = read_item_bytes(item)?;
        let mut h = Sha256::new();
        h.update(&bytes);
        return Ok(h.finalize().into());
    }
    let f = File::open(&item.meta.full_path)?;
    let mut reader = BufReader::with_capacity(64 * 1024, f);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().into())
}

fn compare_binary_streams(left: &ScannedItem, right: &ScannedItem) -> CoreResult<bool> {
    if left.meta.size != right.meta.size {
        return Ok(false);
    }
    if left.meta.is_archive_entry || right.meta.is_archive_entry {
        return Ok(read_item_bytes(left)? == read_item_bytes(right)?);
    }
    let mut fl = BufReader::with_capacity(64 * 1024, File::open(&left.meta.full_path)?);
    let mut fr = BufReader::with_capacity(64 * 1024, File::open(&right.meta.full_path)?);
    let mut bl = [0u8; 64 * 1024];
    let mut br = [0u8; 64 * 1024];
    loop {
        let nl = fl.read(&mut bl)?;
        let nr = fr.read(&mut br)?;
        if nl != nr || bl[..nl] != br[..nr] {
            return Ok(false);
        }
        if nl == 0 {
            return Ok(true);
        }
    }
}

fn compare_file_pair(
    left: &ScannedItem,
    right: &ScannedItem,
    opts: &FolderCompareOptions,
) -> (FolderDiffStatus, Option<String>) {
    let tol_ms = opts.timestamp_tolerance_secs.max(0) * 1000;
    let delta_ms = left.meta.modified_ms - right.meta.modified_ms;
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
                (FolderDiffStatus::Same, None)
            } else if delta_ms > tol_ms {
                (FolderDiffStatus::LeftNewer, Some("左侧较新".into()))
            } else if delta_ms < -tol_ms {
                (FolderDiffStatus::RightNewer, Some("右侧较新".into()))
            } else {
                (FolderDiffStatus::Diff, Some("文件大小不同".into()))
            }
        }
        CompareCriteria::Binary => match compare_binary_streams(left, right) {
            Ok(true) => (FolderDiffStatus::Same, None),
            Ok(false) => (newer_status, Some("二进制内容不同".into())),
            Err(e) => (FolderDiffStatus::Error, Some(e.to_string())),
        },
        CompareCriteria::Crc32 => {
            if left.meta.size != right.meta.size {
                return (newer_status, Some("大小/CRC 不同".into()));
            }
            match (compute_file_crc32(left), compute_file_crc32(right)) {
                (Ok(cl), Ok(cr)) if cl == cr => (FolderDiffStatus::Same, Some(format!("CRC:{cl:08X}"))),
                (Ok(cl), Ok(cr)) => (
                    newer_status,
                    Some(format!("CRC {cl:08X} ≠ {cr:08X}")),
                ),
                (Err(e), _) | (_, Err(e)) => (FolderDiffStatus::Error, Some(e.to_string())),
            }
        }
        CompareCriteria::Sha256 => {
            if left.meta.size != right.meta.size {
                return (newer_status, Some("大小/SHA-256 不同".into()));
            }
            match (compute_file_sha256(left), compute_file_sha256(right)) {
                (Ok(hl), Ok(hr)) if hl == hr => (FolderDiffStatus::Same, None),
                (Ok(_), Ok(_)) => (newer_status, Some("SHA-256 不同".into())),
                (Err(e), _) | (_, Err(e)) => (FolderDiffStatus::Error, Some(e.to_string())),
            }
        }
        CompareCriteria::RulesBased => {
            // Fall back to binary comparison for files > 16MB or binary files
            if left.meta.size > 16 * 1024 * 1024 || right.meta.size > 16 * 1024 * 1024 {
                return match compare_binary_streams(left, right) {
                    Ok(true) => (FolderDiffStatus::Same, None),
                    Ok(false) => (newer_status, Some("大文件二进制不同".into())),
                    Err(e) => (FolderDiffStatus::Error, Some(e.to_string())),
                };
            }
            match (read_item_bytes(left), read_item_bytes(right)) {
                (Ok(bl), Ok(br)) => {
                    if bl == br {
                        return (FolderDiffStatus::Same, None);
                    }
                    if is_probably_binary(&bl) || is_probably_binary(&br) {
                        return (newer_status, Some("二进制不同".into()));
                    }
                    let (tl, _, _, _) = decode_bytes(&bl, None);
                    let (tr, _, _, _) = decode_bytes(&br, None);
                    let mut fast_opts = opts.text_rules.clone();
                    fast_opts.compute_inline = false;
                    let diff = diff_texts(&tl, &tr, &fast_opts);
                    if diff.stats.total_hunks == 0 {
                        (FolderDiffStatus::Same, Some("按规则一致".into()))
                    } else {
                        (
                            newer_status,
                            Some(format!("{} 处文本差异", diff.stats.total_hunks)),
                        )
                    }
                }
                (Err(e), _) | (_, Err(e)) => (FolderDiffStatus::Error, Some(e.to_string())),
            }
        }
    }
}

pub fn compare_folders(
    left_root: &Path,
    right_root: &Path,
    opts: &FolderCompareOptions,
) -> CoreResult<FolderCompareResult> {
    let started = std::time::Instant::now();
    validate_path(left_root)?;
    validate_path(right_root)?;

    let include_set = build_globset(&opts.include_masks);
    let exclude_set = build_globset(&opts.exclude_masks);

    let (left_res, right_res) = rayon::join(
        || scan_directory(left_root, opts, include_set.as_ref(), exclude_set.as_ref()),
        || scan_directory(right_root, opts, include_set.as_ref(), exclude_set.as_ref()),
    );
    let left_map = left_res?;
    let right_map = right_res?;

    let mut all_keys: BTreeSet<String> = BTreeSet::new();
    for k in left_map.keys() {
        all_keys.insert(k.clone());
    }
    for k in right_map.keys() {
        all_keys.insert(k.clone());
    }

    let key_vec: Vec<String> = all_keys.into_iter().collect();

    // Evaluate every node in parallel via rayon
    let mut nodes: Vec<FolderEntryNode> = key_vec
        .par_iter()
        .map(|rel| {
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
            let is_archive = !is_dir
                && matches!(
                    Path::new(&name)
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(|s| s.to_ascii_lowercase())
                        .as_deref(),
                    Some("zip" | "jar" | "war")
                );

            let (status, detail) = match (l_opt, r_opt) {
                (Some(l), Some(r)) => {
                    if l.meta.is_dir && r.meta.is_dir {
                        (FolderDiffStatus::Same, None)
                    } else if l.meta.is_dir != r.meta.is_dir {
                        (FolderDiffStatus::Diff, Some("类型不同 (文件 vs 文件夹)".into()))
                    } else {
                        compare_file_pair(l, r, opts)
                    }
                }
                (Some(_), None) => (FolderDiffStatus::LeftOrphan, None),
                (None, Some(_)) => (FolderDiffStatus::RightOrphan, None),
                (None, None) => unreachable!(),
            };

            FolderEntryNode {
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
            }
        })
        .collect();

    // Sort directories before files within each parent directory (classic Beyond Compare order)
    nodes.sort_by(|a, b| {
        let a_parts: Vec<&str> = a.rel_path.split('/').collect();
        let b_parts: Vec<&str> = b.rel_path.split('/').collect();
        let min_len = a_parts.len().min(b_parts.len());
        for i in 0..min_len {
            if a_parts[i] != b_parts[i] {
                let a_is_dir_here = (i + 1 < a_parts.len()) || a.is_dir;
                let b_is_dir_here = (i + 1 < b_parts.len()) || b.is_dir;
                return b_is_dir_here
                    .cmp(&a_is_dir_here)
                    .then_with(|| a_parts[i].to_lowercase().cmp(&b_parts[i].to_lowercase()));
            }
        }
        a_parts.len().cmp(&b_parts.len())
    });

    // Bubble up child diff statuses to parent folders so collapsed folders clearly show differences!
    let mut folder_status: BTreeMap<String, FolderDiffStatus> = BTreeMap::new();
    let mut folder_has_files: BTreeSet<String> = BTreeSet::new();
    for node in &nodes {
        if !node.is_dir {
            let mut cur = node.parent_rel.as_str();
            while !cur.is_empty() {
                folder_has_files.insert(cur.to_string());
                let entry = folder_status
                    .entry(cur.to_string())
                    .or_insert(FolderDiffStatus::Same);
                *entry = merge_folder_status(*entry, node.status);
                cur = cur.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
            }
        }
    }

    for node in &mut nodes {
        if node.is_dir && node.left.is_some() && node.right.is_some() {
            if let Some(&agg) = folder_status.get(&node.rel_path) {
                node.status = agg;
            }
        }
    }

    if opts.ignore_empty_dirs {
        nodes.retain(|n| !n.is_dir || folder_has_files.contains(&n.rel_path));
    }

    let mut stats = FolderCompareStats::default();
    for node in &nodes {
        if node.is_dir {
            continue;
        }
        stats.total_items += 1;
        if let Some(l) = &node.left {
            stats.total_left_bytes += l.size;
        }
        if let Some(r) = &node.right {
            stats.total_right_bytes += r.size;
        }
        match node.status {
            FolderDiffStatus::Same => stats.same_files += 1,
            FolderDiffStatus::Diff | FolderDiffStatus::Error => stats.diff_files += 1,
            FolderDiffStatus::LeftNewer => stats.left_newer_files += 1,
            FolderDiffStatus::RightNewer => stats.right_newer_files += 1,
            FolderDiffStatus::LeftOrphan => stats.left_orphan_files += 1,
            FolderDiffStatus::RightOrphan => stats.right_orphan_files += 1,
        }
    }
    stats.elapsed_ms = started.elapsed().as_millis() as u64;

    Ok(FolderCompareResult {
        left_root: clean_display_path(left_root),
        right_root: clean_display_path(right_root),
        left_is_archive: is_archive_path(left_root),
        right_is_archive: is_archive_path(right_root),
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
    let mut rows = String::with_capacity(result.entries.len() * 120);
    for e in &result.entries {
        let indent = e.depth * 18;
        let icon = if e.is_dir { "📁" } else { "📄" };
        let status_label = match e.status {
            FolderDiffStatus::Same => ("same", "相同"),
            FolderDiffStatus::Diff => ("diff", "差异"),
            FolderDiffStatus::LeftNewer => ("lnew", "左侧较新"),
            FolderDiffStatus::RightNewer => ("rnew", "右侧较新"),
            FolderDiffStatus::LeftOrphan => ("lorph", "仅左侧"),
            FolderDiffStatus::RightOrphan => ("rorph", "仅右侧"),
            FolderDiffStatus::Error => ("diff", "错误"),
        };
        let l_size = e
            .left
            .as_ref()
            .map(|m| if m.is_dir { "-".into() } else { format!("{} B", m.size) })
            .unwrap_or_default();
        let r_size = e
            .right
            .as_ref()
            .map(|m| if m.is_dir { "-".into() } else { format!("{} B", m.size) })
            .unwrap_or_default();
        rows.push_str(&format!(
            "<tr class=\"{cls}\"><td style=\"padding-left:{indent}px\">{icon} {name}</td><td>{ls}</td><td class=\"st\">{lbl}</td><td>{rs}</td></tr>\n",
            cls = status_label.0,
            indent = indent + 10,
            icon = icon,
            name = html_esc(&e.name),
            ls = l_size,
            lbl = status_label.1,
            rs = r_size,
        ));
    }

    format!(
        r#"<!DOCTYPE html>
<html lang="zh-CN">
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
  tr.same td.st {{ color: #868a91; }}
</style>
</head>
<body>
<header>
  <h1>ClearDiff 文件夹对比报告 — {title}</h1>
  <div class="meta">
    <span>左侧: {left}</span>
    <span>右侧: {right}</span>
    <span>相同: {same}</span>
    <span>差异/较新: {diff}</span>
    <span>仅左侧: {lo}</span>
    <span>仅右侧: {ro}</span>
  </div>
</header>
<table>
  <thead><tr><th>路径</th><th>左侧大小</th><th>状态</th><th>右侧大小</th></tr></thead>
  <tbody>{rows}</tbody>
</table>
</body>
</html>"#,
        title = html_esc(title),
        left = html_esc(&result.left_root),
        right = html_esc(&result.right_root),
        same = result.stats.same_files,
        diff = result.stats.diff_files + result.stats.left_newer_files + result.stats.right_newer_files,
        lo = result.stats.left_orphan_files,
        ro = result.stats.right_orphan_files,
        rows = rows,
    )
}

fn html_esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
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

fn format_csv_timestamp(ms: i64) -> String {
    if ms <= 0 {
        return String::new();
    }
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S UTC").to_string())
        .unwrap_or_default()
}

/// Exports a folder comparison result as UTF-8 RFC 4180 CSV.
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
            csv_escape(&e.rel_path),
            entry_type,
            status,
            left_size,
            csv_escape(&left_mod),
            right_size,
            csv_escape(&right_mod),
            csv_escape(detail),
        );
    }
    out
}

fn hash_path_sha256_hex(path: &Path) -> CoreResult<String> {
    let file = File::open(path)?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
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

/// Finds identical files under `root` by grouping on file size first, then computing
/// streaming SHA-256 digests in parallel via `rayon`. Returned groups are sorted by
/// wasted bytes (`size * (paths.len() - 1)`) descending.
pub fn find_duplicate_files(root: &Path) -> CoreResult<Vec<DuplicateGroup>> {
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
    for entry in WalkDir::new(root).follow_links(false).into_iter().flatten() {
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

    let candidates: Vec<(u64, PathBuf)> = by_size
        .into_iter()
        .filter(|(_, paths)| paths.len() >= 2)
        .flat_map(|(size, paths)| paths.into_iter().map(move |p| (size, p)))
        .collect();

    let hashed: Vec<((u64, String), String)> = candidates
        .into_par_iter()
        .filter_map(|(size, path)| {
            hash_path_sha256_hex(&path)
                .ok()
                .map(|sha256| ((size, sha256), clean_display_path(&path)))
        })
        .collect();

    let mut by_hash: BTreeMap<(u64, String), Vec<String>> = BTreeMap::new();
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
    fn export_folder_diff_csv_formats_headers_and_escapes_fields() {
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
                    }),
                    right: Some(SideFileMeta {
                        full_path: "/right/docs".into(),
                        size: 0,
                        modified_ms: 0,
                        is_dir: true,
                        is_archive_entry: false,
                        crc32: None,
                    }),
                    detail: None,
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
                    }),
                    right: Some(SideFileMeta {
                        full_path: "/right/docs/report, \"v1\".txt".into(),
                        size: 256,
                        modified_ms: 1_699_000_000_000,
                        is_dir: false,
                        is_archive_entry: false,
                        crc32: None,
                    }),
                    detail: Some("大小, \"不同\"".into()),
                },
                FolderEntryNode {
                    rel_path: "only_right.zip".into(),
                    name: "only_right.zip".into(),
                    parent_rel: String::new(),
                    depth: 0,
                    is_dir: false,
                    is_archive: true,
                    status: FolderDiffStatus::RightOrphan,
                    left: None,
                    right: Some(SideFileMeta {
                        full_path: "/right/only_right.zip".into(),
                        size: 1024,
                        modified_ms: 0,
                        is_dir: false,
                        is_archive_entry: false,
                        crc32: None,
                    }),
                    detail: None,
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
        assert_eq!(lines[3], "only_right.zip,archive,rightOrphan,,,1024,,");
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
}
