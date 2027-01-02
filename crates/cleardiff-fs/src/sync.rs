use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, UNIX_EPOCH};

use cleardiff_core::{
    is_archive_path, resolve_report_locale, resolve_user_path, split_archive_virtual_path,
    validate_path, CoreError, CoreResult, ReportLabels,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::compare::{FolderCompareResult, FolderDiffStatus};
use crate::ops::{
    batch_delete_files_with_mode, copy_path_bulk, copy_path_bulk_throttled,
    delete_empty_dir_with_mode, is_symlink_or_reparse, resolve_confined_child_with_canon,
    sync_win_attributes as mirror_win_attributes, validate_rel_path,
};
use crate::sync_db::{entry_matches_meta, SyncStateDb, DEFAULT_STATE_MTIME_TOLERANCE_MS};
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SyncConflictPolicy {
    #[default]
    Skip,
    KeepNewer,
    KeepLarger,
    RenameBoth,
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
    /// When `true`, computes SHA-256 of source and destination after each successful file copy
    /// to verify bit-for-bit integrity.
    #[serde(default)]
    pub verify_after_copy: bool,
    /// Optional aggregate transfer rate cap in bytes per second (`None` or `Some(0)` = unlimited).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes_per_sec: Option<u64>,
    /// Optional upper bound on concurrent copy worker threads (`1..=16`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_parallel_jobs: Option<usize>,
    /// On Windows, mirror RHSA (`ReadOnly | Hidden | System | Archive`) file attributes after copy;
    /// on non-Windows platforms, safely mirrors the read-only flag.
    #[serde(default)]
    pub sync_win_attributes: bool,
    /// Automatic resolution policy applied to [`SyncActionKind::Conflict`] items during execution.
    #[serde(default)]
    pub conflict_policy: SyncConflictPolicy,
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
    #[serde(default)]
    pub verified_files: usize,
    #[serde(default)]
    pub verification_failures: usize,
    #[serde(default)]
    pub conflict_copies_created: usize,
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

/// Plans a stateful two-way folder synchronization using an optional persisted baseline
/// (`prev_db`, `.cdsyncdb`).
///
/// - When `prev_db` is `None`, behaves identically to [`plan_folder_sync`] with
///   [`SyncPreset::TwoWayUpdate`].
/// - When an orphan existed in `prev_db`:
///   - If the surviving side's `(size, mtime_ms)` matches `prev_db` within tolerance, the missing
///     opposite side deleted it -> emits [`SyncActionKind::DeleteLeft`] / [`SyncActionKind::DeleteRight`]
///     instead of resurrecting the deleted item.
///   - If the surviving side was ALSO modified since `prev_db`, emits [`SyncActionKind::Conflict`]
///     (delete-vs-modify conflict).
/// - When a paired item differs and existed in `prev_db`:
///   - If only one side diverged from `prev_db`, propagates that side cleanly.
///   - If both sides diverged from `prev_db`, emits [`SyncActionKind::Conflict`].
/// - Newly created orphans absent from `prev_db` keep standard two-way copy behavior.
pub fn plan_stateful_two_way_sync(
    compare: &FolderCompareResult,
    prev_db: Option<&SyncStateDb>,
) -> SyncPlan {
    let Some(db) = prev_db else {
        return plan_folder_sync(compare, SyncPreset::TwoWayUpdate);
    };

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

        let prev_entry = db.entries.get(&entry.rel_path);

        if entry.is_dir {
            if let Some(prev) = prev_entry {
                if prev.is_dir {
                    match entry.status {
                        FolderDiffStatus::LeftOrphan => {
                            delete_left_count += 1;
                            items.push(SyncActionItem {
                                rel_path: entry.rel_path.clone(),
                                is_dir: true,
                                action: SyncActionKind::DeleteLeft,
                                enabled: true,
                                size: 0,
                                reason: "右侧已删除目录 → 双向同步清理左侧空目录 / Deleted on right -> remove left empty folder"
                                    .into(),
                            });
                        }
                        FolderDiffStatus::RightOrphan => {
                            delete_right_count += 1;
                            items.push(SyncActionItem {
                                rel_path: entry.rel_path.clone(),
                                is_dir: true,
                                action: SyncActionKind::DeleteRight,
                                enabled: true,
                                size: 0,
                                reason: "左侧已删除目录 → 双向同步清理右侧空目录 / Deleted on left -> remove right empty folder"
                                    .into(),
                            });
                        }
                        _ => {}
                    }
                }
            }
            continue;
        }

        let l_size = entry.left.as_ref().map(|m| m.size).unwrap_or(0);
        let r_size = entry.right.as_ref().map(|m| m.size).unwrap_or(0);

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

        let decision = match effective_status {
            FolderDiffStatus::Same | FolderDiffStatus::Error => None,

            FolderDiffStatus::LeftOrphan => match (prev_entry, entry.left.as_ref()) {
                (Some(prev), Some(l_meta)) => {
                    if entry_matches_meta(prev, l_meta, DEFAULT_STATE_MTIME_TOLERANCE_MS) {
                        Some((
                            SyncActionKind::DeleteLeft,
                            l_size,
                            "右侧已删除且左侧未变更 → 同步删除左侧 / Deleted on right (left unchanged) -> delete left",
                        ))
                    } else {
                        Some((
                            SyncActionKind::Conflict,
                            l_size,
                            "删除与修改冲突（右侧已删除，左侧已修改）/ Delete-vs-modify conflict (deleted on right, modified on left)",
                        ))
                    }
                }
                _ => Some((
                    SyncActionKind::CopyLeftToRight,
                    l_size,
                    "双向同步 → 左侧新增复制到右侧 / New on left -> copy to right",
                )),
            },

            FolderDiffStatus::RightOrphan => match (prev_entry, entry.right.as_ref()) {
                (Some(prev), Some(r_meta)) => {
                    if entry_matches_meta(prev, r_meta, DEFAULT_STATE_MTIME_TOLERANCE_MS) {
                        Some((
                            SyncActionKind::DeleteRight,
                            r_size,
                            "左侧已删除且右侧未变更 → 同步删除右侧 / Deleted on left (right unchanged) -> delete right",
                        ))
                    } else {
                        Some((
                            SyncActionKind::Conflict,
                            r_size,
                            "删除与修改冲突（左侧已删除，右侧已修改）/ Delete-vs-modify conflict (deleted on left, modified on right)",
                        ))
                    }
                }
                _ => Some((
                    SyncActionKind::CopyRightToLeft,
                    r_size,
                    "双向同步 → 右侧新增复制到左侧 / New on right -> copy to left",
                )),
            },

            FolderDiffStatus::LeftNewer => {
                match (prev_entry, entry.left.as_ref(), entry.right.as_ref()) {
                    (Some(prev), Some(l_meta), Some(r_meta)) => {
                        let l_same =
                            entry_matches_meta(prev, l_meta, DEFAULT_STATE_MTIME_TOLERANCE_MS);
                        let r_same =
                            entry_matches_meta(prev, r_meta, DEFAULT_STATE_MTIME_TOLERANCE_MS);
                        match (l_same, r_same) {
                            (false, true) => Some((
                                SyncActionKind::CopyLeftToRight,
                                l_size,
                                "双向同步 → 仅左侧已修改，更新右侧 / Modified on left only -> copy to right",
                            )),
                            (true, false) => Some((
                                SyncActionKind::CopyRightToLeft,
                                r_size,
                                "双向同步 → 仅右侧已修改，更新左侧 / Modified on right only -> copy to left",
                            )),
                            (false, false) => Some((
                                SyncActionKind::Conflict,
                                l_size.max(r_size),
                                "双向修改冲突（上次同步后两侧均有变更）/ Dual-modify conflict (both sides modified since last sync)",
                            )),
                            (true, true) => Some((
                                SyncActionKind::CopyLeftToRight,
                                l_size,
                                "双向同步 → 左侧较新复制到右侧",
                            )),
                        }
                    }
                    _ => Some((
                        SyncActionKind::CopyLeftToRight,
                        l_size,
                        "双向同步 → 左侧较新复制到右侧",
                    )),
                }
            }

            FolderDiffStatus::RightNewer => {
                match (prev_entry, entry.left.as_ref(), entry.right.as_ref()) {
                    (Some(prev), Some(l_meta), Some(r_meta)) => {
                        let l_same =
                            entry_matches_meta(prev, l_meta, DEFAULT_STATE_MTIME_TOLERANCE_MS);
                        let r_same =
                            entry_matches_meta(prev, r_meta, DEFAULT_STATE_MTIME_TOLERANCE_MS);
                        match (l_same, r_same) {
                            (true, false) => Some((
                                SyncActionKind::CopyRightToLeft,
                                r_size,
                                "双向同步 → 仅右侧已修改，更新左侧 / Modified on right only -> copy to left",
                            )),
                            (false, true) => Some((
                                SyncActionKind::CopyLeftToRight,
                                l_size,
                                "双向同步 → 仅左侧已修改，更新右侧 / Modified on left only -> copy to right",
                            )),
                            (false, false) => Some((
                                SyncActionKind::Conflict,
                                l_size.max(r_size),
                                "双向修改冲突（上次同步后两侧均有变更）/ Dual-modify conflict (both sides modified since last sync)",
                            )),
                            (true, true) => Some((
                                SyncActionKind::CopyRightToLeft,
                                r_size,
                                "双向同步 → 右侧较新复制到左侧",
                            )),
                        }
                    }
                    _ => Some((
                        SyncActionKind::CopyRightToLeft,
                        r_size,
                        "双向同步 → 右侧较新复制到左侧",
                    )),
                }
            }

            FolderDiffStatus::Diff => {
                match (prev_entry, entry.left.as_ref(), entry.right.as_ref()) {
                    (Some(prev), Some(l_meta), Some(r_meta)) => {
                        let l_same =
                            entry_matches_meta(prev, l_meta, DEFAULT_STATE_MTIME_TOLERANCE_MS);
                        let r_same =
                            entry_matches_meta(prev, r_meta, DEFAULT_STATE_MTIME_TOLERANCE_MS);
                        match (l_same, r_same) {
                            (false, true) => Some((
                                SyncActionKind::CopyLeftToRight,
                                l_size,
                                "双向同步 → 仅左侧已修改，更新右侧 / Modified on left only -> copy to right",
                            )),
                            (true, false) => Some((
                                SyncActionKind::CopyRightToLeft,
                                r_size,
                                "双向同步 → 仅右侧已修改，更新左侧 / Modified on right only -> copy to left",
                            )),
                            _ => Some((
                                SyncActionKind::Conflict,
                                l_size.max(r_size),
                                "时间戳相近或两侧均有修改（冲突）/ Both sides differ (conflict)",
                            )),
                        }
                    }
                    _ => Some((
                        SyncActionKind::Conflict,
                        l_size.max(r_size),
                        "时间戳相近但内容不同（冲突）",
                    )),
                }
            }

            FolderDiffStatus::Renamed => unreachable!(),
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
        preset: SyncPreset::TwoWayUpdate,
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

/// Shared aggregate rate-pacer enforcing `max_bytes_per_sec` across one or more copy workers.
struct BandwidthLimiter {
    bytes_per_sec: u64,
    chunk_size: usize,
    state: Mutex<(Instant, u64)>,
}

impl BandwidthLimiter {
    fn new(bytes_per_sec: u64) -> Self {
        const DEFAULT_CHUNK: usize = 64 * 1024;
        let chunk_size = if bytes_per_sec >= DEFAULT_CHUNK as u64 {
            DEFAULT_CHUNK
        } else {
            (bytes_per_sec as usize).clamp(1024, DEFAULT_CHUNK)
        };
        Self {
            bytes_per_sec: bytes_per_sec.max(1),
            chunk_size,
            state: Mutex::new((Instant::now(), 0)),
        }
    }

    fn chunk_size(&self) -> usize {
        self.chunk_size
    }

    fn record_and_throttle(&self, bytes: usize) {
        if bytes == 0 {
            return;
        }
        let sleep_dur = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.1 = guard.1.saturating_add(bytes as u64);
            let target_nanos = (u128::from(guard.1) * 1_000_000_000u128)
                / u128::from(self.bytes_per_sec);
            let target_elapsed =
                Duration::from_nanos(target_nanos.min(u128::from(u64::MAX)) as u64);
            target_elapsed.saturating_sub(guard.0.elapsed())
        };
        if !sleep_dur.is_zero() {
            std::thread::sleep(sleep_dur);
        }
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

fn compute_sync_file_sha256(path: &Path) -> CoreResult<[u8; 32]> {
    let raw = path.to_string_lossy();
    if let Some((arch, inner)) = split_archive_virtual_path(&raw) {
        let bytes = crate::archive::read_archive_entry_bytes(Path::new(arch), inner)?;
        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        return Ok(hasher.finalize().into());
    }
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(CoreError::Io(e)),
        };
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().into())
}

fn sha256_short_hex(digest: &[u8; 32]) -> String {
    let mut out = String::with_capacity(16);
    for b in &digest[..8] {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn verify_copied_file_sha256(src: &Path, dst: &Path) -> CoreResult<()> {
    let dst_meta = std::fs::symlink_metadata(dst)?;
    if !dst_meta.is_file() {
        return Ok(());
    }
    let src_hash = compute_sync_file_sha256(src)?;
    let dst_hash = compute_sync_file_sha256(dst)?;
    if src_hash != dst_hash {
        return Err(CoreError::Io(std::io::Error::other(format!(
            "SHA-256 校验不一致 (源 {}… ≠ 目标 {}…) / SHA-256 verification mismatch (src {}… != dst {}…)",
            sha256_short_hex(&src_hash),
            sha256_short_hex(&dst_hash),
            sha256_short_hex(&src_hash),
            sha256_short_hex(&dst_hash),
        ))));
    }
    Ok(())
}

/// Executes a folder sync plan with full [`SyncOptions`] including backup-on-overwrite/delete
/// (`backup_dir`), Unix POSIX permission mirroring (`sync_permissions`), and optional post-copy
/// SHA-256 integrity verification (`verify_after_copy`).
pub fn execute_folder_sync_with_config(
    left_root: &Path,
    right_root: &Path,
    items: &[SyncActionItem],
    options: &SyncOptions,
) -> CoreResult<SyncExecutionReport> {
    execute_folder_sync_inner(left_root, right_root, items, options, verify_copied_file_sha256)
}

fn build_unique_conflict_copy_target(
    target_root: &Path,
    canon_target_root: &Path,
    safe_rel: &Path,
    side_tag: &str,
    reserved_targets: &mut HashSet<PathBuf>,
) -> CoreResult<(String, PathBuf, PathBuf)> {
    let parent_rel = safe_rel.parent().filter(|p| !p.as_os_str().is_empty());
    let file_name = safe_rel
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| {
            CoreError::PermissionDenied(format!(
                "无法解析冲突副本文件名 / Invalid conflict target filename: {}",
                safe_rel.display()
            ))
        })?;
    let name_path = Path::new(file_name);
    let stem = name_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(file_name);
    let ext_part = name_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{e}"))
        .unwrap_or_default();

    for attempt in 1usize..=9999 {
        let cand_name = if attempt == 1 {
            format!("{stem} ({side_tag}){ext_part}")
        } else {
            format!("{stem} ({side_tag}-{attempt}){ext_part}")
        };
        let cand_rel_path = match parent_rel {
            Some(p) => p.join(&cand_name),
            None => PathBuf::from(&cand_name),
        };
        let cand_rel_str = cand_rel_path.to_string_lossy().replace('\\', "/");
        let cand_safe_rel = validate_rel_path(&cand_rel_str)?;
        let cand_full =
            resolve_confined_child_with_canon(target_root, canon_target_root, &cand_safe_rel)?;
        if reserved_targets.contains(&cand_full) {
            continue;
        }
        match std::fs::symlink_metadata(&cand_full) {
            Err(e) if e.kind() == ErrorKind::NotFound => {
                reserved_targets.insert(cand_full.clone());
                return Ok((cand_rel_str, cand_safe_rel, cand_full));
            }
            Ok(_) => continue,
            Err(e) => return Err(CoreError::Io(e)),
        }
    }

    Err(CoreError::Io(std::io::Error::new(
        ErrorKind::AlreadyExists,
        format!(
            "无法为冲突副本分配唯一文件名 / Exhausted unique conflict copy names for: {}",
            safe_rel.display()
        ),
    )))
}

fn execute_folder_sync_inner<V>(
    left_root: &Path,
    right_root: &Path,
    items: &[SyncActionItem],
    options: &SyncOptions,
    verifier: V,
) -> CoreResult<SyncExecutionReport>
where
    V: Fn(&Path, &Path) -> CoreResult<()> + Sync,
{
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
        is_conflict_copy: bool,
    }

    // Perform copies first (batched & parallelized for non-archive targets without per-file fsync),
    // then file deletions, then empty-directory removals (deepest first).
    let mut copy_jobs: Vec<CopyJob> = Vec::new();
    let mut file_deletes: Vec<(&SyncActionItem, PathBuf, PathBuf)> = Vec::new();
    let mut dir_deletes: Vec<(&SyncActionItem, PathBuf)> = Vec::new();
    let mut reserved_conflict_targets: HashSet<PathBuf> = HashSet::new();

    for item in items {
        match item.action {
            SyncActionKind::Skip => {
                report.skipped_items += 1;
                continue;
            }
            SyncActionKind::Conflict => {
                if options.conflict_policy == SyncConflictPolicy::Skip {
                    report.skipped_items += 1;
                    continue;
                }
            }
            _ => {
                if !item.enabled {
                    report.skipped_items += 1;
                    continue;
                }
            }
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
                    is_conflict_copy: false,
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
                    is_conflict_copy: false,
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
            SyncActionKind::Conflict => {
                if left_is_arch || right_is_arch {
                    report.errors.push(format!(
                        "冲突解决 {}: 压缩包为只读，无法自动解决冲突 / Cannot auto-resolve conflict on read-only archive",
                        item.rel_path
                    ));
                    continue;
                }
                let (Ok(l_meta), Ok(r_meta)) = (
                    std::fs::symlink_metadata(&l_path),
                    std::fs::symlink_metadata(&r_path),
                ) else {
                    report.skipped_items += 1;
                    continue;
                };
                if is_symlink_or_reparse(&l_meta)
                    || is_symlink_or_reparse(&r_meta)
                    || !l_meta.is_file()
                    || !r_meta.is_file()
                {
                    report.skipped_items += 1;
                    continue;
                }

                match options.conflict_policy {
                    SyncConflictPolicy::Skip => {
                        report.skipped_items += 1;
                    }
                    SyncConflictPolicy::KeepNewer => {
                        let l_mtime = l_meta.modified().unwrap_or(UNIX_EPOCH);
                        let r_mtime = r_meta.modified().unwrap_or(UNIX_EPOCH);
                        match l_mtime.cmp(&r_mtime) {
                            std::cmp::Ordering::Greater => copy_jobs.push(CopyJob {
                                dir_lbl: "L→R",
                                rel: item.rel_path.clone(),
                                safe_rel,
                                src: l_path,
                                dst: r_path,
                                can_sync_perm: true,
                                is_conflict_copy: false,
                            }),
                            std::cmp::Ordering::Less => copy_jobs.push(CopyJob {
                                dir_lbl: "R→L",
                                rel: item.rel_path.clone(),
                                safe_rel,
                                src: r_path,
                                dst: l_path,
                                can_sync_perm: true,
                                is_conflict_copy: false,
                            }),
                            std::cmp::Ordering::Equal => {
                                report.skipped_items += 1;
                            }
                        }
                    }
                    SyncConflictPolicy::KeepLarger => match l_meta.len().cmp(&r_meta.len()) {
                        std::cmp::Ordering::Greater => copy_jobs.push(CopyJob {
                            dir_lbl: "L→R",
                            rel: item.rel_path.clone(),
                            safe_rel,
                            src: l_path,
                            dst: r_path,
                            can_sync_perm: true,
                            is_conflict_copy: false,
                        }),
                        std::cmp::Ordering::Less => copy_jobs.push(CopyJob {
                            dir_lbl: "R→L",
                            rel: item.rel_path.clone(),
                            safe_rel,
                            src: r_path,
                            dst: l_path,
                            can_sync_perm: true,
                            is_conflict_copy: false,
                        }),
                        std::cmp::Ordering::Equal => {
                            report.skipped_items += 1;
                        }
                    },
                    SyncConflictPolicy::RenameBoth => {
                        match build_unique_conflict_copy_target(
                            right_root,
                            &canon_right,
                            &safe_rel,
                            "conflict-left",
                            &mut reserved_conflict_targets,
                        ) {
                            Ok((r_rel, r_safe_rel, r_conflict_dst)) => copy_jobs.push(CopyJob {
                                dir_lbl: "L→R(冲突副本)",
                                rel: r_rel,
                                safe_rel: r_safe_rel,
                                src: l_path.clone(),
                                dst: r_conflict_dst,
                                can_sync_perm: true,
                                is_conflict_copy: true,
                            }),
                            Err(e) => report.errors.push(format!(
                                "冲突副本(L→R) {}: {e}",
                                item.rel_path
                            )),
                        }
                        match build_unique_conflict_copy_target(
                            left_root,
                            &canon_left,
                            &safe_rel,
                            "conflict-right",
                            &mut reserved_conflict_targets,
                        ) {
                            Ok((l_rel, l_safe_rel, l_conflict_dst)) => copy_jobs.push(CopyJob {
                                dir_lbl: "R→L(冲突副本)",
                                rel: l_rel,
                                safe_rel: l_safe_rel,
                                src: r_path,
                                dst: l_conflict_dst,
                                can_sync_perm: true,
                                is_conflict_copy: true,
                            }),
                            Err(e) => report.errors.push(format!(
                                "冲突副本(R→L) {}: {e}",
                                item.rel_path
                            )),
                        }
                    }
                }
            }
            SyncActionKind::Skip => {}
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

    // 1. Execute planned file copies (with optional bandwidth throttling & bounded concurrency)
    let any_arch = left_is_arch || right_is_arch;
    let sync_perms = options.sync_permissions;
    let sync_win_attrs = options.sync_win_attributes;
    let verify_copy = options.verify_after_copy;
    let limiter = options
        .max_bytes_per_sec
        .filter(|&bps| bps > 0)
        .map(BandwidthLimiter::new);
    enum CopyOutcome {
        Ok {
            bytes: u64,
            verified: bool,
            is_conflict_copy: bool,
        },
        VerifyFailed {
            bytes: u64,
            error: String,
            is_conflict_copy: bool,
        },
        CopyFailed(String),
    }

    let run_copy = |job: &CopyJob| -> CopyOutcome {
        let copy_res = if let Some(ref lim) = limiter {
            let on_chunk = |n: usize| lim.record_and_throttle(n);
            copy_path_bulk_throttled(&job.src, &job.dst, lim.chunk_size(), Some(&on_chunk))
        } else {
            copy_path_bulk(&job.src, &job.dst)
        };
        let res = copy_res.and_then(|bytes| {
            if sync_perms && job.can_sync_perm {
                mirror_posix_permissions(&job.src, &job.dst)?;
            }
            if sync_win_attrs && job.can_sync_perm {
                mirror_win_attributes(&job.src, &job.dst)?;
            }
            Ok(bytes)
        });
        match res {
            Ok(bytes) => {
                if verify_copy {
                    match verifier(&job.src, &job.dst) {
                        Ok(()) => CopyOutcome::Ok {
                            bytes,
                            verified: true,
                            is_conflict_copy: job.is_conflict_copy,
                        },
                        Err(e) => CopyOutcome::VerifyFailed {
                            bytes,
                            error: format!("{} {}: {e}", job.dir_lbl, job.rel),
                            is_conflict_copy: job.is_conflict_copy,
                        },
                    }
                } else {
                    CopyOutcome::Ok {
                        bytes,
                        verified: false,
                        is_conflict_copy: job.is_conflict_copy,
                    }
                }
            }
            Err(e) => CopyOutcome::CopyFailed(format!("{} {}: {e}", job.dir_lbl, job.rel)),
        }
    };

    let copy_results: Vec<CopyOutcome> = match options.max_parallel_jobs {
        Some(raw_jobs) => {
            let threads = raw_jobs.clamp(1, 16);
            if threads <= 1 || any_arch || copy_jobs.len() <= 1 {
                copy_jobs.iter().map(run_copy).collect()
            } else {
                let pool = rayon::ThreadPoolBuilder::new()
                    .num_threads(threads)
                    .build()
                    .map_err(|e| {
                        CoreError::Internal(format!(
                            "无法创建同步工作线程池 / Failed to create sync worker pool: {e}"
                        ))
                    })?;
                pool.install(|| copy_jobs.par_iter().map(run_copy).collect())
            }
        }
        None => {
            if !any_arch && copy_jobs.len() >= 8 {
                copy_jobs.par_iter().map(run_copy).collect()
            } else {
                copy_jobs.iter().map(run_copy).collect()
            }
        }
    };
    for outcome in copy_results {
        match outcome {
            CopyOutcome::Ok {
                bytes,
                verified,
                is_conflict_copy,
            } => {
                report.copied_files += 1;
                report.bytes_transferred = report.bytes_transferred.saturating_add(bytes);
                if verified {
                    report.verified_files += 1;
                }
                if is_conflict_copy {
                    report.conflict_copies_created += 1;
                }
            }
            CopyOutcome::VerifyFailed {
                bytes,
                error,
                is_conflict_copy,
            } => {
                report.copied_files += 1;
                report.bytes_transferred = report.bytes_transferred.saturating_add(bytes);
                report.verification_failures += 1;
                if is_conflict_copy {
                    report.conflict_copies_created += 1;
                }
                report.errors.push(error);
            }
            CopyOutcome::CopyFailed(error) => {
                report.errors.push(error);
            }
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

struct SyncReportStrings {
    title: &'static str,
    mode_dry_run: &'static str,
    mode_executed_ok: &'static str,
    mode_executed_warn: &'static str,
    preset_lbl: &'static str,
    preset_update_lr: &'static str,
    preset_update_rl: &'static str,
    preset_mirror_lr: &'static str,
    preset_mirror_rl: &'static str,
    preset_two_way: &'static str,
    plan_section: &'static str,
    exec_section: &'static str,
    items_section: &'static str,
    errors_section: &'static str,
    copy_lr: &'static str,
    copy_rl: &'static str,
    del_left: &'static str,
    del_right: &'static str,
    conflicts: &'static str,
    transfer_bytes: &'static str,
    copied_files: &'static str,
    deleted_items: &'static str,
    skipped_items: &'static str,
    bytes_transferred: &'static str,
    backed_up: &'static str,
    verification: &'static str,
    verify_passed: &'static str,
    verify_failed: &'static str,
    verify_off: &'static str,
    col_action: &'static str,
    col_enabled: &'static str,
    col_size: &'static str,
    col_reason: &'static str,
    act_copy_lr: &'static str,
    act_copy_rl: &'static str,
    act_del_left: &'static str,
    act_del_right: &'static str,
    act_conflict: &'static str,
    act_skip: &'static str,
    empty_items: &'static str,
}

fn sync_report_strings(locale: &str) -> SyncReportStrings {
    match resolve_report_locale(locale) {
        "zh-CN" => SyncReportStrings {
            title: "ClearDiff 文件夹同步报告",
            mode_dry_run: "预览 / 干跑计划",
            mode_executed_ok: "同步已完成",
            mode_executed_warn: "同步完成（含异常）",
            preset_lbl: "同步模式",
            preset_update_lr: "单向更新（左 → 右）",
            preset_update_rl: "单向更新（右 → 左）",
            preset_mirror_lr: "镜像同步（左 → 右）",
            preset_mirror_rl: "镜像同步（右 → 左）",
            preset_two_way: "双向同步",
            plan_section: "同步计划概览",
            exec_section: "执行结果摘要",
            items_section: "条目明细",
            errors_section: "错误与校验告警",
            copy_lr: "复制到右侧",
            copy_rl: "复制到左侧",
            del_left: "删除左侧",
            del_right: "删除右侧",
            conflicts: "冲突项",
            transfer_bytes: "预计传输量",
            copied_files: "已复制文件",
            deleted_items: "已删除项",
            skipped_items: "已跳过项",
            bytes_transferred: "实际传输量",
            backed_up: "已备份文件",
            verification: "SHA-256 校验",
            verify_passed: "全部校验通过",
            verify_failed: "校验发现不一致",
            verify_off: "未启用",
            col_action: "操作",
            col_enabled: "启用",
            col_size: "大小",
            col_reason: "说明",
            act_copy_lr: "复制 L → R",
            act_copy_rl: "复制 R → L",
            act_del_left: "删除左侧",
            act_del_right: "删除右侧",
            act_conflict: "冲突",
            act_skip: "跳过",
            empty_items: "两侧已保持一致，无需执行同步操作。",
        },
        "zh-TW" => SyncReportStrings {
            title: "ClearDiff 資料夾同步報告",
            mode_dry_run: "預覽 / 模擬計畫",
            mode_executed_ok: "同步已完成",
            mode_executed_warn: "同步完成（含異常）",
            preset_lbl: "同步模式",
            preset_update_lr: "單向更新（左 → 右）",
            preset_update_rl: "單向更新（右 → 左）",
            preset_mirror_lr: "鏡像同步（左 → 右）",
            preset_mirror_rl: "鏡像同步（右 → 左）",
            preset_two_way: "雙向同步",
            plan_section: "同步計畫概覽",
            exec_section: "執行結果摘要",
            items_section: "項目明細",
            errors_section: "錯誤與校驗告警",
            copy_lr: "複製到右側",
            copy_rl: "複製到左側",
            del_left: "刪除左側",
            del_right: "刪除右側",
            conflicts: "衝突項",
            transfer_bytes: "預計傳輸量",
            copied_files: "已複製檔案",
            deleted_items: "已刪除項",
            skipped_items: "已略過項",
            bytes_transferred: "實際傳輸量",
            backed_up: "已備份檔案",
            verification: "SHA-256 校驗",
            verify_passed: "全部校驗通過",
            verify_failed: "校驗發現不一致",
            verify_off: "未啟用",
            col_action: "動作",
            col_enabled: "啟用",
            col_size: "大小",
            col_reason: "說明",
            act_copy_lr: "複製 L → R",
            act_copy_rl: "複製 R → L",
            act_del_left: "刪除左側",
            act_del_right: "刪除右側",
            act_conflict: "衝突",
            act_skip: "略過",
            empty_items: "兩側已保持一致，無需執行同步操作。",
        },
        "ja-JP" => SyncReportStrings {
            title: "ClearDiff フォルダ同期レポート",
            mode_dry_run: "プレビュー / ドライラン",
            mode_executed_ok: "同期完了",
            mode_executed_warn: "同期完了（エラーあり）",
            preset_lbl: "同期プリセット",
            preset_update_lr: "更新（左 → 右）",
            preset_update_rl: "更新（右 → 左）",
            preset_mirror_lr: "ミラー（左 → 右）",
            preset_mirror_rl: "ミラー（右 → 左）",
            preset_two_way: "双方向同期",
            plan_section: "同期計画サマリー",
            exec_section: "実行結果",
            items_section: "項目一覧",
            errors_section: "エラー・検証警告",
            copy_lr: "右へコピー",
            copy_rl: "左へコピー",
            del_left: "左を削除",
            del_right: "右を削除",
            conflicts: "競合",
            transfer_bytes: "転送予定サイズ",
            copied_files: "コピー済み",
            deleted_items: "削除済み",
            skipped_items: "スキップ",
            bytes_transferred: "転送サイズ",
            backed_up: "バックアップ済み",
            verification: "SHA-256 検証",
            verify_passed: "すべて検証済み",
            verify_failed: "検証失敗あり",
            verify_off: "無効",
            col_action: "操作",
            col_enabled: "有効",
            col_size: "サイズ",
            col_reason: "理由",
            act_copy_lr: "コピー L → R",
            act_copy_rl: "コピー R → L",
            act_del_left: "左を削除",
            act_del_right: "右を削除",
            act_conflict: "競合",
            act_skip: "スキップ",
            empty_items: "同期対象の項目はありません。",
        },
        "ko-KR" => SyncReportStrings {
            title: "ClearDiff 폴더 동기화 보고서",
            mode_dry_run: "미리보기 / 모의 실행",
            mode_executed_ok: "동기화 완료",
            mode_executed_warn: "동기화 완료 (오류 포함)",
            preset_lbl: "동기화 프리셋",
            preset_update_lr: "업데이트 (왼쪽 → 오른쪽)",
            preset_update_rl: "업데이트 (오른쪽 → 왼쪽)",
            preset_mirror_lr: "미러 (왼쪽 → 오른쪽)",
            preset_mirror_rl: "미러 (오른쪽 → 왼쪽)",
            preset_two_way: "양방향 동기화",
            plan_section: "동기화 계획 요약",
            exec_section: "실행 결과",
            items_section: "항목 상세",
            errors_section: "오류 및 검증 경고",
            copy_lr: "오른쪽으로 복사",
            copy_rl: "왼쪽으로 복사",
            del_left: "왼쪽 삭제",
            del_right: "오른쪽 삭제",
            conflicts: "충돌",
            transfer_bytes: "예상 전송량",
            copied_files: "복사된 파일",
            deleted_items: "삭제된 항목",
            skipped_items: "건너뛴 항목",
            bytes_transferred: "전송된 크기",
            backed_up: "백업된 파일",
            verification: "SHA-256 검증",
            verify_passed: "모두 검증됨",
            verify_failed: "검증 불일치",
            verify_off: "비활성",
            col_action: "작업",
            col_enabled: "활성",
            col_size: "크기",
            col_reason: "사유",
            act_copy_lr: "복사 L → R",
            act_copy_rl: "복사 R → L",
            act_del_left: "왼쪽 삭제",
            act_del_right: "오른쪽 삭제",
            act_conflict: "충돌",
            act_skip: "건너뜀",
            empty_items: "동기화할 항목이 없습니다.",
        },
        "de-DE" => SyncReportStrings {
            title: "ClearDiff Ordnersynchronisierungsbericht",
            mode_dry_run: "Vorschau / Probelauf",
            mode_executed_ok: "Synchronisierung abgeschlossen",
            mode_executed_warn: "Abgeschlossen (mit Fehlern)",
            preset_lbl: "Modus",
            preset_update_lr: "Aktualisieren (Links → Rechts)",
            preset_update_rl: "Aktualisieren (Rechts → Links)",
            preset_mirror_lr: "Spiegeln (Links → Rechts)",
            preset_mirror_rl: "Spiegeln (Rechts → Links)",
            preset_two_way: "Zwei-Wege-Synchronisierung",
            plan_section: "Synchronisierungsplan",
            exec_section: "Ausführungsergebnis",
            items_section: "Einträge",
            errors_section: "Fehler & Prüfwarnungen",
            copy_lr: "Nach rechts kopieren",
            copy_rl: "Nach links kopieren",
            del_left: "Links löschen",
            del_right: "Rechts löschen",
            conflicts: "Konflikte",
            transfer_bytes: "Geplante Datenmenge",
            copied_files: "Kopierte Dateien",
            deleted_items: "Gelöschte Einträge",
            skipped_items: "Übersprungen",
            bytes_transferred: "Übertragene Daten",
            backed_up: "Gesicherte Dateien",
            verification: "SHA-256-Prüfung",
            verify_passed: "Alle geprüft",
            verify_failed: "Prüffehler",
            verify_off: "Deaktiviert",
            col_action: "Aktion",
            col_enabled: "Aktiv",
            col_size: "Größe",
            col_reason: "Grund",
            act_copy_lr: "Kopieren L → R",
            act_copy_rl: "Kopieren R → L",
            act_del_left: "Links löschen",
            act_del_right: "Rechts löschen",
            act_conflict: "Konflikt",
            act_skip: "Überspringen",
            empty_items: "Keine Synchronisierungsaktionen erforderlich.",
        },
        "fr-FR" => SyncReportStrings {
            title: "Rapport de synchronisation de dossiers — ClearDiff",
            mode_dry_run: "Aperçu / Simulation",
            mode_executed_ok: "Synchronisation terminée",
            mode_executed_warn: "Terminée (avec erreurs)",
            preset_lbl: "Mode",
            preset_update_lr: "Mise à jour (Gauche → Droite)",
            preset_update_rl: "Mise à jour (Droite → Gauche)",
            preset_mirror_lr: "Miroir (Gauche → Droite)",
            preset_mirror_rl: "Miroir (Droite → Gauche)",
            preset_two_way: "Synchronisation bidirectionnelle",
            plan_section: "Résumé du plan",
            exec_section: "Résultats d'exécution",
            items_section: "Détail des éléments",
            errors_section: "Erreurs et vérifications",
            copy_lr: "Copier vers la droite",
            copy_rl: "Copier vers la gauche",
            del_left: "Supprimer à gauche",
            del_right: "Supprimer à droite",
            conflicts: "Conflits",
            transfer_bytes: "Volume prévu",
            copied_files: "Fichiers copiés",
            deleted_items: "Éléments supprimés",
            skipped_items: "Ignorés",
            bytes_transferred: "Données transférées",
            backed_up: "Sauvegardés",
            verification: "Vérification SHA-256",
            verify_passed: "Tous vérifiés",
            verify_failed: "Échecs de vérification",
            verify_off: "Désactivée",
            col_action: "Action",
            col_enabled: "Actif",
            col_size: "Taille",
            col_reason: "Motif",
            act_copy_lr: "Copier G → D",
            act_copy_rl: "Copier D → G",
            act_del_left: "Suppr. gauche",
            act_del_right: "Suppr. droite",
            act_conflict: "Conflit",
            act_skip: "Ignorer",
            empty_items: "Aucune action de synchronisation requise.",
        },
        "es-ES" => SyncReportStrings {
            title: "Informe de sincronización de carpetas — ClearDiff",
            mode_dry_run: "Vista previa / Simulación",
            mode_executed_ok: "Sincronización completada",
            mode_executed_warn: "Completada (con errores)",
            preset_lbl: "Modo",
            preset_update_lr: "Actualizar (Izq. → Der.)",
            preset_update_rl: "Actualizar (Der. → Izq.)",
            preset_mirror_lr: "Espejo (Izq. → Der.)",
            preset_mirror_rl: "Espejo (Der. → Izq.)",
            preset_two_way: "Sincronización bidireccional",
            plan_section: "Resumen del plan",
            exec_section: "Resultados de ejecución",
            items_section: "Elementos",
            errors_section: "Errores y verificación",
            copy_lr: "Copiar a derecha",
            copy_rl: "Copiar a izquierda",
            del_left: "Eliminar izquierda",
            del_right: "Eliminar derecha",
            conflicts: "Conflictos",
            transfer_bytes: "Volumen previsto",
            copied_files: "Archivos copiados",
            deleted_items: "Eliminados",
            skipped_items: "Omitidos",
            bytes_transferred: "Datos transferidos",
            backed_up: "Respaldados",
            verification: "Verificación SHA-256",
            verify_passed: "Todos verificados",
            verify_failed: "Fallos de verificación",
            verify_off: "Desactivada",
            col_action: "Acción",
            col_enabled: "Activo",
            col_size: "Tamaño",
            col_reason: "Motivo",
            act_copy_lr: "Copiar I → D",
            act_copy_rl: "Copiar D → I",
            act_del_left: "Eliminar izq.",
            act_del_right: "Eliminar der.",
            act_conflict: "Conflicto",
            act_skip: "Omitir",
            empty_items: "No se requieren acciones de sincronización.",
        },
        "ar-SA" => SyncReportStrings {
            title: "تقرير مزامنة المجلدات — ClearDiff",
            mode_dry_run: "معاينة / خطة تجريبية",
            mode_executed_ok: "اكتملت المزامنة",
            mode_executed_warn: "اكتملت مع أخطاء",
            preset_lbl: "وضع المزامنة",
            preset_update_lr: "تحديث (يسار ← يمين)",
            preset_update_rl: "تحديث (يمين ← يسار)",
            preset_mirror_lr: "مطابقة كاملة (يسار ← يمين)",
            preset_mirror_rl: "مطابقة كاملة (يمين ← يسار)",
            preset_two_way: "مزامنة ثنائية الاتجاه",
            plan_section: "ملخص خطة المزامنة",
            exec_section: "نتائج التنفيذ",
            items_section: "تفاصيل العناصر",
            errors_section: "الأخطاء والتحقق",
            copy_lr: "نسخ إلى اليمين",
            copy_rl: "نسخ إلى اليسار",
            del_left: "حذف من اليسار",
            del_right: "حذف من اليمين",
            conflicts: "تعارضات",
            transfer_bytes: "الحجم المتوقع",
            copied_files: "ملفات منسوخة",
            deleted_items: "عناصر محذوفة",
            skipped_items: "عناصر متخطاة",
            bytes_transferred: "البيانات المنقولة",
            backed_up: "نسخ احتياطية",
            verification: "تحقق SHA-256",
            verify_passed: "نجح التحقق للكل",
            verify_failed: "فشل التحقق",
            verify_off: "غير مفعّل",
            col_action: "الإجراء",
            col_enabled: "مفعّل",
            col_size: "الحجم",
            col_reason: "السبب",
            act_copy_lr: "نسخ L → R",
            act_copy_rl: "نسخ R → L",
            act_del_left: "حذف يسار",
            act_del_right: "حذف يمين",
            act_conflict: "تعارض",
            act_skip: "تخطي",
            empty_items: "لا توجد إجراءات مزامنة مطلوبة.",
        },
        "ru-RU" => SyncReportStrings {
            title: "Отчёт синхронизации папок — ClearDiff",
            mode_dry_run: "Предпросмотр / План",
            mode_executed_ok: "Синхронизация завершена",
            mode_executed_warn: "Завершено с ошибками",
            preset_lbl: "Режим",
            preset_update_lr: "Обновление (Слева → Справа)",
            preset_update_rl: "Обновление (Справа → Слева)",
            preset_mirror_lr: "Зеркало (Слева → Справа)",
            preset_mirror_rl: "Зеркало (Справа → Слева)",
            preset_two_way: "Двусторонняя синхронизация",
            plan_section: "Сводка плана",
            exec_section: "Результаты выполнения",
            items_section: "Список элементов",
            errors_section: "Ошибки и проверки",
            copy_lr: "Копировать вправо",
            copy_rl: "Копировать влево",
            del_left: "Удалить слева",
            del_right: "Удалить справа",
            conflicts: "Конфликты",
            transfer_bytes: "Плановый объём",
            copied_files: "Скопировано файлов",
            deleted_items: "Удалено",
            skipped_items: "Пропущено",
            bytes_transferred: "Передано данных",
            backed_up: "Резервных копий",
            verification: "Проверка SHA-256",
            verify_passed: "Все проверены",
            verify_failed: "Ошибки проверки",
            verify_off: "Отключена",
            col_action: "Действие",
            col_enabled: "Вкл.",
            col_size: "Размер",
            col_reason: "Причина",
            act_copy_lr: "Копия L → R",
            act_copy_rl: "Копия R → L",
            act_del_left: "Удал. слева",
            act_del_right: "Удал. справа",
            act_conflict: "Конфликт",
            act_skip: "Пропуск",
            empty_items: "Действия синхронизации не требуются.",
        },
        _ => SyncReportStrings {
            title: "ClearDiff Folder Sync Report",
            mode_dry_run: "Preview / Dry-Run Plan",
            mode_executed_ok: "Sync Completed",
            mode_executed_warn: "Completed with Errors",
            preset_lbl: "Preset",
            preset_update_lr: "Update (Left → Right)",
            preset_update_rl: "Update (Right → Left)",
            preset_mirror_lr: "Mirror (Left → Right)",
            preset_mirror_rl: "Mirror (Right → Left)",
            preset_two_way: "Two-Way Update",
            plan_section: "Sync Plan Summary",
            exec_section: "Execution Summary",
            items_section: "Action Items",
            errors_section: "Errors & Verification Alerts",
            copy_lr: "Copy L → R",
            copy_rl: "Copy R → L",
            del_left: "Delete Left",
            del_right: "Delete Right",
            conflicts: "Conflicts",
            transfer_bytes: "Planned Transfer",
            copied_files: "Copied Files",
            deleted_items: "Deleted Items",
            skipped_items: "Skipped Items",
            bytes_transferred: "Bytes Transferred",
            backed_up: "Backed-Up Files",
            verification: "SHA-256 Verification",
            verify_passed: "All Verified",
            verify_failed: "Verification Failures",
            verify_off: "Not Enabled",
            col_action: "Action",
            col_enabled: "Enabled",
            col_size: "Size",
            col_reason: "Reason",
            act_copy_lr: "Copy L → R",
            act_copy_rl: "Copy R → L",
            act_del_left: "Delete Left",
            act_del_right: "Delete Right",
            act_conflict: "Conflict",
            act_skip: "Skip",
            empty_items: "No synchronization actions required.",
        },
    }
}

fn html_escape(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn format_human_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GiB ({bytes} B)", b / GIB)
    } else if b >= MIB {
        format!("{:.2} MiB ({bytes} B)", b / MIB)
    } else if b >= KIB {
        format!("{:.2} KiB ({bytes} B)", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

/// Exports a self-contained, XSS-escaped, print-friendly HTML report for a [`SyncPlan`]
/// and optional [`SyncExecutionReport`] using auto-detected OS locale.
pub fn export_sync_plan_html(plan: &SyncPlan, report: Option<&SyncExecutionReport>) -> String {
    export_sync_plan_html_localized(plan, report, "auto")
}

/// Exports a self-contained, XSS-escaped, print-friendly localized HTML report summarizing
/// a folder synchronization plan (dry-run preview) or completed execution results, including
/// post-copy SHA-256 verification status and the per-item action table.
pub fn export_sync_plan_html_localized(
    plan: &SyncPlan,
    report: Option<&SyncExecutionReport>,
    locale: &str,
) -> String {
    let base_lbls = ReportLabels::for_locale(locale);
    let s = sync_report_strings(locale);

    let preset_name = match plan.preset {
        SyncPreset::UpdateLeftToRight => s.preset_update_lr,
        SyncPreset::UpdateRightToLeft => s.preset_update_rl,
        SyncPreset::MirrorLeftToRight => s.preset_mirror_lr,
        SyncPreset::MirrorRightToLeft => s.preset_mirror_rl,
        SyncPreset::TwoWayUpdate => s.preset_two_way,
    };

    let (mode_cls, mode_text) = match report {
        None => ("badge-preview", s.mode_dry_run),
        Some(r) if r.errors.is_empty() && r.verification_failures == 0 => {
            ("badge-ok", s.mode_executed_ok)
        }
        Some(_) => ("badge-warn", s.mode_executed_warn),
    };

    let generated_at = chrono::Utc::now()
        .format("%Y-%m-%d %H:%M:%S UTC")
        .to_string();

    let exec_section_html = if let Some(r) = report {
        let (verify_cls, verify_summary) = if r.verification_failures > 0 {
            (
                "st-err",
                format!(
                    "{} ({} OK / {} Failed)",
                    s.verify_failed, r.verified_files, r.verification_failures
                ),
            )
        } else if r.verified_files > 0 {
            ("st-ok", format!("{} ({})", s.verify_passed, r.verified_files))
        } else {
            ("st-muted", s.verify_off.to_string())
        };

        let errors_html = if r.errors.is_empty() {
            String::new()
        } else {
            let mut list = String::with_capacity(r.errors.len() * 80);
            for err in &r.errors {
                let _ = writeln!(list, "<li>{}</li>", html_escape(err));
            }
            format!(
                "<section class=\"panel error-panel\"><h2>{} ({})</h2><ul>{list}</ul></section>",
                s.errors_section,
                r.errors.len()
            )
        };

        format!(
            r#"<section class="panel">
  <h2>{exec_sec}</h2>
  <div class="cards">
    <div class="card"><div class="k">{copied_lbl}</div><div class="v">{copied}</div></div>
    <div class="card"><div class="k">{del_lbl}</div><div class="v">{deleted}</div></div>
    <div class="card"><div class="k">{skip_lbl}</div><div class="v">{skipped}</div></div>
    <div class="card"><div class="k">{bytes_lbl}</div><div class="v">{bytes_fmt}</div></div>
    <div class="card"><div class="k">{bak_lbl}</div><div class="v">{backed_up}</div></div>
    <div class="card"><div class="k">{ver_lbl}</div><div class="v {verify_cls}">{verify_summary}</div></div>
  </div>
</section>
{errors_html}"#,
            exec_sec = s.exec_section,
            copied_lbl = s.copied_files,
            copied = r.copied_files,
            del_lbl = s.deleted_items,
            deleted = r.deleted_items,
            skip_lbl = s.skipped_items,
            skipped = r.skipped_items,
            bytes_lbl = s.bytes_transferred,
            bytes_fmt = html_escape(&format_human_bytes(r.bytes_transferred)),
            bak_lbl = s.backed_up,
            backed_up = r.backed_up_count,
            ver_lbl = s.verification,
            verify_cls = verify_cls,
            verify_summary = html_escape(&verify_summary),
            errors_html = errors_html,
        )
    } else {
        String::new()
    };

    let mut rows = String::with_capacity(plan.items.len() * 160 + 128);
    if plan.items.is_empty() {
        let _ = writeln!(
            rows,
            "<tr><td colspan=\"5\" class=\"empty\">{}</td></tr>",
            s.empty_items
        );
    } else {
        for item in &plan.items {
            let icon = if item.is_dir { "📁" } else { "📄" };
            let (act_cls, act_lbl) = match item.action {
                SyncActionKind::CopyLeftToRight => ("act-lr", s.act_copy_lr),
                SyncActionKind::CopyRightToLeft => ("act-rl", s.act_copy_rl),
                SyncActionKind::DeleteLeft => ("act-del", s.act_del_left),
                SyncActionKind::DeleteRight => ("act-del", s.act_del_right),
                SyncActionKind::Conflict => ("act-conf", s.act_conflict),
                SyncActionKind::Skip => ("act-skip", s.act_skip),
            };
            let enabled_mark = if item.enabled { "✓" } else { "—" };
            let row_cls = if item.enabled { "" } else { " class=\"row-disabled\"" };
            let size_cell = if item.is_dir {
                "-".to_string()
            } else {
                format_human_bytes(item.size)
            };
            let _ = writeln!(
                rows,
                "<tr{row_cls}><td>{icon} {path}</td><td><span class=\"pill {act_cls}\">{act_lbl}</span></td><td class=\"ctr\">{enabled_mark}</td><td class=\"num\">{size}</td><td>{reason}</td></tr>",
                row_cls = row_cls,
                icon = icon,
                path = html_escape(&item.rel_path),
                act_cls = act_cls,
                act_lbl = act_lbl,
                enabled_mark = enabled_mark,
                size = html_escape(&size_cell),
                reason = html_escape(&item.reason),
            );
        }
    }

    format!(
        r#"<!DOCTYPE html>
<html lang="{html_lang}" dir="{html_dir}">
<head>
<meta charset="UTF-8" />
<meta name="viewport" content="width=device-width, initial-scale=1.0" />
<title>{title}</title>
<style>
  :root {{
    color-scheme: light dark;
    --bg: #181a1f;
    --panel: #22252c;
    --border: #323640;
    --fg: #e5e7eb;
    --muted: #9ca3af;
    --accent: #60a5fa;
    --ok: #34d399;
    --warn: #fbbf24;
    --err: #f87171;
  }}
  * {{ box-sizing: border-box; }}
  body {{ margin: 0; padding: 20px; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", "Microsoft YaHei", sans-serif; background: var(--bg); color: var(--fg); line-height: 1.5; }}
  .container {{ max-width: 1180px; margin: 0 auto; }}
  header {{ background: var(--panel); border: 1px solid var(--border); border-radius: 10px; padding: 16px 20px; margin-bottom: 16px; }}
  .head-row {{ display: flex; align-items: center; justify-content: space-between; gap: 12px; flex-wrap: wrap; }}
  h1 {{ margin: 0; font-size: 18px; }}
  h2 {{ margin: 0 0 12px; font-size: 14px; color: var(--fg); }}
  .meta {{ margin-top: 10px; font-size: 12px; color: var(--muted); display: grid; grid-template-columns: repeat(auto-fit, minmax(240px, 1fr)); gap: 6px 16px; }}
  .meta strong {{ color: var(--fg); }}
  .badge {{ display: inline-block; padding: 3px 10px; border-radius: 999px; font-size: 12px; font-weight: 600; }}
  .badge-preview {{ background: rgba(96, 165, 250, 0.18); color: #93c5fd; border: 1px solid rgba(96, 165, 250, 0.4); }}
  .badge-ok {{ background: rgba(52, 211, 153, 0.18); color: #6ee7b7; border: 1px solid rgba(52, 211, 153, 0.4); }}
  .badge-warn {{ background: rgba(248, 113, 113, 0.18); color: #fca5a5; border: 1px solid rgba(248, 113, 113, 0.4); }}
  .panel {{ background: var(--panel); border: 1px solid var(--border); border-radius: 10px; padding: 16px 20px; margin-bottom: 16px; break-inside: avoid; }}
  .error-panel {{ border-color: rgba(248, 113, 113, 0.5); }}
  .error-panel ul {{ margin: 0; padding-left: 18px; color: var(--err); font-size: 12px; }}
  .cards {{ display: grid; grid-template-columns: repeat(auto-fit, minmax(150px, 1fr)); gap: 10px; }}
  .card {{ background: rgba(255,255,255,0.03); border: 1px solid var(--border); border-radius: 8px; padding: 10px 12px; break-inside: avoid; }}
  .card .k {{ font-size: 11px; color: var(--muted); margin-bottom: 4px; }}
  .card .v {{ font-size: 15px; font-weight: 600; word-break: break-word; }}
  .st-ok {{ color: var(--ok); }}
  .st-err {{ color: var(--err); }}
  .st-muted {{ color: var(--muted); }}
  .table-wrap {{ overflow-x: auto; }}
  table {{ width: 100%; border-collapse: collapse; font-size: 13px; }}
  thead {{ display: table-header-group; }}
  th {{ text-align: left; padding: 8px 10px; border-bottom: 1px solid var(--border); color: var(--muted); font-weight: 600; font-size: 12px; }}
  td {{ padding: 7px 10px; border-bottom: 1px solid var(--border); vertical-align: top; word-break: break-word; }}
  tr {{ break-inside: avoid; }}
  tr.row-disabled {{ opacity: 0.55; }}
  td.num {{ white-space: nowrap; font-variant-numeric: tabular-nums; }}
  td.ctr {{ text-align: center; }}
  td.empty {{ text-align: center; color: var(--muted); padding: 20px; }}
  .pill {{ display: inline-block; padding: 2px 8px; border-radius: 6px; font-size: 11px; font-weight: 600; white-space: nowrap; }}
  .act-lr {{ background: rgba(96, 165, 250, 0.16); color: #93c5fd; }}
  .act-rl {{ background: rgba(52, 211, 153, 0.16); color: #6ee7b7; }}
  .act-del {{ background: rgba(248, 113, 113, 0.16); color: #fca5a5; }}
  .act-conf {{ background: rgba(251, 191, 36, 0.18); color: #fcd34d; }}
  .act-skip {{ background: rgba(156, 163, 175, 0.16); color: #d1d5db; }}
  @media print {{
    body {{ background: #ffffff; color: #111827; padding: 0; }}
    header, .panel, .card {{ background: #ffffff; border-color: #d1d5db; color: #111827; }}
    .meta, .card .k, th, .st-muted {{ color: #4b5563; }}
    .meta strong {{ color: #111827; }}
    td, th {{ border-color: #e5e7eb; }}
    .badge-preview, .act-lr {{ background: #eff6ff; color: #1d4ed8; border-color: #bfdbfe; }}
    .badge-ok, .act-rl, .st-ok {{ background: #ecfdf5; color: #047857; border-color: #a7f3d0; }}
    .badge-warn, .act-del, .st-err, .error-panel ul {{ background: #fef2f2; color: #b91c1c; border-color: #fecaca; }}
    .act-conf {{ background: #fffbeb; color: #b45309; }}
    .act-skip {{ background: #f3f4f6; color: #374151; }}
  }}
</style>
</head>
<body>
<div class="container">
<header>
  <div class="head-row">
    <h1>{title}</h1>
    <span class="badge {mode_cls}">{mode_text}</span>
  </div>
  <div class="meta">
    <div><strong>{preset_lbl}:</strong> {preset_name}</div>
    <div><strong>{gen_lbl}:</strong> {generated_at}</div>
    <div><strong>{left_lbl}:</strong> {left_root}</div>
    <div><strong>{right_lbl}:</strong> {right_root}</div>
  </div>
</header>
<section class="panel">
  <h2>{plan_sec}</h2>
  <div class="cards">
    <div class="card"><div class="k">{copy_lr_lbl}</div><div class="v">{copy_lr}</div></div>
    <div class="card"><div class="k">{copy_rl_lbl}</div><div class="v">{copy_rl}</div></div>
    <div class="card"><div class="k">{del_l_lbl}</div><div class="v">{del_l}</div></div>
    <div class="card"><div class="k">{del_r_lbl}</div><div class="v">{del_r}</div></div>
    <div class="card"><div class="k">{conf_lbl}</div><div class="v">{conf}</div></div>
    <div class="card"><div class="k">{xfer_lbl}</div><div class="v">{xfer_fmt}</div></div>
  </div>
</section>
{exec_section_html}
<section class="panel">
  <h2>{items_sec} ({item_count})</h2>
  <div class="table-wrap">
    <table>
      <thead>
        <tr>
          <th>{col_path}</th>
          <th>{col_action}</th>
          <th class="ctr">{col_enabled}</th>
          <th>{col_size}</th>
          <th>{col_reason}</th>
        </tr>
      </thead>
      <tbody>
        {rows}
      </tbody>
    </table>
  </div>
</section>
</div>
</body>
</html>"#,
        html_lang = base_lbls.html_lang,
        html_dir = base_lbls.html_dir,
        title = html_escape(s.title),
        mode_cls = mode_cls,
        mode_text = html_escape(mode_text),
        preset_lbl = s.preset_lbl,
        preset_name = html_escape(preset_name),
        gen_lbl = base_lbls.generated_at,
        generated_at = html_escape(&generated_at),
        left_lbl = base_lbls.left,
        left_root = html_escape(&plan.left_root),
        right_lbl = base_lbls.right,
        right_root = html_escape(&plan.right_root),
        plan_sec = s.plan_section,
        copy_lr_lbl = s.copy_lr,
        copy_lr = plan.copy_to_right_count,
        copy_rl_lbl = s.copy_rl,
        copy_rl = plan.copy_to_left_count,
        del_l_lbl = s.del_left,
        del_l = plan.delete_left_count,
        del_r_lbl = s.del_right,
        del_r = plan.delete_right_count,
        conf_lbl = s.conflicts,
        conf = plan.conflict_count,
        xfer_lbl = s.transfer_bytes,
        xfer_fmt = html_escape(&format_human_bytes(plan.total_transfer_bytes)),
        exec_section_html = exec_section_html,
        items_sec = s.items_section,
        item_count = plan.items.len(),
        col_path = base_lbls.col_path,
        col_action = s.col_action,
        col_enabled = s.col_enabled,
        col_size = s.col_size,
        col_reason = s.col_reason,
        rows = rows,
    )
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
                ..Default::default()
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
                ..Default::default()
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
                ..Default::default()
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

    #[test]
    fn sync_verify_after_copy_counts_verified_and_detects_sha256_mismatch() {
        let tmp = std::env::temp_dir().join(format!(
            "cleardiff_sync_verify_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let left = tmp.join("left");
        let right = tmp.join("right");
        std::fs::create_dir_all(left.join("bin")).unwrap();
        std::fs::create_dir_all(&right).unwrap();

        // Multi-chunk (> 64 KiB) file + small file + empty file
        let big = vec![0x42u8; 150 * 1024];
        std::fs::write(left.join("bin/data.bin"), &big).unwrap();
        std::fs::write(left.join("readme.txt"), b"hello verification").unwrap();
        std::fs::write(left.join("zero.txt"), b"").unwrap();

        let cmp = compare_folders(&left, &right, &FolderCompareOptions::default()).unwrap();
        let plan = plan_folder_sync(&cmp, SyncPreset::UpdateLeftToRight);
        assert_eq!(plan.copy_to_right_count, 3);

        // 1. Enabled verify_after_copy -> all 3 files pass SHA-256 verification
        let verified_rep = execute_folder_sync_with_config(
            &left,
            &right,
            &plan.items,
            &SyncOptions {
                permanent_delete: true,
                verify_after_copy: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(verified_rep.errors.is_empty(), "errors: {:?}", verified_rep.errors);
        assert_eq!(verified_rep.copied_files, 3);
        assert_eq!(verified_rep.verified_files, 3);
        assert_eq!(verified_rep.verification_failures, 0);

        // 2. Disabled verify_after_copy -> verified_files remains 0
        let right2 = tmp.join("right2");
        std::fs::create_dir_all(&right2).unwrap();
        let unverified_rep = execute_folder_sync_with_config(
            &left,
            &right2,
            &plan.items,
            &SyncOptions {
                permanent_delete: true,
                verify_after_copy: false,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(unverified_rep.copied_files, 3);
        assert_eq!(unverified_rep.verified_files, 0);
        assert_eq!(unverified_rep.verification_failures, 0);

        // 3. Simulated destination corruption right before SHA-256 check -> verification_failures == 1
        let right3 = tmp.join("right3");
        std::fs::create_dir_all(&right3).unwrap();
        let corrupted_rep = execute_folder_sync_inner(
            &left,
            &right3,
            &plan.items,
            &SyncOptions {
                permanent_delete: true,
                verify_after_copy: true,
                ..Default::default()
            },
            |src, dst| {
                if dst.file_name().and_then(|n| n.to_str()) == Some("readme.txt") {
                    std::fs::write(dst, b"corrupted payload!")?;
                }
                verify_copied_file_sha256(src, dst)
            },
        )
        .unwrap();
        assert_eq!(corrupted_rep.copied_files, 3);
        assert_eq!(corrupted_rep.verified_files, 2);
        assert_eq!(corrupted_rep.verification_failures, 1);
        assert_eq!(corrupted_rep.errors.len(), 1);
        assert!(corrupted_rep.errors[0].contains("SHA-256"));

        // 4. Legacy serde compatibility
        let legacy_opts: SyncOptions = serde_json::from_str("{}").unwrap();
        assert!(!legacy_opts.verify_after_copy);
        let legacy_rep: SyncExecutionReport = serde_json::from_str("{}").unwrap();
        assert_eq!(legacy_rep.verified_files, 0);
        assert_eq!(legacy_rep.verification_failures, 0);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn export_sync_plan_html_localized_renders_preview_executed_xss_escaped_and_rtl() {
        let plan = SyncPlan {
            preset: SyncPreset::MirrorLeftToRight,
            left_root: r#"C:\proj\<script>alert(1)</script>"#.into(),
            right_root: r#"D:\mirror\"quoted"&dir"#.into(),
            items: vec![
                SyncActionItem {
                    rel_path: "src/<img onerror=alert(2)>.txt".into(),
                    is_dir: false,
                    action: SyncActionKind::CopyLeftToRight,
                    enabled: true,
                    size: 2048,
                    reason: "Update <bold> & sync".into(),
                },
                SyncActionItem {
                    rel_path: "old/extra.tmp".into(),
                    is_dir: false,
                    action: SyncActionKind::DeleteRight,
                    enabled: false,
                    size: 512,
                    reason: "Extra file".into(),
                },
            ],
            copy_to_right_count: 1,
            copy_to_left_count: 0,
            delete_left_count: 0,
            delete_right_count: 1,
            conflict_count: 0,
            total_transfer_bytes: 2048,
        };

        // 1. Dry-run preview in zh-CN
        let preview_zh = export_sync_plan_html_localized(&plan, None, "zh-CN");
        assert!(preview_zh.contains("lang=\"zh-CN\""));
        assert!(preview_zh.contains("dir=\"ltr\""));
        assert!(preview_zh.contains("预览 / 干跑计划"));
        assert!(preview_zh.contains("镜像同步（左 → 右）"));
        assert!(preview_zh.contains("@media print"));
        // Strict XSS escaping
        assert!(!preview_zh.contains("<script>alert(1)</script>"));
        assert!(!preview_zh.contains("<img onerror=alert(2)>"));
        assert!(preview_zh.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(preview_zh.contains("&lt;img onerror=alert(2)&gt;.txt"));
        assert!(preview_zh.contains("&quot;quoted&quot;&amp;dir"));

        // 2. Executed report with SHA-256 verification failure in en-US
        let exec_rep = SyncExecutionReport {
            copied_files: 1,
            deleted_items: 0,
            skipped_items: 1,
            bytes_transferred: 2048,
            backed_up_count: 1,
            verified_files: 0,
            verification_failures: 1,
            conflict_copies_created: 0,
            errors: vec!["SHA-256 mismatch on <evil>".into()],
        };
        let exec_en = export_sync_plan_html_localized(&plan, Some(&exec_rep), "en-US");
        assert!(exec_en.contains("lang=\"en\""));
        assert!(exec_en.contains("Completed with Errors"));
        assert!(exec_en.contains("Verification Failures"));
        assert!(exec_en.contains("SHA-256 mismatch on &lt;evil&gt;"));
        assert!(!exec_en.contains("<evil>"));

        // 3. RTL Arabic report with all verified
        let ok_rep = SyncExecutionReport {
            copied_files: 1,
            deleted_items: 0,
            skipped_items: 1,
            bytes_transferred: 2048,
            backed_up_count: 0,
            verified_files: 1,
            verification_failures: 0,
            conflict_copies_created: 0,
            errors: Vec::new(),
        };
        let rtl_ar = export_sync_plan_html_localized(&plan, Some(&ok_rep), "ar-SA");
        assert!(rtl_ar.contains("lang=\"ar\""));
        assert!(rtl_ar.contains("dir=\"rtl\""));
        assert!(rtl_ar.contains("نجح التحقق للكل"));
    }

    #[test]
    fn stateful_two_way_sync_propagates_deletions_flags_delete_vs_modify_and_copies_new_orphans() {
        use crate::sync_db::{
            build_sync_state_db_from_compare, default_sync_state_db_path, load_sync_state_db,
            save_sync_state_db,
        };
        use std::time::{SystemTime, UNIX_EPOCH};

        let tmp = std::env::temp_dir().join(format!(
            "cleardiff_stateful_sync_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let left = tmp.join("left");
        let right = tmp.join("right");
        let state_dir = tmp.join("state");
        std::fs::create_dir_all(&left).unwrap();
        std::fs::create_dir_all(&right).unwrap();

        let base_ms = 1_700_000_000_000i64;
        for (name, body) in [
            ("del_on_right.txt", b"deleted right payload".as_slice()),
            ("del_on_left.txt", b"deleted left payload".as_slice()),
            ("conflict_r_del_l_mod.txt", b"v1 left conflict".as_slice()),
            ("conflict_l_del_r_mod.txt", b"v1 right conflict".as_slice()),
            ("both_mod.txt", b"v1 shared".as_slice()),
            ("keep_same.txt", b"steady".as_slice()),
        ] {
            let lp = left.join(name);
            let rp = right.join(name);
            std::fs::write(&lp, body).unwrap();
            std::fs::write(&rp, body).unwrap();
            crate::ops::touch_path(&lp, Some(base_ms)).unwrap();
            crate::ops::touch_path(&rp, Some(base_ms)).unwrap();
        }

        // First sync with prev_db = None -> already identical, build & persist .cdsyncdb
        let cmp0 = compare_folders(&left, &right, &FolderCompareOptions::default()).unwrap();
        assert_eq!(plan_stateful_two_way_sync(&cmp0, None).items.len(), 0);
        let db0 = build_sync_state_db_from_compare(&cmp0);
        assert_eq!(db0.entries.len(), 6);

        let db_path = default_sync_state_db_path(
            &state_dir,
            &left.to_string_lossy(),
            &right.to_string_lossy(),
        );
        save_sync_state_db(&db_path, &db0).unwrap();
        let loaded_db = load_sync_state_db(&db_path).unwrap().unwrap();
        assert_eq!(loaded_db.entries.len(), 6);

        // Apply mutations between sync runs:
        // 1. Delete `del_on_right.txt` on right (left untouched -> should emit DeleteLeft)
        std::fs::remove_file(right.join("del_on_right.txt")).unwrap();
        // 2. Delete `del_on_left.txt` on left (right untouched -> should emit DeleteRight)
        std::fs::remove_file(left.join("del_on_left.txt")).unwrap();
        // 3. Delete `conflict_r_del_l_mod.txt` on right AND modify it on left -> Conflict!
        std::fs::remove_file(right.join("conflict_r_del_l_mod.txt")).unwrap();
        std::fs::write(left.join("conflict_r_del_l_mod.txt"), b"v2 modified on left!").unwrap();
        crate::ops::touch_path(&left.join("conflict_r_del_l_mod.txt"), Some(base_ms + 10_000))
            .unwrap();
        // 4. Delete `conflict_l_del_r_mod.txt` on left AND modify it on right -> Conflict!
        std::fs::remove_file(left.join("conflict_l_del_r_mod.txt")).unwrap();
        std::fs::write(right.join("conflict_l_del_r_mod.txt"), b"v2 modified on right!").unwrap();
        crate::ops::touch_path(&right.join("conflict_l_del_r_mod.txt"), Some(base_ms + 10_000))
            .unwrap();
        // 5. Modify `both_mod.txt` on BOTH sides with different timestamps -> Conflict!
        std::fs::write(left.join("both_mod.txt"), b"left edit v2").unwrap();
        std::fs::write(right.join("both_mod.txt"), b"right edit v3").unwrap();
        crate::ops::touch_path(&left.join("both_mod.txt"), Some(base_ms + 10_000)).unwrap();
        crate::ops::touch_path(&right.join("both_mod.txt"), Some(base_ms + 20_000)).unwrap();
        // 6. Newly created orphans on both sides (not in prev_db) -> copy to opposite side
        std::fs::write(left.join("brand_new_left.txt"), b"new L").unwrap();
        std::fs::write(right.join("brand_new_right.txt"), b"new R").unwrap();

        let cmp1 = compare_folders(&left, &right, &FolderCompareOptions::default()).unwrap();
        let plan = plan_stateful_two_way_sync(&cmp1, Some(&loaded_db));

        let by_rel: std::collections::BTreeMap<&str, &SyncActionItem> = plan
            .items
            .iter()
            .map(|i| (i.rel_path.as_str(), i))
            .collect();

        assert_eq!(by_rel["del_on_right.txt"].action, SyncActionKind::DeleteLeft);
        assert!(by_rel["del_on_right.txt"].enabled);
        assert_eq!(by_rel["del_on_left.txt"].action, SyncActionKind::DeleteRight);
        assert!(by_rel["del_on_left.txt"].enabled);

        assert_eq!(
            by_rel["conflict_r_del_l_mod.txt"].action,
            SyncActionKind::Conflict
        );
        assert!(!by_rel["conflict_r_del_l_mod.txt"].enabled);
        assert_eq!(
            by_rel["conflict_l_del_r_mod.txt"].action,
            SyncActionKind::Conflict
        );
        assert!(!by_rel["conflict_l_del_r_mod.txt"].enabled);
        assert_eq!(by_rel["both_mod.txt"].action, SyncActionKind::Conflict);
        assert!(!by_rel["both_mod.txt"].enabled);

        assert_eq!(
            by_rel["brand_new_left.txt"].action,
            SyncActionKind::CopyLeftToRight
        );
        assert_eq!(
            by_rel["brand_new_right.txt"].action,
            SyncActionKind::CopyRightToLeft
        );

        assert_eq!(plan.delete_left_count, 1);
        assert_eq!(plan.delete_right_count, 1);
        assert_eq!(plan.copy_to_right_count, 1);
        assert_eq!(plan.copy_to_left_count, 1);
        assert_eq!(plan.conflict_count, 3);

        // Execute plan: deletions propagate cleanly, conflicts are skipped safely, new files copy!
        let exec = execute_folder_sync_with_options(&left, &right, &plan.items, true).unwrap();
        assert!(exec.errors.is_empty(), "errors: {:?}", exec.errors);
        assert_eq!(exec.copied_files, 2);
        assert_eq!(exec.deleted_items, 2);
        assert_eq!(exec.skipped_items, 3);
        assert!(!left.join("del_on_right.txt").exists());
        assert!(!right.join("del_on_left.txt").exists());
        assert!(right.join("brand_new_left.txt").is_file());
        assert!(left.join("brand_new_right.txt").is_file());
        assert!(left.join("conflict_r_del_l_mod.txt").is_file());
        assert!(right.join("conflict_l_del_r_mod.txt").is_file());

        // User folders must remain completely clean of .cdsyncdb files
        assert!(!left.join(".cdsyncdb").exists());
        assert!(!right.join(".cdsyncdb").exists());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn sync_bandwidth_throttle_and_max_parallel_jobs_honor_limits_cleanly() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::{SystemTime, UNIX_EPOCH};

        let tmp = std::env::temp_dir().join(format!(
            "cleardiff_sync_throttle_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let left = tmp.join("left");
        let right = tmp.join("right");
        std::fs::create_dir_all(&left).unwrap();
        std::fs::create_dir_all(&right).unwrap();

        // 1. Bandwidth throttling: 256 KiB payload capped at 512 KiB/s -> must take >= 350 ms
        let payload: Vec<u8> = (0..(256 * 1024)).map(|i| (i % 251) as u8).collect();
        std::fs::write(left.join("stream.bin"), &payload).unwrap();

        let cmp = compare_folders(&left, &right, &FolderCompareOptions::default()).unwrap();
        let plan = plan_folder_sync(&cmp, SyncPreset::UpdateLeftToRight);

        let started = Instant::now();
        let rep = execute_folder_sync_with_config(
            &left,
            &right,
            &plan.items,
            &SyncOptions {
                permanent_delete: true,
                max_bytes_per_sec: Some(512 * 1024),
                max_parallel_jobs: Some(1),
                verify_after_copy: true,
                ..Default::default()
            },
        )
        .unwrap();
        let elapsed = started.elapsed();

        assert!(rep.errors.is_empty(), "errors: {:?}", rep.errors);
        assert_eq!(rep.copied_files, 1);
        assert_eq!(rep.verified_files, 1);
        assert_eq!(rep.bytes_transferred, payload.len() as u64);
        assert_eq!(std::fs::read(right.join("stream.bin")).unwrap(), payload);
        assert!(
            elapsed >= Duration::from_millis(350),
            "expected throttled copy to take >= 350ms, took {:?}",
            elapsed
        );

        // 2. Concurrency cap (`max_parallel_jobs = Some(2)` across 10 files): peak concurrency <= 2
        let left2 = tmp.join("left2");
        let right2 = tmp.join("right2");
        std::fs::create_dir_all(&left2).unwrap();
        std::fs::create_dir_all(&right2).unwrap();
        for i in 0..10 {
            std::fs::write(left2.join(format!("f_{i:02}.txt")), format!("payload-{i}")).unwrap();
        }
        let cmp2 = compare_folders(&left2, &right2, &FolderCompareOptions::default()).unwrap();
        let plan2 = plan_folder_sync(&cmp2, SyncPreset::UpdateLeftToRight);
        assert_eq!(plan2.copy_to_right_count, 10);

        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let rep2 = execute_folder_sync_inner(
            &left2,
            &right2,
            &plan2.items,
            &SyncOptions {
                permanent_delete: true,
                max_parallel_jobs: Some(2),
                verify_after_copy: true,
                ..Default::default()
            },
            |src, dst| {
                let cur = active.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(cur, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(15));
                let res = verify_copied_file_sha256(src, dst);
                active.fetch_sub(1, Ordering::SeqCst);
                res
            },
        )
        .unwrap();
        assert!(rep2.errors.is_empty(), "errors: {:?}", rep2.errors);
        assert_eq!(rep2.copied_files, 10);
        assert_eq!(rep2.verified_files, 10);
        assert!(
            peak.load(Ordering::SeqCst) <= 2,
            "expected peak concurrency <= 2, observed {}",
            peak.load(Ordering::SeqCst)
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[cfg(windows)]
    #[test]
    fn sync_win_attributes_mirrors_rhsa_bits_on_windows() {
        use crate::compare::{WIN_ATTR_ARCHIVE, WIN_ATTR_HIDDEN, WIN_ATTR_READONLY};
        use std::time::{SystemTime, UNIX_EPOCH};

        let tmp = std::env::temp_dir().join(format!(
            "cleardiff_sync_winattr_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = crate::ops::delete_path_with_mode(&tmp, true);
        let left = tmp.join("left");
        let right = tmp.join("right");
        std::fs::create_dir_all(&left).unwrap();
        std::fs::create_dir_all(&right).unwrap();

        let lf = left.join("secret.ini");
        std::fs::write(&lf, b"key=value\n").unwrap();
        let target_mask = WIN_ATTR_READONLY | WIN_ATTR_HIDDEN | WIN_ATTR_ARCHIVE;
        crate::ops::set_win_attributes(&lf, target_mask).unwrap();

        let cmp = compare_folders(
            &left,
            &right,
            &FolderCompareOptions {
                compare_win_attributes: true,
                ..Default::default()
            },
        )
        .unwrap();
        let plan = plan_folder_sync(&cmp, SyncPreset::UpdateLeftToRight);
        let rep = execute_folder_sync_with_config(
            &left,
            &right,
            &plan.items,
            &SyncOptions {
                permanent_delete: true,
                sync_win_attributes: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(rep.errors.is_empty(), "errors: {:?}", rep.errors);
        assert_eq!(rep.copied_files, 1);

        let rf = right.join("secret.ini");
        assert_eq!(crate::ops::get_win_attributes(&rf).unwrap(), Some(target_mask));

        let _ = crate::ops::set_win_attributes(&lf, 0);
        let _ = crate::ops::set_win_attributes(&rf, 0);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn sync_conflict_policies_handle_skip_keep_newer_keep_larger_and_rename_both() {
        use std::time::SystemTime;

        let make_case = |tag: &str| -> (PathBuf, PathBuf, PathBuf) {
            let tmp = std::env::temp_dir().join(format!(
                "cleardiff_conflict_policy_{tag}_{}_{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let _ = std::fs::remove_dir_all(&tmp);
            let left = tmp.join("left");
            let right = tmp.join("right");
            std::fs::create_dir_all(left.join("docs")).unwrap();
            std::fs::create_dir_all(right.join("docs")).unwrap();
            (tmp, left, right)
        };

        let set_mtime = |path: &Path, secs: u64| {
            let f = std::fs::OpenOptions::new().write(true).open(path).unwrap();
            f.set_modified(UNIX_EPOCH + Duration::from_secs(secs))
                .unwrap();
        };

        let conflict_item = |rel: &str| SyncActionItem {
            rel_path: rel.to_string(),
            is_dir: false,
            action: SyncActionKind::Conflict,
            enabled: false,
            size: 16,
            reason: "conflict".into(),
        };

        // 0. Legacy JSON deserialization compatibility
        let legacy_opts: SyncOptions = serde_json::from_str("{}").unwrap();
        assert_eq!(legacy_opts.conflict_policy, SyncConflictPolicy::Skip);
        let legacy_rep: SyncExecutionReport = serde_json::from_str("{}").unwrap();
        assert_eq!(legacy_rep.conflict_copies_created, 0);

        // 1. Skip: leaves both sides untouched
        {
            let (tmp, left, right) = make_case("skip");
            std::fs::write(left.join("docs/note.txt"), "LEFT_V1").unwrap();
            std::fs::write(right.join("docs/note.txt"), "RIGHT_V2_LONGER").unwrap();
            let rep = execute_folder_sync_with_config(
                &left,
                &right,
                &[conflict_item("docs/note.txt")],
                &SyncOptions {
                    conflict_policy: SyncConflictPolicy::Skip,
                    ..Default::default()
                },
            )
            .unwrap();
            assert!(rep.errors.is_empty());
            assert_eq!(rep.copied_files, 0);
            assert_eq!(rep.skipped_items, 1);
            assert_eq!(rep.conflict_copies_created, 0);
            assert_eq!(
                std::fs::read_to_string(left.join("docs/note.txt")).unwrap(),
                "LEFT_V1"
            );
            assert_eq!(
                std::fs::read_to_string(right.join("docs/note.txt")).unwrap(),
                "RIGHT_V2_LONGER"
            );
            let _ = std::fs::remove_dir_all(&tmp);
        }

        // 2. KeepNewer: copies newer mtime over older side (both directions)
        {
            let (tmp, left, right) = make_case("keep_newer");
            let l_a = left.join("docs/a.txt");
            let r_a = right.join("docs/a.txt");
            std::fs::write(&l_a, "LEFT_NEWER").unwrap();
            std::fs::write(&r_a, "RIGHT_OLDER").unwrap();
            set_mtime(&l_a, 1_700_000_200);
            set_mtime(&r_a, 1_700_000_100);

            let l_b = left.join("docs/b.txt");
            let r_b = right.join("docs/b.txt");
            std::fs::write(&l_b, "LEFT_OLDER").unwrap();
            std::fs::write(&r_b, "RIGHT_NEWER").unwrap();
            set_mtime(&l_b, 1_700_000_100);
            set_mtime(&r_b, 1_700_000_300);

            let rep = execute_folder_sync_with_config(
                &left,
                &right,
                &[conflict_item("docs/a.txt"), conflict_item("docs/b.txt")],
                &SyncOptions {
                    conflict_policy: SyncConflictPolicy::KeepNewer,
                    ..Default::default()
                },
            )
            .unwrap();
            assert!(rep.errors.is_empty(), "errors: {:?}", rep.errors);
            assert_eq!(rep.copied_files, 2);
            assert_eq!(rep.conflict_copies_created, 0);
            assert_eq!(std::fs::read_to_string(&r_a).unwrap(), "LEFT_NEWER");
            assert_eq!(std::fs::read_to_string(&l_b).unwrap(), "RIGHT_NEWER");
            let _ = std::fs::remove_dir_all(&tmp);
        }

        // 3. KeepLarger: copies larger size over smaller side (both directions)
        {
            let (tmp, left, right) = make_case("keep_larger");
            std::fs::write(left.join("docs/big_l.txt"), "LEFT_MUCH_LARGER_CONTENT").unwrap();
            std::fs::write(right.join("docs/big_l.txt"), "small").unwrap();

            std::fs::write(left.join("docs/big_r.txt"), "tiny").unwrap();
            std::fs::write(right.join("docs/big_r.txt"), "RIGHT_MUCH_LARGER_CONTENT").unwrap();

            let rep = execute_folder_sync_with_config(
                &left,
                &right,
                &[
                    conflict_item("docs/big_l.txt"),
                    conflict_item("docs/big_r.txt"),
                ],
                &SyncOptions {
                    conflict_policy: SyncConflictPolicy::KeepLarger,
                    ..Default::default()
                },
            )
            .unwrap();
            assert!(rep.errors.is_empty(), "errors: {:?}", rep.errors);
            assert_eq!(rep.copied_files, 2);
            assert_eq!(rep.conflict_copies_created, 0);
            assert_eq!(
                std::fs::read_to_string(right.join("docs/big_l.txt")).unwrap(),
                "LEFT_MUCH_LARGER_CONTENT"
            );
            assert_eq!(
                std::fs::read_to_string(left.join("docs/big_r.txt")).unwrap(),
                "RIGHT_MUCH_LARGER_CONTENT"
            );
            let _ = std::fs::remove_dir_all(&tmp);
        }

        // 4. RenameBoth: preserves BOTH versions on BOTH sides cleanly, including collision fallback
        {
            let (tmp, left, right) = make_case("rename_both");
            std::fs::write(left.join("docs/spec.md"), "LEFT_SPEC_V1").unwrap();
            std::fs::write(right.join("docs/spec.md"), "RIGHT_SPEC_V2").unwrap();
            // Pre-existing conflict copy on right to verify unique suffix fallback never overwrites
            std::fs::write(
                right.join("docs/spec (conflict-left).md"),
                "EXISTING_CONFLICT_ARCHIVE",
            )
            .unwrap();
            // Extensionless file
            std::fs::write(left.join("README"), "LEFT_README").unwrap();
            std::fs::write(right.join("README"), "RIGHT_README").unwrap();

            let rep = execute_folder_sync_with_config(
                &left,
                &right,
                &[conflict_item("docs/spec.md"), conflict_item("README")],
                &SyncOptions {
                    conflict_policy: SyncConflictPolicy::RenameBoth,
                    verify_after_copy: true,
                    ..Default::default()
                },
            )
            .unwrap();
            assert!(rep.errors.is_empty(), "errors: {:?}", rep.errors);
            assert_eq!(rep.copied_files, 4);
            assert_eq!(rep.conflict_copies_created, 4);
            assert_eq!(rep.verified_files, 4);

            // Originals untouched on both sides
            assert_eq!(
                std::fs::read_to_string(left.join("docs/spec.md")).unwrap(),
                "LEFT_SPEC_V1"
            );
            assert_eq!(
                std::fs::read_to_string(right.join("docs/spec.md")).unwrap(),
                "RIGHT_SPEC_V2"
            );
            // Pre-existing conflict file preserved, new conflict copy gets `-2` suffix
            assert_eq!(
                std::fs::read_to_string(right.join("docs/spec (conflict-left).md")).unwrap(),
                "EXISTING_CONFLICT_ARCHIVE"
            );
            assert_eq!(
                std::fs::read_to_string(right.join("docs/spec (conflict-left-2).md")).unwrap(),
                "LEFT_SPEC_V1"
            );
            assert_eq!(
                std::fs::read_to_string(left.join("docs/spec (conflict-right).md")).unwrap(),
                "RIGHT_SPEC_V2"
            );

            // Extensionless file preserves both versions cleanly
            assert_eq!(
                std::fs::read_to_string(left.join("README")).unwrap(),
                "LEFT_README"
            );
            assert_eq!(
                std::fs::read_to_string(left.join("README (conflict-right)")).unwrap(),
                "RIGHT_README"
            );
            assert_eq!(
                std::fs::read_to_string(right.join("README")).unwrap(),
                "RIGHT_README"
            );
            assert_eq!(
                std::fs::read_to_string(right.join("README (conflict-left)")).unwrap(),
                "LEFT_README"
            );

            let _ = std::fs::remove_dir_all(&tmp);
        }
    }
}
