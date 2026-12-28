use std::path::{Path, PathBuf};

use cleardiff_core::{is_archive_path, resolve_user_path, validate_path, CoreError, CoreResult};
use serde::{Deserialize, Serialize};

use crate::compare::{FolderCompareResult, FolderDiffStatus};
use crate::ops::{
    batch_delete_files_with_mode, copy_path_bulk, delete_empty_dir_with_mode,
    is_symlink_or_reparse, resolve_confined_child_with_canon, validate_rel_path,
};
use rayon::prelude::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum SyncPreset {
    #[default]
    UpdateLeftToRight,
    UpdateRightToLeft,
    MirrorLeftToRight,
    MirrorRightToLeft,
    TwoWayUpdate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SyncActionKind {
    CopyLeftToRight,
    CopyRightToLeft,
    DeleteLeft,
    DeleteRight,
    Conflict,
    Skip,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncActionItem {
    pub rel_path: String,
    pub is_dir: bool,
    pub action: SyncActionKind,
    pub enabled: bool,
    pub size: u64,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncPlan {
    pub preset: SyncPreset,
    pub left_root: String,
    pub right_root: String,
    pub items: Vec<SyncActionItem>,
    pub copy_to_right_count: usize,
    pub copy_to_left_count: usize,
    pub delete_left_count: usize,
    pub delete_right_count: usize,
    pub conflict_count: usize,
    pub total_transfer_bytes: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SyncOptions {
    pub permanent_delete: bool,
    /// Optional backup root directory; before overwriting or deleting any existing destination
    /// file, ClearDiff copies the old file to `<backup_dir>/<YYYYMMDD-HHMMSS>/<rel_path>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_dir: Option<String>,
    /// On Unix platforms, mirror POSIX file permission / executable bits after syncing.
    #[serde(default)]
    pub sync_permissions: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SyncExecutionReport {
    pub copied_files: usize,
    pub deleted_items: usize,
    pub skipped_items: usize,
    pub bytes_transferred: u64,
    #[serde(default)]
    pub backed_up_count: usize,
    pub errors: Vec<String>,
}

/// Alias matching callers referencing `SyncExecutionResult`.
pub type SyncExecutionResult = SyncExecutionReport;

pub fn plan_folder_sync(compare: &FolderCompareResult, preset: SyncPreset) -> SyncPlan {
    let mut items = Vec::new();
    let mut copy_to_right_count = 0usize;
    let mut copy_to_left_count = 0usize;
    let mut delete_left_count = 0usize;
    let mut delete_right_count = 0usize;
    let mut conflict_count = 0usize;
    let mut total_transfer_bytes = 0u64;

    for entry in &compare.entries {
        if entry.manually_ignored {
            continue;
        }
        // Detect file-vs-directory type collisions and flag them as Conflict instead of
        // attempting invalid file-into-dir overwrites or destructive dir deletions.
        if let (Some(l), Some(r)) = (&entry.left, &entry.right) {
            if l.is_dir != r.is_dir {
                conflict_count += 1;
                items.push(SyncActionItem {
                    rel_path: entry.rel_path.clone(),
                    is_dir: false,
                    action: SyncActionKind::Conflict,
                    enabled: false,
                    size: l.size.max(r.size),
                    reason: "类型冲突（文件 vs 文件夹）/ Type conflict (file vs folder)".into(),
                });
                continue;
            }
        }

        if entry.is_dir {
            // Handle orphan directories for mirror modes (removed ONLY if empty at execution time)
            match (preset, entry.status) {
                (SyncPreset::MirrorLeftToRight, FolderDiffStatus::RightOrphan) => {
                    delete_right_count += 1;
                    items.push(SyncActionItem {
                        rel_path: entry.rel_path.clone(),
                        is_dir: true,
                        action: SyncActionKind::DeleteRight,
                        enabled: true,
                        size: 0,
                        reason: "右侧空目录（镜像清理）/ Extra right folder (mirror cleanup)"
                            .into(),
                    });
                }
                (SyncPreset::MirrorRightToLeft, FolderDiffStatus::LeftOrphan) => {
                    delete_left_count += 1;
                    items.push(SyncActionItem {
                        rel_path: entry.rel_path.clone(),
                        is_dir: true,
                        action: SyncActionKind::DeleteLeft,
                        enabled: true,
                        size: 0,
                        reason: "左侧空目录（镜像清理）/ Extra left folder (mirror cleanup)".into(),
                    });
                }
                _ => {}
            }
            continue;
        }

        let l_size = entry.left.as_ref().map(|m| m.size).unwrap_or(0);
        let r_size = entry.right.as_ref().map(|m| m.size).unwrap_or(0);

        // Normalize `Renamed` back to its single-side presence so sync never drops moved files
        let effective_status = match entry.status {
            FolderDiffStatus::Renamed => {
                if entry.left.is_some() {
                    FolderDiffStatus::LeftOrphan
                } else {
                    FolderDiffStatus::RightOrphan
                }
            }
            other => other,
        };

        let decision = match (preset, effective_status) {
            (_, FolderDiffStatus::Same) => None,

            (SyncPreset::UpdateLeftToRight, FolderDiffStatus::LeftOrphan) => Some((
                SyncActionKind::CopyLeftToRight,
                l_size,
                "仅左侧存在 → 复制到右侧",
            )),
            (SyncPreset::UpdateLeftToRight, FolderDiffStatus::LeftNewer) => Some((
                SyncActionKind::CopyLeftToRight,
                l_size,
                "左侧较新 → 覆盖右侧",
            )),
            (SyncPreset::UpdateLeftToRight, FolderDiffStatus::Diff) => Some((
                SyncActionKind::CopyLeftToRight,
                l_size,
                "内容不同 → 以左侧更新右侧",
            )),

            (SyncPreset::UpdateRightToLeft, FolderDiffStatus::RightOrphan) => Some((
                SyncActionKind::CopyRightToLeft,
                r_size,
                "仅右侧存在 → 复制到左侧",
            )),
            (SyncPreset::UpdateRightToLeft, FolderDiffStatus::RightNewer) => Some((
                SyncActionKind::CopyRightToLeft,
                r_size,
                "右侧较新 → 覆盖左侧",
            )),
            (SyncPreset::UpdateRightToLeft, FolderDiffStatus::Diff) => Some((
                SyncActionKind::CopyRightToLeft,
                r_size,
                "内容不同 → 以右侧更新左侧",
            )),

            (SyncPreset::MirrorLeftToRight, FolderDiffStatus::LeftOrphan) => Some((
                SyncActionKind::CopyLeftToRight,
                l_size,
                "镜像新增 → 复制到右侧",
            )),
            (
                SyncPreset::MirrorLeftToRight,
                FolderDiffStatus::LeftNewer | FolderDiffStatus::RightNewer | FolderDiffStatus::Diff,
            ) => Some((
                SyncActionKind::CopyLeftToRight,
                l_size,
                "镜像覆盖 → 与左侧保持一致",
            )),
            (SyncPreset::MirrorLeftToRight, FolderDiffStatus::RightOrphan) => Some((
                SyncActionKind::DeleteRight,
                r_size,
                "镜像清理 → 删除右侧多余文件",
            )),

            (SyncPreset::MirrorRightToLeft, FolderDiffStatus::RightOrphan) => Some((
                SyncActionKind::CopyRightToLeft,
                r_size,
                "镜像新增 → 复制到左侧",
            )),
            (
                SyncPreset::MirrorRightToLeft,
                FolderDiffStatus::LeftNewer | FolderDiffStatus::RightNewer | FolderDiffStatus::Diff,
            ) => Some((
                SyncActionKind::CopyRightToLeft,
                r_size,
                "镜像覆盖 → 与右侧保持一致",
            )),
            (SyncPreset::MirrorRightToLeft, FolderDiffStatus::LeftOrphan) => Some((
                SyncActionKind::DeleteLeft,
                l_size,
                "镜像清理 → 删除左侧多余文件",
            )),

            (
                SyncPreset::TwoWayUpdate,
                FolderDiffStatus::LeftOrphan | FolderDiffStatus::LeftNewer,
            ) => Some((
                SyncActionKind::CopyLeftToRight,
                l_size,
                "双向同步 → 左侧较新复制到右侧",
            )),
            (
                SyncPreset::TwoWayUpdate,
                FolderDiffStatus::RightOrphan | FolderDiffStatus::RightNewer,
            ) => Some((
                SyncActionKind::CopyRightToLeft,
                r_size,
                "双向同步 → 右侧较新复制到左侧",
            )),
            (SyncPreset::TwoWayUpdate, FolderDiffStatus::Diff) => Some((
                SyncActionKind::Conflict,
                l_size.max(r_size),
                "时间戳相近但内容不同（冲突）",
            )),
            _ => None,
        };

        if let Some((action, size, reason)) = decision {
            match action {
                SyncActionKind::CopyLeftToRight => {
                    copy_to_right_count += 1;
                    total_transfer_bytes += size;
                }
                SyncActionKind::CopyRightToLeft => {
                    copy_to_left_count += 1;
                    total_transfer_bytes += size;
                }
                SyncActionKind::DeleteLeft => delete_left_count += 1,
                SyncActionKind::DeleteRight => delete_right_count += 1,
                SyncActionKind::Conflict => conflict_count += 1,
                SyncActionKind::Skip => {}
            }
            items.push(SyncActionItem {
                rel_path: entry.rel_path.clone(),
                is_dir: false,
                action,
                enabled: action != SyncActionKind::Conflict,
                size,
                reason: reason.to_string(),
            });
        }
    }

    SyncPlan {
        preset,
        left_root: compare.left_root.clone(),
        right_root: compare.right_root.clone(),
        items,
        copy_to_right_count,
        copy_to_left_count,
        delete_left_count,
        delete_right_count,
        conflict_count,
        total_transfer_bytes,
    }
}

#[cfg(unix)]
fn mirror_posix_permissions(src: &Path, dst: &Path) -> CoreResult<()> {
    use std::os::unix::fs::PermissionsExt;
    let src_meta = std::fs::symlink_metadata(src)?;
    if src_meta.file_type().is_symlink() || !src_meta.is_file() {
        return Ok(());
    }
    let src_mode = src_meta.permissions().mode() & 0o7777;
    let mut dst_perms = std::fs::metadata(dst)?.permissions();
    if (dst_perms.mode() & 0o7777) != src_mode {
        dst_perms.set_mode(src_mode);
        std::fs::set_permissions(dst, dst_perms)?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn mirror_posix_permissions(_src: &Path, _dst: &Path) -> CoreResult<()> {
    Ok(())
}

fn prepare_backup_session_root(raw_backup_dir: Option<&str>) -> CoreResult<Option<PathBuf>> {
    let Some(raw) = raw_backup_dir.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if cleardiff_core::split_archive_virtual_path(raw).is_some() {
        return Err(CoreError::PermissionDenied(format!(
            "备份目录不能是虚拟压缩包路径 / Backup directory cannot be an archive virtual path: {raw}"
        )));
    }
    let root = resolve_user_path(raw)?;
    if is_archive_path(&root) || cleardiff_core::is_snapshot_path(&root) {
        return Err(CoreError::PermissionDenied(format!(
            "备份目录不能指向压缩包或快照文件 / Backup directory cannot be an archive file: {}",
            root.display()
        )));
    }
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    Ok(Some(root.join(stamp)))
}

fn backup_existing_file(
    target: &Path,
    safe_rel: &Path,
    session_backup_root: &Path,
) -> CoreResult<bool> {
    let meta = match std::fs::symlink_metadata(target) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(CoreError::Io(e)),
    };
    if is_symlink_or_reparse(&meta) || !meta.is_file() {
        return Ok(false);
    }
    std::fs::create_dir_all(session_backup_root)?;
    let canon_backup = std::fs::canonicalize(session_backup_root)
        .unwrap_or_else(|_| session_backup_root.to_path_buf());
    let backup_dst =
        resolve_confined_child_with_canon(session_backup_root, &canon_backup, safe_rel)?;
    validate_path(&backup_dst)?;
    if let Some(parent) = backup_dst.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    copy_path_bulk(target, &backup_dst)?;
    Ok(true)
}

/// Executes a folder sync plan with safe deletion (OS Recycle Bin / Trash) by default.
pub fn execute_folder_sync(
    left_root: &Path,
    right_root: &Path,
    items: &[SyncActionItem],
) -> CoreResult<SyncExecutionReport> {
    execute_folder_sync_with_options(left_root, right_root, items, false)
}

/// Executes a folder sync plan, controlling whether deletions go to the OS Recycle Bin / Trash
/// (`permanent_delete = false`) or are permanently removed (`permanent_delete = true`).
///
/// Safety guarantees:
/// - Every `item.rel_path` is strictly validated as a non-empty relative path with only normal components.
/// - Directory deletions only remove **empty** directories so filtered-out or unchecked child files
///   are never silently destroyed.
pub fn execute_folder_sync_with_options(
    left_root: &Path,
    right_root: &Path,
    items: &[SyncActionItem],
    permanent_delete: bool,
) -> CoreResult<SyncExecutionReport> {
    execute_folder_sync_with_config(
        left_root,
        right_root,
        items,
        &SyncOptions {
            permanent_delete,
            ..Default::default()
        },
    )
}

/// Executes a folder sync plan with full [`SyncOptions`] including backup-on-overwrite/delete
/// (`backup_dir`) and Unix POSIX permission mirroring (`sync_permissions`).
pub fn execute_folder_sync_with_config(
    left_root: &Path,
    right_root: &Path,
    items: &[SyncActionItem],
    options: &SyncOptions,
) -> CoreResult<SyncExecutionReport> {
    validate_path(left_root)?;
    validate_path(right_root)?;
    let backup_session_root = prepare_backup_session_root(options.backup_dir.as_deref())?;

    let left_is_arch = is_archive_path(left_root) || cleardiff_core::is_snapshot_path(left_root);
    let right_is_arch = is_archive_path(right_root) || cleardiff_core::is_snapshot_path(right_root);
    let canon_left = if left_is_arch {
        left_root.to_path_buf()
    } else {
        std::fs::canonicalize(left_root).unwrap_or_else(|_| left_root.to_path_buf())
    };
    let canon_right = if right_is_arch {
        right_root.to_path_buf()
    } else {
        std::fs::canonicalize(right_root).unwrap_or_else(|_| right_root.to_path_buf())
    };

    let mut report = SyncExecutionReport::default();

    struct CopyJob {
        dir_lbl: &'static str,
        rel: String,
        safe_rel: PathBuf,
        src: PathBuf,
        dst: PathBuf,
        can_sync_perm: bool,
    }

    // Perform copies first (batched & parallelized for non-archive targets without per-file fsync),
    // then file deletions, then empty-directory removals (deepest first).
    let mut copy_jobs: Vec<CopyJob> = Vec::new();
    let mut file_deletes: Vec<(&SyncActionItem, PathBuf, PathBuf)> = Vec::new();
    let mut dir_deletes: Vec<(&SyncActionItem, PathBuf)> = Vec::new();

    for item in items {
        if !item.enabled || matches!(item.action, SyncActionKind::Skip | SyncActionKind::Conflict) {
            report.skipped_items += 1;
            continue;
        }
        let safe_rel = match validate_rel_path(&item.rel_path) {
            Ok(p) => p,
            Err(e) => {
                report
                    .errors
                    .push(format!("非法路径 {}: {e}", item.rel_path));
                continue;
            }
        };

        let l_path = if left_is_arch {
            left_root.join(&safe_rel)
        } else {
            match resolve_confined_child_with_canon(left_root, &canon_left, &safe_rel) {
                Ok(p) => p,
                Err(e) => {
                    report
                        .errors
                        .push(format!("安全拦截 {}: {e}", item.rel_path));
                    continue;
                }
            }
        };
        let r_path = if right_is_arch {
            right_root.join(&safe_rel)
        } else {
            match resolve_confined_child_with_canon(right_root, &canon_right, &safe_rel) {
                Ok(p) => p,
                Err(e) => {
                    report
                        .errors
                        .push(format!("安全拦截 {}: {e}", item.rel_path));
                    continue;
                }
            }
        };

        match item.action {
            SyncActionKind::CopyLeftToRight => {
                if right_is_arch {
                    report.errors.push(format!(
                        "L→R {}: {}",
                        item.rel_path,
                        CoreError::PermissionDenied(
                            "右侧为只读压缩包 / Right root is a read-only archive".into()
                        )
                    ));
                    continue;
                }
                let src_path = if left_is_arch {
                    PathBuf::from(format!("{}!/{}", left_root.display(), item.rel_path))
                } else {
                    l_path
                };
                copy_jobs.push(CopyJob {
                    dir_lbl: "L→R",
                    rel: item.rel_path.clone(),
                    safe_rel,
                    src: src_path,
                    dst: r_path,
                    can_sync_perm: !left_is_arch,
                });
            }
            SyncActionKind::CopyRightToLeft => {
                if left_is_arch {
                    report.errors.push(format!(
                        "R→L {}: {}",
                        item.rel_path,
                        CoreError::PermissionDenied(
                            "左侧为只读压缩包 / Left root is a read-only archive".into()
                        )
                    ));
                    continue;
                }
                let src_path = if right_is_arch {
                    PathBuf::from(format!("{}!/{}", right_root.display(), item.rel_path))
                } else {
                    r_path
                };
                copy_jobs.push(CopyJob {
                    dir_lbl: "R→L",
                    rel: item.rel_path.clone(),
                    safe_rel,
                    src: src_path,
                    dst: l_path,
                    can_sync_perm: !right_is_arch,
                });
            }
            SyncActionKind::DeleteLeft => {
                if left_is_arch {
                    report.errors.push(format!(
                        "删除 {}: 左侧为只读压缩包 / Left root is a read-only archive",
                        item.rel_path
                    ));
                    continue;
                }
                if item.is_dir {
                    dir_deletes.push((item, l_path));
                } else {
                    file_deletes.push((item, safe_rel, l_path));
                }
            }
            SyncActionKind::DeleteRight => {
                if right_is_arch {
                    report.errors.push(format!(
                        "删除 {}: 右侧为只读压缩包 / Right root is a read-only archive",
                        item.rel_path
                    ));
                    continue;
                }
                if item.is_dir {
                    dir_deletes.push((item, r_path));
                } else {
                    file_deletes.push((item, safe_rel, r_path));
                }
            }
            SyncActionKind::Conflict | SyncActionKind::Skip => {}
        }
    }

    // 0. Back up existing destination files before overwriting when `backup_dir` is configured.
    if let Some(ref backup_root) = backup_session_root {
        let mut surviving_jobs = Vec::with_capacity(copy_jobs.len());
        for job in copy_jobs {
            match backup_existing_file(&job.dst, &job.safe_rel, backup_root) {
                Ok(true) => {
                    report.backed_up_count += 1;
                    surviving_jobs.push(job);
                }
                Ok(false) => surviving_jobs.push(job),
                Err(e) => report
                    .errors
                    .push(format!("备份覆盖前文件 {}: {e}", job.rel)),
            }
        }
        copy_jobs = surviving_jobs;
    }

    // 1. Execute planned file copies (parallelized for multi-file local copies without per-file fsync)
    let any_arch = left_is_arch || right_is_arch;
    let sync_perms = options.sync_permissions;
    let run_copy = |job: &CopyJob| {
        let res = copy_path_bulk(&job.src, &job.dst).and_then(|bytes| {
            if sync_perms && job.can_sync_perm {
                mirror_posix_permissions(&job.src, &job.dst)?;
            }
            Ok(bytes)
        });
        (job.dir_lbl, job.rel.clone(), res)
    };

    let copy_results: Vec<(&'static str, String, CoreResult<u64>)> =
        if !any_arch && copy_jobs.len() >= 8 {
            copy_jobs.par_iter().map(run_copy).collect()
        } else {
            copy_jobs.iter().map(run_copy).collect()
        };
    for (dir_lbl, rel, res) in copy_results {
        match res {
            Ok(n) => {
                report.copied_files += 1;
                report.bytes_transferred += n;
            }
            Err(e) => report.errors.push(format!("{dir_lbl} {rel}: {e}")),
        }
    }

    // 2. Back up files slated for deletion before removing them when `backup_dir` is configured.
    let mut file_delete_pairs: Vec<(String, PathBuf)> = Vec::with_capacity(file_deletes.len());
    for (item, safe_rel, target) in file_deletes {
        if let Some(ref backup_root) = backup_session_root {
            match backup_existing_file(&target, &safe_rel, backup_root) {
                Ok(true) => report.backed_up_count += 1,
                Ok(false) => {}
                Err(e) => {
                    report
                        .errors
                        .push(format!("备份待删除文件 {}: {e}", item.rel_path));
                    continue;
                }
            }
        }
        file_delete_pairs.push((item.rel_path.clone(), target));
    }

    // 3. Delete files (batched Recycle Bin delete when !permanent_delete)
    let (del_cnt, skip_cnt, del_errs) =
        batch_delete_files_with_mode(&file_delete_pairs, options.permanent_delete);
    report.deleted_items += del_cnt;
    report.skipped_items += skip_cnt;
    report.errors.extend(del_errs);

    // 4. Delete directories deepest-first, ONLY when empty so excluded/unchecked children stay safe!
    dir_deletes.sort_by_key(|(item, _)| std::cmp::Reverse(item.rel_path.len()));
    for (item, target) in dir_deletes {
        match delete_empty_dir_with_mode(&target, options.permanent_delete) {
            Ok(true) => report.deleted_items += 1,
            Ok(false) => report.skipped_items += 1,
            Err(e) => report.errors.push(format!("删除 {}: {e}", item.rel_path)),
        }
    }

    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compare::{compare_folders, FolderCompareOptions};

    #[test]
    fn compares_and_mirrors_temp_dirs() {
        let tmp = std::env::temp_dir().join(format!("cleardiff_fs_test_{}", std::process::id()));
        let left = tmp.join("left");
        let right = tmp.join("right");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(left.join("sub")).unwrap();
        std::fs::create_dir_all(right.join("sub")).unwrap();

        std::fs::write(left.join("same.txt"), "hello").unwrap();
        std::fs::write(right.join("same.txt"), "hello").unwrap();
        std::fs::write(left.join("sub/only_l.txt"), "abc").unwrap();
        std::fs::write(right.join("only_r.txt"), "xyz").unwrap();

        let opts = FolderCompareOptions {
            criteria: crate::CompareCriteria::Binary,
            ..Default::default()
        };
        let cmp = compare_folders(&left, &right, &opts).unwrap();
        assert_eq!(cmp.stats.same_files, 1);
        assert_eq!(cmp.stats.left_orphan_files, 1);
        assert_eq!(cmp.stats.right_orphan_files, 1);

        let plan = plan_folder_sync(&cmp, SyncPreset::MirrorLeftToRight);
        assert_eq!(plan.copy_to_right_count, 1);
        assert_eq!(plan.delete_right_count, 1);

        let exec = execute_folder_sync_with_options(&left, &right, &plan.items, true).unwrap();
        assert_eq!(exec.copied_files, 1);
        assert_eq!(exec.deleted_items, 1);
        assert!(right.join("sub/only_l.txt").is_file());
        assert!(!right.join("only_r.txt").exists());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn sync_rejects_path_escape_and_preserves_excluded_and_unchecked_files() {
        let tmp = std::env::temp_dir().join(format!("cleardiff_sync_safe_{}", std::process::id()));
        let left = tmp.join("left");
        let right = tmp.join("right");
        let outside = tmp.join("outside.txt");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&left).unwrap();
        std::fs::create_dir_all(right.join("orphan_dir")).unwrap();
        std::fs::write(&outside, "must survive").unwrap();

        // Excluded file (.txt) + included file (.rs) inside orphan_dir
        std::fs::write(right.join("orphan_dir/keep.txt"), "excluded by mask").unwrap();
        std::fs::write(right.join("orphan_dir/del.rs"), "included").unwrap();
        std::fs::write(right.join("orphan_dir/unchecked.rs"), "unchecked").unwrap();

        let opts = FolderCompareOptions {
            criteria: crate::CompareCriteria::Binary,
            include_masks: vec!["*.rs".into()],
            ..Default::default()
        };
        let cmp = compare_folders(&left, &right, &opts).unwrap();
        let mut plan = plan_folder_sync(&cmp, SyncPreset::MirrorLeftToRight);

        // User unchecks `unchecked.rs`
        for item in &mut plan.items {
            if item.rel_path == "orphan_dir/unchecked.rs" {
                item.enabled = false;
            }
        }
        // Inject malicious path escape & root-wipe items
        plan.items.push(SyncActionItem {
            rel_path: "".into(),
            is_dir: true,
            action: SyncActionKind::DeleteRight,
            enabled: true,
            size: 0,
            reason: "root wipe attempt".into(),
        });
        plan.items.push(SyncActionItem {
            rel_path: outside.to_string_lossy().into_owned(),
            is_dir: false,
            action: SyncActionKind::DeleteRight,
            enabled: true,
            size: 0,
            reason: "absolute escape".into(),
        });

        let exec = execute_folder_sync_with_options(&left, &right, &plan.items, true).unwrap();
        assert_eq!(
            exec.errors.len(),
            2,
            "both escape attempts must be rejected"
        );
        assert!(outside.is_file(), "outside file must never be deleted");
        assert!(right.is_dir(), "right root must never be wiped");
        assert!(
            !right.join("orphan_dir/del.rs").exists(),
            "enabled file should be deleted"
        );
        assert!(
            right.join("orphan_dir/keep.txt").is_file(),
            "excluded file inside orphan_dir must survive"
        );
        assert!(
            right.join("orphan_dir/unchecked.rs").is_file(),
            "unchecked file inside orphan_dir must survive"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn sync_flags_file_vs_dir_collision_as_conflict() {
        let tmp = std::env::temp_dir().join(format!("cleardiff_sync_col_{}", std::process::id()));
        let left = tmp.join("left");
        let right = tmp.join("right");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&left).unwrap();
        std::fs::create_dir_all(right.join("clash")).unwrap();
        std::fs::write(left.join("clash"), b"file").unwrap();
        std::fs::write(right.join("clash/inner.txt"), b"dir child").unwrap();

        let cmp = compare_folders(&left, &right, &FolderCompareOptions::default()).unwrap();
        let plan = plan_folder_sync(&cmp, SyncPreset::MirrorLeftToRight);
        let clash = plan.items.iter().find(|i| i.rel_path == "clash").unwrap();
        assert_eq!(clash.action, SyncActionKind::Conflict);
        assert!(!clash.enabled);
        assert_eq!(plan.conflict_count, 1);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn sync_backup_dir_preserves_overwritten_and_deleted_files_and_rejects_traversal() {
        let tmp =
            std::env::temp_dir().join(format!("cleardiff_sync_backup_{}", std::process::id()));
        let left = tmp.join("left");
        let right = tmp.join("right");
        let backup = tmp.join("backups");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(left.join("cfg")).unwrap();
        std::fs::create_dir_all(right.join("cfg")).unwrap();

        std::fs::write(left.join("cfg/app.toml"), b"version = 2\n").unwrap();
        std::fs::write(right.join("cfg/app.toml"), b"version = 1\n").unwrap();
        std::fs::write(left.join("brand_new.txt"), b"new file").unwrap();
        std::fs::write(right.join("obsolete.txt"), b"deleted payload").unwrap();

        let cmp = compare_folders(&left, &right, &FolderCompareOptions::default()).unwrap();
        let plan = plan_folder_sync(&cmp, SyncPreset::MirrorLeftToRight);

        // Traversal backup_dir must be rejected
        assert!(execute_folder_sync_with_config(
            &left,
            &right,
            &plan.items,
            &SyncOptions {
                permanent_delete: true,
                backup_dir: Some("../escape_backup".into()),
                sync_permissions: false,
            },
        )
        .is_err());

        let report = execute_folder_sync_with_config(
            &left,
            &right,
            &plan.items,
            &SyncOptions {
                permanent_delete: true,
                backup_dir: Some(backup.to_string_lossy().into_owned()),
                sync_permissions: true,
            },
        )
        .unwrap();

        assert!(report.errors.is_empty(), "errors: {:?}", report.errors);
        assert_eq!(report.copied_files, 2);
        assert_eq!(report.deleted_items, 1);
        // Only the overwritten file (cfg/app.toml) and deleted file (obsolete.txt) should be backed up
        assert_eq!(report.backed_up_count, 2);

        let stamp_dirs: Vec<PathBuf> = std::fs::read_dir(&backup)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        assert_eq!(stamp_dirs.len(), 1);
        let snap = &stamp_dirs[0];
        assert_eq!(
            std::fs::read(snap.join("cfg/app.toml")).unwrap(),
            b"version = 1\n"
        );
        assert_eq!(
            std::fs::read(snap.join("obsolete.txt")).unwrap(),
            b"deleted payload"
        );
        assert!(!snap.join("brand_new.txt").exists());
        assert_eq!(
            std::fs::read(right.join("cfg/app.toml")).unwrap(),
            b"version = 2\n"
        );
        assert!(!right.join("obsolete.txt").exists());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[cfg(unix)]
    #[test]
    fn sync_permissions_mirrors_unix_executable_mode_bits() {
        use std::os::unix::fs::PermissionsExt;
        let tmp =
            std::env::temp_dir().join(format!("cleardiff_sync_perm_{}", std::process::id()));
        let left = tmp.join("left");
        let right = tmp.join("right");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&left).unwrap();
        std::fs::create_dir_all(&right).unwrap();

        std::fs::write(left.join("deploy.sh"), b"#!/bin/sh\necho v2\n").unwrap();
        std::fs::write(right.join("deploy.sh"), b"#!/bin/sh\necho v1\n").unwrap();
        std::fs::set_permissions(
            left.join("deploy.sh"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        std::fs::set_permissions(
            right.join("deploy.sh"),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();

        let cmp = compare_folders(&left, &right, &FolderCompareOptions::default()).unwrap();
        let plan = plan_folder_sync(&cmp, SyncPreset::MirrorLeftToRight);
        let report = execute_folder_sync_with_config(
            &left,
            &right,
            &plan.items,
            &SyncOptions {
                permanent_delete: true,
                backup_dir: None,
                sync_permissions: true,
            },
        )
        .unwrap();
        assert!(report.errors.is_empty());
        let mode = std::fs::metadata(right.join("deploy.sh"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o755);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
