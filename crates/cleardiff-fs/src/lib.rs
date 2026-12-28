pub mod archive;
pub mod archive_write;
pub mod compare;
pub mod merge;
pub mod mtp;
pub mod ops;
pub mod snapshot;
pub mod sync;

pub use archive::MAX_ARCHIVE_ENTRY_BYTES;
pub use archive_write::{
    apply_zip_mutations, copy_file_into_zip, delete_zip_entry, validate_zip_inner_path,
    write_zip_entry, ArchiveMutation, ArchiveWriteSummary,
};
pub use mtp::{list_portable_devices, PortableDeviceInfo};
pub use compare::{
    compare_folders, compare_folders_with_control, export_folder_diff_csv, export_folder_diff_html,
    export_folder_diff_html_localized, export_folder_diff_patch, find_duplicate_files,
    find_duplicate_files_cancellable, CompareCriteria, DuplicateGroup, FolderCompareOptions,
    FolderCompareProgress, FolderCompareResult, FolderCompareStats, FolderDiffStatus,
    FolderEntryNode, SideFileMeta,
};
pub use merge::{
    compare_folders_three_way, execute_folder_merge, execute_folder_merge_with_options,
    FolderMergeAction, FolderMergeConflict, FolderMergeEntry, FolderMergePlan, FolderMergeReport,
    FolderMergeStats, FolderMergeStatus,
};
pub use ops::{
    batch_rename_entries, copy_entries_to_folder, copy_path, create_dir_path, delete_path,
    delete_path_with_mode, read_archive_entry_bytes, rename_path, touch_path, BatchRenameCase,
    BatchRenameItem, BatchRenameOptions, BatchRenameReport, CopyToFolderReport,
};
pub use snapshot::{
    compute_file_checksum, create_folder_snapshot, save_folder_snapshot, FileChecksumDto,
    FolderSnapshot, FolderSnapshotEntry, SNAPSHOT_FORMAT, SNAPSHOT_VERSION,
};
pub use sync::{
    execute_folder_sync, execute_folder_sync_with_options, plan_folder_sync, SyncActionItem,
    SyncActionKind, SyncExecutionReport, SyncPlan, SyncPreset,
};
