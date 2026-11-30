use std::path::Path;

use cleardiff_core::{validate_path, CoreResult};
use serde::{Deserialize, Serialize};

use crate::compare::{FolderCompareResult, FolderDiffStatus};
use crate::ops::{copy_path, delete_path};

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
#[serde(rename_all = "camelCase")]
pub struct SyncExecutionReport {
    pub copied_files: usize,
    pub deleted_items: usize,
    pub skipped_items: usize,
    pub bytes_transferred: u64,
    pub errors: Vec<String>,
}

pub fn plan_folder_sync(compare: &FolderCompareResult, preset: SyncPreset) -> SyncPlan {
    let mut items = Vec::new();
    let mut copy_to_right_count = 0usize;
    let mut copy_to_left_count = 0usize;
    let mut delete_left_count = 0usize;
    let mut delete_right_count = 0usize;
    let mut conflict_count = 0usize;
    let mut total_transfer_bytes = 0u64;

    for entry in &compare.entries {
        if entry.is_dir {
            // Handle orphan directories for mirror/update modes
            match (preset, entry.status) {
                (SyncPreset::MirrorLeftToRight, FolderDiffStatus::RightOrphan) => {
                    delete_right_count += 1;
                    items.push(SyncActionItem {
                        rel_path: entry.rel_path.clone(),
                        is_dir: true,
                        action: SyncActionKind::DeleteRight,
                        enabled: true,
                        size: 0,
                        reason: "右侧多余目录（镜像删除）".into(),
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
                        reason: "左侧多余目录（镜像删除）".into(),
                    });
                }
                _ => {}
            }
            continue;
        }

        let l_size = entry.left.as_ref().map(|m| m.size).unwrap_or(0);
        let r_size = entry.right.as_ref().map(|m| m.size).unwrap_or(0);

        let decision = match (preset, entry.status) {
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

            (SyncPreset::TwoWayUpdate, FolderDiffStatus::LeftOrphan | FolderDiffStatus::LeftNewer) => {
                Some((SyncActionKind::CopyLeftToRight, l_size, "双向同步 → 左侧较新复制到右侧"))
            }
            (SyncPreset::TwoWayUpdate, FolderDiffStatus::RightOrphan | FolderDiffStatus::RightNewer) => {
                Some((SyncActionKind::CopyRightToLeft, r_size, "双向同步 → 右侧较新复制到左侧"))
            }
            (SyncPreset::TwoWayUpdate, FolderDiffStatus::Diff) => {
                Some((SyncActionKind::Conflict, l_size.max(r_size), "时间戳相近但内容不同（冲突）"))
            }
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

pub fn execute_folder_sync(
    left_root: &Path,
    right_root: &Path,
    items: &[SyncActionItem],
) -> CoreResult<SyncExecutionReport> {
    validate_path(left_root)?;
    validate_path(right_root)?;

    let mut report = SyncExecutionReport::default();

    // Perform copies first, then deletions (deepest paths first for directories)
    let mut deletes: Vec<&SyncActionItem> = Vec::new();
    for item in items {
        if !item.enabled || matches!(item.action, SyncActionKind::Skip | SyncActionKind::Conflict) {
            report.skipped_items += 1;
            continue;
        }
        let l_path = left_root.join(&item.rel_path);
        let r_path = right_root.join(&item.rel_path);

        match item.action {
            SyncActionKind::CopyLeftToRight => match copy_path(&l_path, &r_path) {
                Ok(n) => {
                    report.copied_files += 1;
                    report.bytes_transferred += n;
                }
                Err(e) => report.errors.push(format!("L→R {}: {e}", item.rel_path)),
            },
            SyncActionKind::CopyRightToLeft => match copy_path(&r_path, &l_path) {
                Ok(n) => {
                    report.copied_files += 1;
                    report.bytes_transferred += n;
                }
                Err(e) => report.errors.push(format!("R→L {}: {e}", item.rel_path)),
            },
            SyncActionKind::DeleteLeft | SyncActionKind::DeleteRight => deletes.push(item),
            SyncActionKind::Conflict | SyncActionKind::Skip => {}
        }
    }

    // Delete deepest entries first so files are removed before parent directories
    deletes.sort_by(|a, b| b.rel_path.len().cmp(&a.rel_path.len()));
    for item in deletes {
        let target = match item.action {
            SyncActionKind::DeleteLeft => left_root.join(&item.rel_path),
            SyncActionKind::DeleteRight => right_root.join(&item.rel_path),
            _ => continue,
        };
        if !target.exists() {
            continue;
        }
        match delete_path(&target) {
            Ok(()) => report.deleted_items += 1,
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

        let exec = execute_folder_sync(&left, &right, &plan.items).unwrap();
        assert_eq!(exec.copied_files, 1);
        assert_eq!(exec.deleted_items, 1);
        assert!(right.join("sub/only_l.txt").is_file());
        assert!(!right.join("only_r.txt").exists());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
