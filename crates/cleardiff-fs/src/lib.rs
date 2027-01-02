pub mod archive;
pub mod archive_write;
pub mod checksum_manifest;
pub mod compare;
pub mod gitignore;
pub mod insights;
pub mod merge;
pub mod mtp;
pub mod ops;
pub mod report;
pub mod snapshot;
pub mod sync;
pub mod sync_db;
pub mod xattr;

pub use archive::{
    list_nested_archive_entries, read_archive_entry_bytes_with_password,
    read_nested_archive_entry_bytes, NestedArchiveEntry, ARCHIVE_ENCRYPTED_ERROR_TAG,
    MAX_ARCHIVE_ENTRY_BYTES, MAX_NESTED_ARCHIVE_DEPTH, MAX_NESTED_ARCHIVE_TOTAL_BYTES,
};
pub use archive_write::{
    apply_archive_batch_ops_any, apply_gzip_batch_ops, apply_sevenz_batch_ops, apply_tar_batch_ops,
    apply_zip_batch_ops, apply_zip_batch_ops_with_password, apply_zip_mutations,
    copy_file_into_zip, delete_zip_entry, rename_zip_entry, validate_zip_inner_path,
    write_zip_entry, ArchiveMutation, ArchiveWriteSummary, ZipBatchOp, ZipMutationReport,
};
pub use checksum_manifest::{
    generate_checksum_manifest, verify_checksum_manifest, ChecksumManifestEntry,
    ChecksumManifestResult, ChecksumVerifyItem, ChecksumVerifyReport, DEFAULT_MANIFEST_MAX_FILES,
    HARD_MANIFEST_MAX_FILES,
};
pub use compare::{
    compare_folders, compare_folders_with_control, effective_timestamp_diff_secs,
    export_folder_diff_csv, export_folder_diff_html, export_folder_diff_html_localized,
    export_folder_diff_patch, find_duplicate_files, find_duplicate_files_cancellable,
    format_win_attributes, AlignmentOverrideRule, ArchiveCompareMode, CompareCriteria,
    DuplicateGroup, FolderCompareOptions, FolderCompareProgress, FolderCompareResult,
    FolderCompareStats, FolderDiffStatus, FolderEntry, FolderEntryNode, ManualAlignmentPair,
    SideFileMeta, WIN_ATTR_ARCHIVE, WIN_ATTR_HIDDEN, WIN_ATTR_READONLY, WIN_ATTR_RHSA_MASK,
    WIN_ATTR_SYSTEM,
};
pub use gitignore::GitIgnoreMatcher;
pub use insights::{
    analyze_folder_insights, DuplicateFileEntry, DuplicateFileGroup, ExtensionSizeStat,
    FolderInsightsReport, LargestDirEntry, LargestFileEntry, DEFAULT_INSIGHTS_MAX_FILES,
    HARD_MAX_INSIGHTS_FILES,
};
pub use merge::{
    compare_folders_three_way, execute_folder_merge, execute_folder_merge_with_options,
    FolderMergeAction, FolderMergeConflict, FolderMergeEntry, FolderMergePlan, FolderMergeReport,
    FolderMergeStats, FolderMergeStatus,
};
pub use mtp::{list_portable_devices, PortableDeviceInfo};
pub use ops::{
    batch_rename_entries, copy_entries_to_folder, copy_folder_structure_only, copy_path,
    create_dir_path, delete_path, delete_path_with_mode, get_win_attributes, move_path,
    read_archive_entry_bytes, rename_path, set_win_attributes, sync_win_attributes, touch_path,
    BatchRenameCase, BatchRenameItem, BatchRenameOptions, BatchRenameReport, CopyStructureReport,
    CopyToFolderReport,
};
pub use report::{
    export_folder_diff_json_summary, export_folder_diff_markdown,
    export_linked_folder_html_report, FolderDiffJsonEntry, FolderDiffJsonSummary,
    FolderDiffSummaryCounts, LinkedHtmlReportResult,
};
pub use snapshot::{
    compute_file_checksum, create_folder_snapshot, save_folder_snapshot, FileChecksumDto,
    FolderSnapshot, FolderSnapshotEntry, SNAPSHOT_FORMAT, SNAPSHOT_VERSION,
};
pub use sync::{
    execute_folder_sync, execute_folder_sync_with_config, execute_folder_sync_with_options,
    export_sync_plan_html, export_sync_plan_html_localized, plan_folder_sync,
    plan_stateful_two_way_sync, SyncActionItem, SyncActionKind, SyncConflictPolicy,
    SyncExecutionReport, SyncExecutionResult, SyncOptions, SyncPlan, SyncPreset,
};
pub use sync_db::{
    build_sync_state_db_from_compare, default_sync_state_db_path, load_sync_state_db,
    save_sync_state_db, SyncStateDb, SyncStateEntry, DEFAULT_STATE_MTIME_TOLERANCE_MS,
    SYNC_STATE_DB_EXT, SYNC_STATE_DB_VERSION,
};
pub use xattr::{
    read_extended_attr_digest, ExtendedAttrDigest, MAX_EXTENDED_ATTRS, MAX_EXTENDED_ATTR_BYTES,
};
