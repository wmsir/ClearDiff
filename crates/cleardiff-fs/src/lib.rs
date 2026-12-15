pub mod archive;
pub mod compare;
pub mod merge;
pub mod ops;
pub mod sync;

pub use archive::MAX_ARCHIVE_ENTRY_BYTES;
pub use compare::{
    compare_folders, export_folder_diff_csv, export_folder_diff_html,
    export_folder_diff_html_localized, find_duplicate_files, CompareCriteria, DuplicateGroup,
    FolderCompareOptions, FolderCompareResult, FolderCompareStats, FolderDiffStatus,
    FolderEntryNode, SideFileMeta,
};
pub use merge::{
    compare_folders_three_way, execute_folder_merge, execute_folder_merge_with_options,
    FolderMergeAction, FolderMergeConflict, FolderMergeEntry, FolderMergePlan, FolderMergeReport,
    FolderMergeStats, FolderMergeStatus,
};
pub use ops::{
    copy_path, create_dir_path, delete_path, delete_path_with_mode, read_archive_entry_bytes,
    rename_path, touch_path,
};
pub use sync::{
    execute_folder_sync, execute_folder_sync_with_options, plan_folder_sync, SyncActionItem,
    SyncActionKind, SyncExecutionReport, SyncPlan, SyncPreset,
};
