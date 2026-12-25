use std::collections::BTreeSet;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use cleardiff_core::{
    clean_display_path, decode_bytes, encode_text, is_archive_path, is_probably_binary,
    split_archive_virtual_path, validate_path, CoreError, CoreResult,
};
use cleardiff_diff::merge_three_way;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::archive::read_archive_entry_bytes;
use crate::compare::{
    build_globset, compare_binary_streams, compare_file_pair, compare_tree_paths, read_item_bytes,
    scan_directory, CompareCriteria, FolderCompareOptions, FolderDiffStatus, ScannedItem,
    SideFileMeta,
};
use crate::ops::{
    batch_delete_files_with_mode, delete_empty_dir_with_mode, resolve_confined_child,
    validate_rel_path,
};

const MAX_MERGE_TEXT_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FolderMergeStatus {
    Unchanged,
    ChangedLeft,
    ChangedRight,
    ChangedBothSame,
    Conflict,
    AddedLeft,
    AddedRight,
    AddedBothSame,
    DeletedLeft,
    DeletedRight,
    DeletedBoth,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FolderMergeAction {
    TakeLeft,
    TakeRight,
    TakeBase,
    Delete,
    MergeText,
    Unresolved,
    Skip,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderMergeEntry {
    pub rel_path: String,
    pub name: String,
    pub parent_rel: String,
    pub depth: usize,
    pub is_dir: bool,
    pub status: FolderMergeStatus,
    pub action: FolderMergeAction,
    pub left: Option<SideFileMeta>,
    pub base: Option<SideFileMeta>,
    pub right: Option<SideFileMeta>,
    pub is_text: bool,
    pub auto_mergeable: Option<bool>,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FolderMergeStats {
    pub total_files: usize,
    pub unchanged: usize,
    pub changed_left: usize,
    pub changed_right: usize,
    pub changed_both_same: usize,
    pub conflicts: usize,
    pub added_left: usize,
    pub added_right: usize,
    pub added_both_same: usize,
    pub deleted_left: usize,
    pub deleted_right: usize,
    pub deleted_both: usize,
    pub auto_mergeable_conflicts: usize,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderMergePlan {
    pub left_root: String,
    pub base_root: String,
    pub right_root: String,
    pub entries: Vec<FolderMergeEntry>,
    pub stats: FolderMergeStats,
    #[serde(default)]
    pub permanent_delete: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderMergeConflict {
    pub rel_path: String,
    pub reason: String,
    pub left_path: Option<String>,
    pub base_path: Option<String>,
    pub right_path: Option<String>,
    pub output_path: String,
    pub is_text: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FolderMergeReport {
    pub output_root: String,
    pub written_files: usize,
    pub auto_merged_files: usize,
    pub deleted_items: usize,
    pub created_dirs: usize,
    pub skipped_items: usize,
    pub bytes_written: u64,
    pub conflicts: Vec<FolderMergeConflict>,
    pub errors: Vec<String>,
}

fn items_content_equal(a: &ScannedItem, b: &ScannedItem, opts: &FolderCompareOptions) -> bool {
    if opts.criteria == CompareCriteria::RulesBased {
        return compare_file_pair(a, b, opts).0 == FolderDiffStatus::Same;
    }
    if a.meta.size != b.meta.size {
        return false;
    }
    compare_binary_streams(a, b).unwrap_or(false)
}

fn sniff_is_text(item: &ScannedItem) -> bool {
    if item.meta.is_dir || item.meta.size > MAX_MERGE_TEXT_BYTES {
        return false;
    }
    if cleardiff_core::document::document_format_of_name(&item.meta.full_path).is_some() {
        return false;
    }
    if item.meta.size == 0 {
        return true;
    }
    if let Some(is_bin) = item.is_binary {
        return !is_bin;
    }
    if item.meta.is_archive_entry {
        return read_item_bytes(item)
            .map(|b| !is_probably_binary(&b))
            .unwrap_or(false);
    }
    let Ok(mut f) = File::open(&item.meta.full_path) else {
        return false;
    };
    let mut buf = [0u8; 8192];
    let Ok(n) = f.read(&mut buf) else {
        return false;
    };
    !is_probably_binary(&buf[..n])
}

fn read_side_bytes(raw_path: &str) -> CoreResult<Vec<u8>> {
    if let Some((arch, inner)) = split_archive_virtual_path(raw_path) {
        return read_archive_entry_bytes(Path::new(arch), inner);
    }
    let p = Path::new(raw_path);
    validate_path(p)?;
    let file = File::open(p)?;
    let mut buf = Vec::new();
    file.take(MAX_MERGE_TEXT_BYTES.saturating_add(1))
        .read_to_end(&mut buf)?;
    if buf.len() as u64 > MAX_MERGE_TEXT_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "{} 超过三方自动文本合并 16MB 上限 / Exceeds 16MB auto text merge limit",
            clean_display_path(p)
        )));
    }
    Ok(buf)
}

fn resolve_merge_side_source(
    root: &Path,
    is_arch: bool,
    safe_rel: &Path,
    rel_str: &str,
) -> CoreResult<std::path::PathBuf> {
    if is_arch {
        Ok(std::path::PathBuf::from(format!(
            "{}!/{}",
            root.display(),
            rel_str
        )))
    } else {
        resolve_confined_child(root, safe_rel)
    }
}

fn classify_entry(
    rel: &str,
    l_opt: Option<&ScannedItem>,
    b_opt: Option<&ScannedItem>,
    r_opt: Option<&ScannedItem>,
    opts: &FolderCompareOptions,
) -> FolderMergeEntry {
    let name = rel.rsplit('/').next().unwrap_or(rel).to_string();
    let parent_rel = rel
        .rsplit_once('/')
        .map(|(p, _)| p.to_string())
        .unwrap_or_default();
    let depth = rel.matches('/').count();

    let any_dir = l_opt.is_some_and(|x| x.meta.is_dir)
        || b_opt.is_some_and(|x| x.meta.is_dir)
        || r_opt.is_some_and(|x| x.meta.is_dir);
    let any_file = l_opt.is_some_and(|x| !x.meta.is_dir)
        || b_opt.is_some_and(|x| !x.meta.is_dir)
        || r_opt.is_some_and(|x| !x.meta.is_dir);

    let left_meta = l_opt.map(|x| x.meta.clone());
    let base_meta = b_opt.map(|x| x.meta.clone());
    let right_meta = r_opt.map(|x| x.meta.clone());

    // Pure directory node (every present side is a directory)
    if any_dir && !any_file {
        let (status, action, detail) = match (l_opt.is_some(), b_opt.is_some(), r_opt.is_some()) {
            (true, true, true) => (
                FolderMergeStatus::Unchanged,
                FolderMergeAction::TakeBase,
                None,
            ),
            (true, false, false) => (
                FolderMergeStatus::AddedLeft,
                FolderMergeAction::TakeLeft,
                Some("左侧新增目录".into()),
            ),
            (false, false, true) => (
                FolderMergeStatus::AddedRight,
                FolderMergeAction::TakeRight,
                Some("右侧新增目录".into()),
            ),
            (true, false, true) => (
                FolderMergeStatus::AddedBothSame,
                FolderMergeAction::TakeLeft,
                Some("两侧同时新增目录".into()),
            ),
            (false, true, true) => (
                FolderMergeStatus::DeletedLeft,
                FolderMergeAction::Delete,
                Some("左侧已删除目录".into()),
            ),
            (true, true, false) => (
                FolderMergeStatus::DeletedRight,
                FolderMergeAction::Delete,
                Some("右侧已删除目录".into()),
            ),
            (false, true, false) => (
                FolderMergeStatus::DeletedBoth,
                FolderMergeAction::Delete,
                Some("两侧均已删除目录".into()),
            ),
            (false, false, false) => unreachable!(),
        };
        return FolderMergeEntry {
            rel_path: rel.to_string(),
            name,
            parent_rel,
            depth,
            is_dir: true,
            status,
            action,
            left: left_meta,
            base: base_meta,
            right: right_meta,
            is_text: false,
            auto_mergeable: None,
            detail,
        };
    }

    // Type mismatch: file on one side, directory on another
    if any_dir && any_file {
        return FolderMergeEntry {
            rel_path: rel.to_string(),
            name,
            parent_rel,
            depth,
            is_dir: false,
            status: FolderMergeStatus::Conflict,
            action: FolderMergeAction::Unresolved,
            left: left_meta,
            base: base_meta,
            right: right_meta,
            is_text: false,
            auto_mergeable: Some(false),
            detail: Some("类型冲突（文件 vs 文件夹）/ Type conflict (file vs folder)".into()),
        };
    }

    // Pure file node across the 3 sides
    let (status, action, is_text, auto_mergeable, detail) = match (l_opt, b_opt, r_opt) {
        (Some(l), Some(b), Some(r)) => {
            let l_eq_b = items_content_equal(l, b, opts);
            let r_eq_b = items_content_equal(r, b, opts);
            if l_eq_b && r_eq_b {
                (
                    FolderMergeStatus::Unchanged,
                    FolderMergeAction::TakeBase,
                    false,
                    None,
                    None,
                )
            } else if !l_eq_b && r_eq_b {
                (
                    FolderMergeStatus::ChangedLeft,
                    FolderMergeAction::TakeLeft,
                    sniff_is_text(l),
                    None,
                    Some("仅左侧修改 / Changed on Left".into()),
                )
            } else if l_eq_b && !r_eq_b {
                (
                    FolderMergeStatus::ChangedRight,
                    FolderMergeAction::TakeRight,
                    sniff_is_text(r),
                    None,
                    Some("仅右侧修改 / Changed on Right".into()),
                )
            } else if items_content_equal(l, r, opts) {
                (
                    FolderMergeStatus::ChangedBothSame,
                    FolderMergeAction::TakeLeft,
                    sniff_is_text(l),
                    None,
                    Some("两侧修改结果一致 / Identical change on both sides".into()),
                )
            } else {
                // Office/PDF/RTF documents must never be auto-merged as plain text; require explicit
                // TakeLeft / TakeRight / TakeBase so structured packages and RTF markup are preserved.
                if cleardiff_core::document::document_format_of_name(rel).is_some() {
                    (
                        FolderMergeStatus::Conflict,
                        FolderMergeAction::Unresolved,
                        false,
                        Some(false),
                        Some("文档格式不支持自动文本合并，请手动选择左侧、右侧或基准 / Document format cannot auto-merge as text; choose Left, Right, or Base".into()),
                    )
                } else {
                    // Both sides modified differently — test whether 3-way text merge succeeds cleanly
                    let can_try_text = l.meta.size <= MAX_MERGE_TEXT_BYTES
                        && b.meta.size <= MAX_MERGE_TEXT_BYTES
                        && r.meta.size <= MAX_MERGE_TEXT_BYTES;
                    if can_try_text {
                        if let (Ok(bl), Ok(bb), Ok(br)) =
                            (read_item_bytes(l), read_item_bytes(b), read_item_bytes(r))
                        {
                            if !is_probably_binary(&bl)
                                && !is_probably_binary(&bb)
                                && !is_probably_binary(&br)
                            {
                                let (tl, _, _, _) = decode_bytes(&bl, None);
                                let (tb, _, _, _) = decode_bytes(&bb, None);
                                let (tr, _, _, _) = decode_bytes(&br, None);
                                let merged = merge_three_way(&tl, &tb, &tr);
                                if merged.conflict_count == 0 {
                                    (
                                        FolderMergeStatus::Conflict,
                                        FolderMergeAction::MergeText,
                                        true,
                                        Some(true),
                                        Some(
                                            "无重叠文本修改，可自动合并 / Auto-mergeable text"
                                                .into(),
                                        ),
                                    )
                                } else {
                                    (
                                        FolderMergeStatus::Conflict,
                                        FolderMergeAction::Unresolved,
                                        true,
                                        Some(false),
                                        Some(format!(
                                            "{} 处文本冲突 / {} text conflict(s)",
                                            merged.conflict_count, merged.conflict_count
                                        )),
                                    )
                                }
                            } else {
                                (
                                    FolderMergeStatus::Conflict,
                                    FolderMergeAction::Unresolved,
                                    false,
                                    Some(false),
                                    Some("二进制文件双方均已修改 / Binary conflict".into()),
                                )
                            }
                        } else {
                            (
                                FolderMergeStatus::Conflict,
                                FolderMergeAction::Unresolved,
                                false,
                                Some(false),
                                Some(
                                    "无法读取文件以检测自动合并 / Read error during conflict check"
                                        .into(),
                                ),
                            )
                        }
                    } else {
                        (
                            FolderMergeStatus::Conflict,
                            FolderMergeAction::Unresolved,
                            false,
                            Some(false),
                            Some("大文件冲突（>16MB）/ Large file conflict".into()),
                        )
                    }
                }
            }
        }
        (Some(l), None, None) => (
            FolderMergeStatus::AddedLeft,
            FolderMergeAction::TakeLeft,
            sniff_is_text(l),
            None,
            Some("仅左侧新增 / Added on Left".into()),
        ),
        (None, None, Some(r)) => (
            FolderMergeStatus::AddedRight,
            FolderMergeAction::TakeRight,
            sniff_is_text(r),
            None,
            Some("仅右侧新增 / Added on Right".into()),
        ),
        (Some(l), None, Some(r)) => {
            if items_content_equal(l, r, opts) {
                (
                    FolderMergeStatus::AddedBothSame,
                    FolderMergeAction::TakeLeft,
                    sniff_is_text(l),
                    None,
                    Some("两侧新增相同文件 / Added identically on both sides".into()),
                )
            } else {
                let is_text = sniff_is_text(l) && sniff_is_text(r);
                (
                    FolderMergeStatus::Conflict,
                    FolderMergeAction::Unresolved,
                    is_text,
                    Some(false),
                    Some("两侧新增内容不同 / Added differently on both sides".into()),
                )
            }
        }
        (None, Some(b), Some(r)) => {
            if items_content_equal(r, b, opts) {
                (
                    FolderMergeStatus::DeletedLeft,
                    FolderMergeAction::Delete,
                    sniff_is_text(r),
                    None,
                    Some("左侧已删除（右侧未改）/ Deleted on Left".into()),
                )
            } else {
                (
                    FolderMergeStatus::Conflict,
                    FolderMergeAction::Unresolved,
                    sniff_is_text(r),
                    Some(false),
                    Some("左侧删除但右侧已修改 / Deleted on Left, modified on Right".into()),
                )
            }
        }
        (Some(l), Some(b), None) => {
            if items_content_equal(l, b, opts) {
                (
                    FolderMergeStatus::DeletedRight,
                    FolderMergeAction::Delete,
                    sniff_is_text(l),
                    None,
                    Some("右侧已删除（左侧未改）/ Deleted on Right".into()),
                )
            } else {
                (
                    FolderMergeStatus::Conflict,
                    FolderMergeAction::Unresolved,
                    sniff_is_text(l),
                    Some(false),
                    Some("右侧删除但左侧已修改 / Deleted on Right, modified on Left".into()),
                )
            }
        }
        (None, Some(b), None) => (
            FolderMergeStatus::DeletedBoth,
            FolderMergeAction::Delete,
            sniff_is_text(b),
            None,
            Some("两侧均已删除 / Deleted on both sides".into()),
        ),
        (None, None, None) => unreachable!(),
    };

    FolderMergeEntry {
        rel_path: rel.to_string(),
        name,
        parent_rel,
        depth,
        is_dir: false,
        status,
        action,
        left: left_meta,
        base: base_meta,
        right: right_meta,
        is_text,
        auto_mergeable,
        detail,
    }
}

/// Performs a 3-way folder comparison against a common `base_root`,
/// classifying every path and assigning safe automatic merge actions where unambiguous.
pub fn compare_folders_three_way(
    left_root: &Path,
    base_root: &Path,
    right_root: &Path,
    opts: &FolderCompareOptions,
) -> CoreResult<FolderMergePlan> {
    let started = std::time::Instant::now();
    validate_path(left_root)?;
    validate_path(base_root)?;
    validate_path(right_root)?;

    let include_set = build_globset(&opts.include_masks);
    let exclude_set = build_globset(&opts.exclude_masks);

    let (left_res, (base_res, right_res)) = rayon::join(
        || scan_directory(left_root, opts, include_set.as_ref(), exclude_set.as_ref()),
        || {
            rayon::join(
                || scan_directory(base_root, opts, include_set.as_ref(), exclude_set.as_ref()),
                || scan_directory(right_root, opts, include_set.as_ref(), exclude_set.as_ref()),
            )
        },
    );
    let left_map = left_res?;
    let base_map = base_res?;
    let right_map = right_res?;

    let mut all_keys: BTreeSet<String> = BTreeSet::new();
    for k in left_map.keys() {
        all_keys.insert(k.clone());
    }
    for k in base_map.keys() {
        all_keys.insert(k.clone());
    }
    for k in right_map.keys() {
        all_keys.insert(k.clone());
    }

    let key_vec: Vec<String> = all_keys.into_iter().collect();
    let mut entries: Vec<FolderMergeEntry> = key_vec
        .par_iter()
        .map(|rel| {
            classify_entry(
                rel,
                left_map.get(rel),
                base_map.get(rel),
                right_map.get(rel),
                opts,
            )
        })
        .collect();

    entries.sort_by(|a, b| compare_tree_paths(&a.rel_path, a.is_dir, &b.rel_path, b.is_dir));

    let mut stats = FolderMergeStats::default();
    for e in &entries {
        if e.is_dir {
            continue;
        }
        stats.total_files += 1;
        match e.status {
            FolderMergeStatus::Unchanged => stats.unchanged += 1,
            FolderMergeStatus::ChangedLeft => stats.changed_left += 1,
            FolderMergeStatus::ChangedRight => stats.changed_right += 1,
            FolderMergeStatus::ChangedBothSame => stats.changed_both_same += 1,
            FolderMergeStatus::Conflict => {
                stats.conflicts += 1;
                if e.auto_mergeable == Some(true) {
                    stats.auto_mergeable_conflicts += 1;
                }
            }
            FolderMergeStatus::AddedLeft => stats.added_left += 1,
            FolderMergeStatus::AddedRight => stats.added_right += 1,
            FolderMergeStatus::AddedBothSame => stats.added_both_same += 1,
            FolderMergeStatus::DeletedLeft => stats.deleted_left += 1,
            FolderMergeStatus::DeletedRight => stats.deleted_right += 1,
            FolderMergeStatus::DeletedBoth => stats.deleted_both += 1,
        }
    }
    stats.elapsed_ms = started.elapsed().as_millis() as u64;

    Ok(FolderMergePlan {
        left_root: clean_display_path(left_root),
        base_root: clean_display_path(base_root),
        right_root: clean_display_path(right_root),
        entries,
        stats,
        permanent_delete: false,
    })
}

/// Executes a 3-way folder merge plan into `output_dir`, writing merged/chosen files,
/// safely deleting removed entries (via Recycle Bin/Trash unless `plan.permanent_delete` is set),
/// and collecting any unresolved conflicts for interactive 3-way text resolution.
pub fn execute_folder_merge(
    plan: &FolderMergePlan,
    output_dir: &Path,
) -> CoreResult<FolderMergeReport> {
    execute_folder_merge_with_options(plan, output_dir, plan.permanent_delete)
}

/// Executes a 3-way folder merge plan into `output_dir` using an explicit server-enforced
/// `permanent_delete` policy, strictly resolving all source and output paths inside their roots.
pub fn execute_folder_merge_with_options(
    plan: &FolderMergePlan,
    output_dir: &Path,
    permanent_delete: bool,
) -> CoreResult<FolderMergeReport> {
    validate_path(output_dir)?;
    let left_root = Path::new(&plan.left_root);
    let base_root = Path::new(&plan.base_root);
    let right_root = Path::new(&plan.right_root);
    validate_path(left_root)?;
    validate_path(base_root)?;
    validate_path(right_root)?;

    let left_is_arch = is_archive_path(left_root);
    let base_is_arch = is_archive_path(base_root);
    let right_is_arch = is_archive_path(right_root);

    let out_str = output_dir.to_string_lossy();
    if split_archive_virtual_path(&out_str).is_some() || is_archive_path(output_dir) {
        return Err(CoreError::PermissionDenied(format!(
            "输出目录不能是压缩包 / Output directory cannot be an archive: {}",
            output_dir.display()
        )));
    }
    if output_dir.exists() && !output_dir.is_dir() {
        return Err(CoreError::InvalidInput(format!(
            "输出路径已存在且不是文件夹 / Output path is not a directory: {}",
            output_dir.display()
        )));
    }
    std::fs::create_dir_all(output_dir)?;

    let mut report = FolderMergeReport {
        output_root: clean_display_path(output_dir),
        ..Default::default()
    };

    let canon_out = std::fs::canonicalize(output_dir).unwrap_or_else(|_| output_dir.to_path_buf());
    let mut file_deletes: Vec<(String, std::path::PathBuf)> = Vec::new();
    let mut dir_deletes: Vec<(&FolderMergeEntry, std::path::PathBuf)> = Vec::new();

    // Pass 1: create directories & copy/merge files
    for entry in &plan.entries {
        let safe_rel = match validate_rel_path(&entry.rel_path) {
            Ok(p) => p,
            Err(e) => {
                report
                    .errors
                    .push(format!("非法路径 {}: {e}", entry.rel_path));
                continue;
            }
        };
        let out_path = match crate::ops::resolve_confined_child_with_canon(
            output_dir,
            &canon_out,
            &safe_rel,
        ) {
            Ok(p) => p,
            Err(e) => {
                report
                    .errors
                    .push(format!("安全拦截 {}: {e}", entry.rel_path));
                continue;
            }
        };

        if entry.is_dir {
            match entry.action {
                FolderMergeAction::TakeLeft
                | FolderMergeAction::TakeRight
                | FolderMergeAction::TakeBase => {
                    if !out_path.exists() {
                        match std::fs::create_dir_all(&out_path) {
                            Ok(()) => report.created_dirs += 1,
                            Err(e) => report
                                .errors
                                .push(format!("创建目录 {}: {e}", entry.rel_path)),
                        }
                    }
                }
                FolderMergeAction::Delete => {
                    dir_deletes.push((entry, out_path));
                }
                FolderMergeAction::Skip | FolderMergeAction::MergeText => {
                    report.skipped_items += 1;
                }
                FolderMergeAction::Unresolved => {
                    report.skipped_items += 1;
                    report.conflicts.push(FolderMergeConflict {
                        rel_path: entry.rel_path.clone(),
                        reason: entry.detail.clone().unwrap_or_else(|| {
                            "目录冲突未解决 / Unresolved folder conflict".into()
                        }),
                        left_path: entry.left.as_ref().map(|m| m.full_path.clone()),
                        base_path: entry.base.as_ref().map(|m| m.full_path.clone()),
                        right_path: entry.right.as_ref().map(|m| m.full_path.clone()),
                        output_path: clean_display_path(&out_path),
                        is_text: false,
                    });
                }
            }
            continue;
        }

        match entry.action {
            FolderMergeAction::TakeLeft => {
                if entry.left.is_some() {
                    match resolve_merge_side_source(
                        left_root,
                        left_is_arch,
                        &safe_rel,
                        &entry.rel_path,
                    )
                    .and_then(|src| crate::ops::copy_path_bulk(&src, &out_path))
                    {
                        Ok(bytes) => {
                            report.written_files += 1;
                            report.bytes_written += bytes;
                        }
                        Err(e) => report
                            .errors
                            .push(format!("采用左侧 {}: {e}", entry.rel_path)),
                    }
                } else {
                    report
                        .errors
                        .push(format!("采用左侧失败（左侧缺失）: {}", entry.rel_path));
                }
            }
            FolderMergeAction::TakeRight => {
                if entry.right.is_some() {
                    match resolve_merge_side_source(
                        right_root,
                        right_is_arch,
                        &safe_rel,
                        &entry.rel_path,
                    )
                    .and_then(|src| crate::ops::copy_path_bulk(&src, &out_path))
                    {
                        Ok(bytes) => {
                            report.written_files += 1;
                            report.bytes_written += bytes;
                        }
                        Err(e) => report
                            .errors
                            .push(format!("采用右侧 {}: {e}", entry.rel_path)),
                    }
                } else {
                    report
                        .errors
                        .push(format!("采用右侧失败（右侧缺失）: {}", entry.rel_path));
                }
            }
            FolderMergeAction::TakeBase => {
                if entry.base.is_some() {
                    match resolve_merge_side_source(
                        base_root,
                        base_is_arch,
                        &safe_rel,
                        &entry.rel_path,
                    )
                    .and_then(|src| crate::ops::copy_path_bulk(&src, &out_path))
                    {
                        Ok(bytes) => {
                            report.written_files += 1;
                            report.bytes_written += bytes;
                        }
                        Err(e) => report
                            .errors
                            .push(format!("采用基准 {}: {e}", entry.rel_path)),
                    }
                } else {
                    report
                        .errors
                        .push(format!("采用基准失败（基准缺失）: {}", entry.rel_path));
                }
            }
            FolderMergeAction::MergeText => {
                if cleardiff_core::document::document_format_of_name(&entry.rel_path).is_some() {
                    report.skipped_items += 1;
                    report.conflicts.push(FolderMergeConflict {
                        rel_path: entry.rel_path.clone(),
                        reason: "文档格式不支持自动文本合并，请手动选择左侧、右侧或基准 / Document format cannot auto-merge as text; choose Left, Right, or Base".into(),
                        left_path: entry.left.as_ref().map(|m| m.full_path.clone()),
                        base_path: entry.base.as_ref().map(|m| m.full_path.clone()),
                        right_path: entry.right.as_ref().map(|m| m.full_path.clone()),
                        output_path: clean_display_path(&out_path),
                        is_text: false,
                    });
                    continue;
                }
                let left_bytes = if entry.left.is_some() {
                    resolve_merge_side_source(left_root, left_is_arch, &safe_rel, &entry.rel_path)
                        .and_then(|p| read_side_bytes(&p.to_string_lossy()))
                } else {
                    Ok(Vec::new())
                };
                let base_bytes = if entry.base.is_some() {
                    resolve_merge_side_source(base_root, base_is_arch, &safe_rel, &entry.rel_path)
                        .and_then(|p| read_side_bytes(&p.to_string_lossy()))
                } else {
                    Ok(Vec::new())
                };
                let right_bytes = if entry.right.is_some() {
                    resolve_merge_side_source(right_root, right_is_arch, &safe_rel, &entry.rel_path)
                        .and_then(|p| read_side_bytes(&p.to_string_lossy()))
                } else {
                    Ok(Vec::new())
                };
                match (left_bytes, base_bytes, right_bytes) {
                    (Ok(bl), Ok(bb), Ok(br)) => {
                        let (tl, enc, bom, eol) = decode_bytes(&bl, None);
                        let (tb, _, _, _) = decode_bytes(&bb, None);
                        let (tr, _, _, _) = decode_bytes(&br, None);
                        let merged = merge_three_way(&tl, &tb, &tr);
                        if merged.conflict_count > 0 {
                            report.skipped_items += 1;
                            report.conflicts.push(FolderMergeConflict {
                                rel_path: entry.rel_path.clone(),
                                reason: format!(
                                    "自动文本合并存在 {} 处冲突 / {} text merge conflict(s)",
                                    merged.conflict_count, merged.conflict_count
                                ),
                                left_path: entry.left.as_ref().map(|m| m.full_path.clone()),
                                base_path: entry.base.as_ref().map(|m| m.full_path.clone()),
                                right_path: entry.right.as_ref().map(|m| m.full_path.clone()),
                                output_path: clean_display_path(&out_path),
                                is_text: true,
                            });
                        } else {
                            let encoded = encode_text(&merged.merged_text, &enc, eol.as_str(), bom);
                            match cleardiff_core::atomic_write_bytes(&out_path, &encoded) {
                                Ok(()) => {
                                    report.written_files += 1;
                                    report.auto_merged_files += 1;
                                    report.bytes_written += encoded.len() as u64;
                                }
                                Err(e) => report
                                    .errors
                                    .push(format!("写入自动合并 {}: {e}", entry.rel_path)),
                            }
                        }
                    }
                    (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => {
                        report
                            .errors
                            .push(format!("读取合并源文件 {}: {e}", entry.rel_path));
                    }
                }
            }
            FolderMergeAction::Delete => {
                file_deletes.push((entry.rel_path.clone(), out_path));
            }
            FolderMergeAction::Unresolved => {
                report.skipped_items += 1;
                report.conflicts.push(FolderMergeConflict {
                    rel_path: entry.rel_path.clone(),
                    reason: entry
                        .detail
                        .clone()
                        .unwrap_or_else(|| "冲突未解决 / Unresolved conflict".into()),
                    left_path: entry.left.as_ref().map(|m| m.full_path.clone()),
                    base_path: entry.base.as_ref().map(|m| m.full_path.clone()),
                    right_path: entry.right.as_ref().map(|m| m.full_path.clone()),
                    output_path: clean_display_path(&out_path),
                    is_text: entry.is_text,
                });
            }
            FolderMergeAction::Skip => {
                report.skipped_items += 1;
            }
        }
    }

    // Pass 2: delete files from output (batched Recycle Bin delete when !permanent_delete)
    let (del_cnt, skip_cnt, del_errs) =
        batch_delete_files_with_mode(&file_deletes, permanent_delete);
    report.deleted_items += del_cnt;
    report.skipped_items += skip_cnt;
    report.errors.extend(del_errs);

    // Pass 3: remove directories deepest-first, ONLY if empty
    dir_deletes.sort_by_key(|(entry, _)| std::cmp::Reverse(entry.rel_path.len()));
    for (entry, out_path) in dir_deletes {
        match delete_empty_dir_with_mode(&out_path, permanent_delete) {
            Ok(true) => report.deleted_items += 1,
            Ok(false) => report.skipped_items += 1,
            Err(e) => report
                .errors
                .push(format!("删除目录 {}: {e}", entry.rel_path)),
        }
    }

    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_temp(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cleardiff_merge_{tag}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn three_way_folder_merge_classifies_auto_merges_and_reports_conflicts() {
        let tmp = make_temp("full");
        let left = tmp.join("left");
        let base = tmp.join("base");
        let right = tmp.join("right");
        let out = tmp.join("out");
        for d in [&left, &base, &right] {
            std::fs::create_dir_all(d.join("sub")).unwrap();
        }

        // 1. Unchanged
        for d in [&left, &base, &right] {
            std::fs::write(d.join("unchanged.txt"), "same\n").unwrap();
        }
        // 2. Changed left only
        std::fs::write(base.join("left_mod.txt"), "v1\n").unwrap();
        std::fs::write(right.join("left_mod.txt"), "v1\n").unwrap();
        std::fs::write(left.join("left_mod.txt"), "v2-left\n").unwrap();
        // 3. Changed right only
        std::fs::write(base.join("right_mod.txt"), "v1\n").unwrap();
        std::fs::write(left.join("right_mod.txt"), "v1\n").unwrap();
        std::fs::write(right.join("right_mod.txt"), "v2-right\n").unwrap();
        // 4. Changed both same
        std::fs::write(base.join("both_same.txt"), "v1\n").unwrap();
        std::fs::write(left.join("both_same.txt"), "v2-both\n").unwrap();
        std::fs::write(right.join("both_same.txt"), "v2-both\n").unwrap();
        // 5. Non-overlapping text conflict -> auto-mergeable!
        std::fs::write(base.join("auto.txt"), "line1\nline2\nline3\nline4\n").unwrap();
        std::fs::write(left.join("auto.txt"), "LEFT1\nline2\nline3\nline4\n").unwrap();
        std::fs::write(right.join("auto.txt"), "line1\nline2\nline3\nRIGHT4\n").unwrap();
        // 6. Overlapping text conflict -> unresolved!
        std::fs::write(base.join("conflict.txt"), "alpha\nbeta\n").unwrap();
        std::fs::write(left.join("conflict.txt"), "LEFT\nbeta\n").unwrap();
        std::fs::write(right.join("conflict.txt"), "RIGHT\nbeta\n").unwrap();
        // 7. Added left & added right & added both same
        std::fs::write(left.join("sub/add_l.txt"), "new-l").unwrap();
        std::fs::write(right.join("sub/add_r.txt"), "new-r").unwrap();
        std::fs::write(left.join("add_both.txt"), "same-new").unwrap();
        std::fs::write(right.join("add_both.txt"), "same-new").unwrap();
        // 8. Deleted on left (unchanged on right) & delete-vs-modify conflict
        std::fs::write(base.join("del_l.txt"), "old").unwrap();
        std::fs::write(right.join("del_l.txt"), "old").unwrap();
        std::fs::write(base.join("del_conflict.txt"), "base-val").unwrap();
        std::fs::write(right.join("del_conflict.txt"), "right-edited").unwrap();

        let mut plan =
            compare_folders_three_way(&left, &base, &right, &FolderCompareOptions::default())
                .unwrap();
        plan.permanent_delete = true;

        assert_eq!(plan.stats.unchanged, 1);
        assert_eq!(plan.stats.changed_left, 1);
        assert_eq!(plan.stats.changed_right, 1);
        assert_eq!(plan.stats.changed_both_same, 1);
        assert_eq!(plan.stats.added_left, 1);
        assert_eq!(plan.stats.added_right, 1);
        assert_eq!(plan.stats.added_both_same, 1);
        assert_eq!(plan.stats.deleted_left, 1);
        assert_eq!(plan.stats.conflicts, 3); // auto.txt, conflict.txt, del_conflict.txt
        assert_eq!(plan.stats.auto_mergeable_conflicts, 1); // auto.txt

        let auto_e = plan
            .entries
            .iter()
            .find(|e| e.rel_path == "auto.txt")
            .unwrap();
        assert_eq!(auto_e.status, FolderMergeStatus::Conflict);
        assert_eq!(auto_e.action, FolderMergeAction::MergeText);
        assert_eq!(auto_e.auto_mergeable, Some(true));

        let conf_e = plan
            .entries
            .iter()
            .find(|e| e.rel_path == "conflict.txt")
            .unwrap();
        assert_eq!(conf_e.action, FolderMergeAction::Unresolved);
        assert!(conf_e.is_text);

        // Pre-seed output with `del_l.txt` to verify deletion removes it cleanly
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("del_l.txt"), "old").unwrap();

        let report = execute_folder_merge(&plan, &out).unwrap();
        assert!(report.errors.is_empty(), "errors: {:?}", report.errors);
        assert_eq!(report.auto_merged_files, 1);
        assert_eq!(report.deleted_items, 1);
        assert_eq!(report.conflicts.len(), 2); // conflict.txt + del_conflict.txt

        assert_eq!(
            std::fs::read_to_string(out.join("unchanged.txt")).unwrap(),
            "same\n"
        );
        assert_eq!(
            std::fs::read_to_string(out.join("left_mod.txt")).unwrap(),
            "v2-left\n"
        );
        assert_eq!(
            std::fs::read_to_string(out.join("right_mod.txt")).unwrap(),
            "v2-right\n"
        );
        assert_eq!(
            std::fs::read_to_string(out.join("both_same.txt")).unwrap(),
            "v2-both\n"
        );
        assert_eq!(
            std::fs::read_to_string(out.join("auto.txt")).unwrap(),
            "LEFT1\nline2\nline3\nRIGHT4\n"
        );
        assert_eq!(
            std::fs::read_to_string(out.join("sub/add_l.txt")).unwrap(),
            "new-l"
        );
        assert_eq!(
            std::fs::read_to_string(out.join("sub/add_r.txt")).unwrap(),
            "new-r"
        );
        assert!(!out.join("del_l.txt").exists());
        assert!(!out.join("conflict.txt").exists());

        // Verify user override (TakeRight on conflict.txt) writes right version cleanly
        for e in &mut plan.entries {
            if e.rel_path == "conflict.txt" {
                e.action = FolderMergeAction::TakeRight;
            }
        }
        let report2 = execute_folder_merge(&plan, &out).unwrap();
        assert_eq!(report2.conflicts.len(), 1);
        assert_eq!(
            std::fs::read_to_string(out.join("conflict.txt")).unwrap(),
            "RIGHT\nbeta\n"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn in_place_merge_into_left_preserves_files_and_rejects_bad_rel_paths() {
        let tmp = make_temp("inplace");
        let left = tmp.join("left");
        let base = tmp.join("base");
        let right = tmp.join("right");
        for d in [&left, &base, &right] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(left.join("mine.txt"), "keep-me").unwrap();
        std::fs::write(base.join("shared.txt"), "v1").unwrap();
        std::fs::write(left.join("shared.txt"), "v1").unwrap();
        std::fs::write(right.join("shared.txt"), "v2-from-right").unwrap();

        let mut plan =
            compare_folders_three_way(&left, &base, &right, &FolderCompareOptions::default())
                .unwrap();
        plan.permanent_delete = true;
        // Inject traversal entry to ensure execute_folder_merge rejects it
        plan.entries.push(FolderMergeEntry {
            rel_path: "../escape.txt".into(),
            name: "escape.txt".into(),
            parent_rel: String::new(),
            depth: 0,
            is_dir: false,
            status: FolderMergeStatus::DeletedBoth,
            action: FolderMergeAction::Delete,
            left: None,
            base: None,
            right: None,
            is_text: false,
            auto_mergeable: None,
            detail: None,
        });

        let report = execute_folder_merge(&plan, &left).unwrap();
        assert_eq!(report.errors.len(), 1);
        assert_eq!(
            std::fs::read_to_string(left.join("mine.txt")).unwrap(),
            "keep-me"
        );
        assert_eq!(
            std::fs::read_to_string(left.join("shared.txt")).unwrap(),
            "v2-from-right"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn document_formats_are_excluded_from_auto_text_three_way_merge() {
        let tmp = make_temp("doc_no_automerge");
        let left = tmp.join("left");
        let base = tmp.join("base");
        let right = tmp.join("right");
        let out = tmp.join("out");
        for d in [&left, &base, &right] {
            std::fs::create_dir_all(d).unwrap();
        }
        // RTF is plain ASCII, so naive binary sniffing would treat it as auto-mergeable text!
        std::fs::write(base.join("memo.rtf"), "{\\rtf1\nline1\nline2\nline3\n}\n").unwrap();
        std::fs::write(left.join("memo.rtf"), "{\\rtf1\nLEFT1\nline2\nline3\n}\n").unwrap();
        std::fs::write(right.join("memo.rtf"), "{\\rtf1\nline1\nline2\nRIGHT3\n}\n").unwrap();

        let mut plan =
            compare_folders_three_way(&left, &base, &right, &FolderCompareOptions::default())
                .unwrap();
        let rtf_entry = plan
            .entries
            .iter()
            .find(|e| e.rel_path == "memo.rtf")
            .unwrap();
        assert_eq!(rtf_entry.status, FolderMergeStatus::Conflict);
        assert_eq!(rtf_entry.action, FolderMergeAction::Unresolved);
        assert!(!rtf_entry.is_text);
        assert_eq!(rtf_entry.auto_mergeable, Some(false));
        assert_eq!(plan.stats.auto_mergeable_conflicts, 0);

        // Even if a caller forces MergeText on a document format, execution must refuse it.
        for e in &mut plan.entries {
            if e.rel_path == "memo.rtf" {
                e.action = FolderMergeAction::MergeText;
            }
        }
        let report = execute_folder_merge(&plan, &out).unwrap();
        assert_eq!(report.auto_merged_files, 0);
        assert_eq!(report.conflicts.len(), 1);
        assert!(!out.join("memo.rtf").exists());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
