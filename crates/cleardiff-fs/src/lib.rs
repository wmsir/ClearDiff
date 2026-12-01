pub mod compare;
pub mod ops;
pub mod sync;

pub use compare::{
    compare_folders, export_folder_diff_csv, export_folder_diff_html, find_duplicate_files,
    CompareCriteria, DuplicateGroup, FolderCompareOptions, FolderCompareResult,
    FolderCompareStats, FolderDiffStatus, FolderEntryNode, SideFileMeta,
};
pub use ops::{
    copy_path, create_dir_path, delete_path, read_archive_entry_bytes, rename_path, touch_path,
};
pub use sync::{
    execute_folder_sync, plan_folder_sync, SyncActionItem, SyncActionKind, SyncExecutionReport,
    SyncPlan, SyncPreset,
};
