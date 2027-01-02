use std::collections::HashMap;
use std::io::{Read as _, Write as _};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use cleardiff_core::{
    append_audit_event, apply_document_extraction_with_options, apply_large_text_window_edits,
    apply_reg_edits_to_file, apply_reg_edits_to_live_key, apply_signed_revocation_attestation,
    archive_kind_from_name, clean_display_path, clear_seat_lease, compare_document_structures,
    compare_office_pages_visual, compare_pdf_pages_visual_with_renderer, compare_registry_sources,
    convert_file_for_compare, create_bak_backup_if_enabled, decode_bytes,
    detect_language_from_path, detect_local_ocr_engine, detect_session_kind,
    effective_text_limit_bytes, encode_text, enforce_policy_on_preferences,
    export_docx_redline_file, export_large_text_patch, find_matching_conversion_rule,
    find_next_large_text_diff_window, import_external_config, inspect_pdf_pages, install_license,
    is_live_registry_path, is_probably_binary, list_live_registry_hives, load_enterprise_policy,
    load_license_status, load_seat_lease, now_epoch_ms, read_active_license_token,
    read_large_text_three_way_window, read_large_text_window_pair, read_recent_audit_entries,
    read_text_file_with_options, remove_workspace_license, render_pdf_page_png_with_renderer,
    replace_in_large_text_file, resolve_user_path, run_local_ocr_on_image, run_local_ocr_on_pdf,
    save_cached_crl, save_seat_lease, search_large_text_file, split_archive_virtual_path,
    split_nested_archive_virtual_path, verify_audit_log, verify_seat_lease_token,
    verify_signed_crl, write_text_file, AppPreferences, ArchiveKind, AuditLogEntry,
    AuditVerifyReport, ConvertedFileResult, DiffReviewComment, DocumentExtractOptions,
    DocumentStructureCompare, DocxRedlineParagraph, DocxRedlineRun, EffectivePolicyDto,
    FileFormatConversionRule, FolderFilterPreset, LargeTextEditSummary, LargeTextLineEdit,
    LargeTextPatchSummary, LargeTextReplaceReport, LargeTextSearchResult, LargeTextThreeWayWindow,
    LargeTextWindowPair, LicenseStatusDto, LineEnding, OcrEngineInfo, OcrEngineKind, OcrOptions,
    OcrResult, OfficeVisualPageCompare, PdfDocumentInfo, PdfPageVisualDiff, RegCompareResult,
    RegEditOp, RenderedPdfPage, SavedSession, SavedWorkspace, SeatLeaseState, SessionKind,
    SessionStoreData, SignedCrlPayload, TextFileDocument, TextFileStats, TextReadOptions,
    DEFAULT_CHUNK_LINES,
};
use cleardiff_remote::{
    build_remote_uri, compare_remote_folders_three_way, compare_sides_with_remote_cancellable,
    connect_remote, copy_remote_recursive, execute_remote_folder_sync, import_system_known_hosts,
    is_remote_uri, join_remote_paths, list_remote_dir, load_aws_credentials_profile,
    normalize_remote_rel_path, parse_ssh_config_for_host, plan_remote_folder_sync,
    read_remote_file, read_remote_file_range, read_remote_text_document, refresh_cloud_oauth_token,
    rename_remote_entry, save_remote_snapshot, set_remote_mtime, start_cloud_oauth_loopback_flow,
    svn_blame, svn_diff, svn_log, sync_remote_to_remote, write_remote_text_document,
    AwsProfileCredentials, CloudOAuthStartRequest, CloudOAuthTokenSet, KnownHostEntry,
    RemoteConnectionConfig, RemoteEntry, RemoteFolderSyncOptions, RemoteProfile, RemoteProtocol,
    RemoteRangeChunk, RemoteRecursiveCopyReport, RemoteSecret, RemoteSyncDirection,
    RemoteTestResult, RemoteToRemoteSyncRequest, RemoteToRemoteSyncResult, SideSource,
    SshConfigHint, SvnBlameLine, SvnLogEntry, DEFAULT_CHECKPOINT_FILENAME,
};
use cleardiff_diff::{
    apply_patch_text, apply_patch_to_directory, build_patch_side_by_side_preview,
    compare_cross_format_configs, compare_semantic, compute_line_detail_alignment, dedupe_lines,
    diff_texts, export_document_redline_html_localized, export_document_redline_html_with_comments,
    export_text_diff_html_localized, export_text_diff_html_with_comments,
    export_three_way_merge_html_localized, export_unified_patch, format_structured_text,
    merge_three_way_structured, merge_three_way_with_anchors, merge_three_way_with_options,
    merge_two_way_lines, parse_unified_patch, replace_text_with_captures,
    CrossFormatCompareResult, DiffRowKind, DirectoryPatchResult, LineDetailAlignment, MergeOptions,
    PatchApplyOptions, PatchApplyResult, PatchVisualPreview, RegexReplaceResult,
    ReportReviewComment, SemanticDiffResult, StructuredFormat, StructuredMergeResult,
    TextDiffOptions, TextDiffResult, ThreeWayMergeResult, TwoWayMergeResult, UnifiedPatch,
};
use cleardiff_fs::{
    analyze_folder_insights, apply_archive_batch_ops_any, batch_rename_entries,
    build_sync_state_db_from_compare, compare_folders, compare_folders_three_way,
    compare_folders_with_control, compute_file_checksum, copy_entries_to_folder,
    copy_file_into_zip, copy_folder_structure_only, copy_path, create_dir_path,
    default_sync_state_db_path, delete_path_with_mode, delete_zip_entry,
    execute_folder_merge_with_options, execute_folder_sync_with_config, export_folder_diff_csv,
    export_folder_diff_html_localized, export_folder_diff_json_summary,
    export_folder_diff_markdown, export_folder_diff_patch, export_linked_folder_html_report,
    export_sync_plan_html_localized, find_duplicate_files_cancellable, generate_checksum_manifest,
    list_nested_archive_entries, list_portable_devices, load_sync_state_db, move_path,
    plan_folder_sync, plan_stateful_two_way_sync, read_nested_archive_entry_bytes, rename_path,
    rename_zip_entry, save_folder_snapshot, save_sync_state_db, touch_path,
    validate_zip_inner_path, verify_checksum_manifest, write_zip_entry, ArchiveWriteSummary,
    BatchRenameOptions, BatchRenameReport, ChecksumManifestResult, ChecksumVerifyReport,
    CopyStructureReport, CopyToFolderReport, DuplicateGroup, FileChecksumDto, FolderCompareOptions,
    FolderCompareProgress, FolderCompareResult, FolderInsightsReport, FolderMergePlan,
    FolderMergeReport, LinkedHtmlReportResult, NestedArchiveEntry, PortableDeviceInfo,
    SyncActionItem, SyncActionKind, SyncConflictPolicy, SyncExecutionReport, SyncOptions, SyncPlan,
    SyncPreset, ZipBatchOp, ZipMutationReport, MAX_ARCHIVE_ENTRY_BYTES,
};
use cleardiff_git::{
    checkout_git_file, compare_git_commit, compare_git_refs, compare_git_refs_merge_base,
    configure_git_external_tool, export_git_diff_html_localized, export_git_diff_patch,
    fetch_pr_diff_patch, find_git_merge_base, get_git_file_blame, get_git_file_history,
    get_git_status_entries, git_abort_merge, git_abort_rebase, git_am_abort, git_am_patch,
    git_bisect_mark, git_bisect_reset, git_bisect_start, git_bisect_status, git_cherry_pick,
    git_commit_amend, git_commit_staged, git_continue_rebase, git_create_branch, git_create_tag,
    git_delete_branch, git_delete_tag, git_fetch_remote, git_format_patch, git_list_reflog,
    git_list_submodules, git_list_tags, git_list_worktrees, git_mark_conflict_resolved,
    git_merge_branch, git_pull_remote, git_push_remote, git_push_tag, git_rebase_todo_preview,
    git_run_interactive_rebase, git_stage_hunk, git_stash_apply, git_stash_drop, git_stash_pop,
    git_stash_push, git_switch_branch, inspect_git_repo, parse_git_virtual_path,
    read_git_conflict_stages, read_git_file_content, search_git_commits, stage_git_file,
    unstage_git_file, GitActionResult, GitBisectStatus, GitBlameLine, GitCommitInfo,
    GitCommitResult, GitCompareResult, GitConflictStages, GitRebaseStep, GitReflogEntry,
    GitRepoInfo, GitStatusEntry, GitSubmoduleStatus, GitTagInfo, GitWorktreeEntry,
    PrDiffPatchResult, GIT_EMPTY_TREE_SHA, REF_INDEX, REF_WORKING_TREE,
};
use cleardiff_hex::{
    apply_binary_patch, apply_hex_edits, compute_hex_checksums, compute_hex_entropy_profile,
    disassemble_hex_slice, export_binary_patch, export_hex_diff_html_localized,
    export_hex_slice_as_code, extract_and_compare_strings, find_and_replace_hex, find_hex_pattern,
    find_hex_regex_ascii, find_hex_wildcard_pattern, find_next_hex_diff, inspect_binary_structure,
    inspect_hex_extended_types, merge_hex_three_way_file, parse_binary_with_custom_template,
    patch_hex_file, read_hex_diff_only_page, read_hex_dual_slice, read_hex_page,
    read_hex_three_way_page, scan_hex_aligned, scan_hex_diff, BinaryPatchApplyReport,
    BinaryPatchReport, BinaryStructureReport, DisasmInstruction, HexAlignedScan, HexBytePatch,
    HexChecksumReport, HexDiffOnlyPage, HexDiffRange, HexDualSlice, HexEditOp, HexEditResult,
    HexEntropyProfile, HexExtendedInspector, HexPageResult, HexPatternSearchResult,
    HexReplaceReport, HexResyncOptions, HexScanSummary, HexSearchMode, HexStringsCompareResult,
    HexThreeWayMergeReport, HexThreeWayPage, DEFAULT_HEX_PAGE_BYTES, MAX_EXPORT_SLICE_BYTES,
    MAX_HEX_PAGE_BYTES,
};
use cleardiff_media::{
    auto_align_images, compare_audio_waveforms, compare_file_info, compare_image_folders_gallery,
    compare_image_metadata, compare_images, compare_images_with_options,
    compose_three_way_image_merge, export_image_diff_html_localized,
    export_image_gallery_html_localized, AudioWaveformCompareResult, FileInfoCompare,
    ImageAlignResult, ImageCompareOptions, ImageCompareResult, ImageCompositeRegion,
    ImageGalleryReport, ImageMetaDto, ImageMetadataCompare, ImageMetadataCompareResult,
};
use cleardiff_table::{
    apply_table_structural_edits, compare_live_db_schemas, compare_live_db_tables,
    compare_sqlite_schemas, compare_table_files, compare_tables, compare_workbook_sheets,
    compile_table_filter_expr, compute_table_group_by, export_merged_table_file,
    export_table_as_xlsx, export_table_diff_html_localized, is_table_editable, list_live_db_tables,
    load_table_from_text_with_options, merge_tables_three_way, save_table_cell_edits_for_sheet,
    test_live_db_connection, LiveDbConfig, LiveDbConnectionStatus, LiveDbSchemaDiffResult,
    LiveDbTableInfo, SheetDiffSummary, SqliteSchemaDiffResult, TableCellEdit, TableCompareOptions,
    TableCompareResult, TableEditResult, TableGroupByResult, TableMergeResult, TableStructuralEdit,
};
use serde::{Deserialize, Serialize};
use tauri::State;
use tauri_plugin_dialog::DialogExt;

use crate::cli::{execute_batch_script_text, BatchScriptRunResult};

use crate::demo::{ensure_demo_workspace, DemoPathsDto};
use crate::ide_vcs_integration::{IdeVcsIntegrationReport, IdeVcsToolStatus};
use crate::shell_integration::{
    get_context_menu_status, register_context_menu, unregister_context_menu, LicenseImportIntent,
    ShellMenuStatus,
};
use crate::storekit_macos::{StoreKitEntitlementStatus, StoreKitProduct, StoreKitPurchaseResult};
use crate::watcher::WatcherManager;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliLaunchArgs {
    pub kind: SessionKind,
    pub left_path: String,
    pub right_path: String,
    pub base_path: Option<String>,
    pub output_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfoDto {
    pub version: String,
    pub platform: String,
    pub arch: String,
    pub workspace_dir: String,
    pub portable: bool,
    pub distribution_channel: String,
}

pub struct RealtimeSyncWatchHandle {
    _watcher: notify::RecommendedWatcher,
    stop_flag: Arc<AtomicBool>,
}

impl RealtimeSyncWatchHandle {
    pub fn stop(&self) {
        self.stop_flag.store(true, Ordering::SeqCst);
    }
}

pub struct AppState {
    pub workspace_dir: PathBuf,
    pub portable: bool,
    pub policy: EffectivePolicyDto,
    pub store: Arc<RwLock<SessionStoreData>>,
    pub store_save_lock: Arc<Mutex<()>>,
    pub cli_launch: RwLock<Option<CliLaunchArgs>>,
    pub pending_open_compares: Mutex<Vec<CliLaunchArgs>>,
    pub pending_license_imports: Mutex<Vec<LicenseImportIntent>>,
    pub open_compare_listener_ready: AtomicBool,
    pub watcher: WatcherManager,
    pub realtime_watchers: Arc<Mutex<HashMap<String, RealtimeSyncWatchHandle>>>,
    pub detached_sessions: Arc<Mutex<HashMap<String, (String, std::time::Instant)>>>,
    pub clipboard: Arc<Mutex<Option<arboard::Clipboard>>>,
    pub cancel_jobs: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
}

impl AppState {
    pub fn new(workspace_dir: PathBuf, portable: bool, cli_launch: Option<CliLaunchArgs>) -> Self {
        let policy = load_enterprise_policy();
        let mut store = SessionStoreData::load(&workspace_dir);
        enforce_policy_on_preferences(&mut store.preferences, &policy);
        Self {
            workspace_dir,
            portable,
            policy,
            store: Arc::new(RwLock::new(store)),
            store_save_lock: Arc::new(Mutex::new(())),
            cli_launch: RwLock::new(cli_launch),
            pending_open_compares: Mutex::new(Vec::new()),
            pending_license_imports: Mutex::new(Vec::new()),
            open_compare_listener_ready: AtomicBool::new(false),
            watcher: WatcherManager::new(),
            realtime_watchers: Arc::new(Mutex::new(HashMap::new())),
            detached_sessions: Arc::new(Mutex::new(HashMap::new())),
            clipboard: Arc::new(Mutex::new(None)),
            cancel_jobs: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn stop_all_realtime_watchers(&self) {
        if let Ok(mut map) = self.realtime_watchers.lock() {
            for (_, handle) in map.drain() {
                handle.stop();
            }
        }
    }

    pub fn enqueue_initial_license_import(&self, path: String) {
        let intent = crate::shell_integration::inspect_license_file_intent(&path);
        if let Ok(mut pending) = self.pending_license_imports.lock() {
            if pending.len() < 16 {
                pending.push(intent);
            }
        }
    }

    pub fn record_audit(
        &self,
        action: &str,
        outcome: &str,
        targets: Vec<String>,
        detail: impl Into<String>,
    ) {
        let enabled = self.policy.enable_audit_log
            || self
                .store
                .read()
                .map(|g| g.preferences.enable_audit_log)
                .unwrap_or(false);
        if !enabled {
            return;
        }
        let ws = self.workspace_dir.clone();
        let custom_path = self.policy.audit_log_path.clone();
        let action_s = action.to_string();
        let outcome_s = outcome.to_string();
        let detail_s: String = detail.into();
        tauri::async_runtime::spawn_blocking(move || {
            let _ = append_audit_event(
                &ws,
                custom_path.as_deref(),
                &action_s,
                &outcome_s,
                targets,
                detail_s,
            );
        });
    }
}

fn brand_dialog_title(title: Option<String>) -> String {
    match title.as_deref().map(str::trim) {
        Some(t) if !t.is_empty() => {
            if t.contains("ClearDiff") || t.contains("明镜比对") {
                t.to_string()
            } else {
                format!("ClearDiff — {t}")
            }
        }
        _ => "ClearDiff".into(),
    }
}

#[tauri::command]
pub async fn get_initial_locale_cmd() -> Option<String> {
    tokio::task::spawn_blocking(detect_initial_locale_blocking)
        .await
        .ok()
        .flatten()
}

fn detect_initial_locale_blocking() -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        #[link(name = "advapi32")]
        extern "system" {
            fn RegGetValueW(
                hkey: isize,
                lp_sub_key: *const u16,
                lp_value: *const u16,
                dw_flags: u32,
                pdw_type: *mut u32,
                pv_data: *mut u8,
                pcb_data: *mut u32,
            ) -> i32;
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GetUserDefaultUILanguage() -> u16;
            fn GetUserDefaultLocaleName(lp_locale_name: *mut u16, cch_locale_name: i32) -> i32;
        }

        const HKEY_CURRENT_USER: isize = 0x8000_0001u32 as i32 as isize;
        const RRF_RT_REG_SZ: u32 = 0x0000_0002;
        let subkey: Vec<u16> = "Software\\FWPT\\ClearDiff\0".encode_utf16().collect();
        let value: Vec<u16> = "InstallLocale\0".encode_utf16().collect();
        let mut reg_buf = [0u16; 64];
        let mut byte_len: u32 = (reg_buf.len() * 2) as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                reg_buf.as_mut_ptr() as *mut u8,
                &mut byte_len,
            )
        };
        if status == 0 && byte_len >= 2 {
            let units = (byte_len as usize / 2).min(reg_buf.len());
            let raw = String::from_utf16_lossy(&reg_buf[..units]);
            let trimmed = raw.trim_matches('\0').trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }

        let lang_id = unsafe { GetUserDefaultUILanguage() };
        let primary = lang_id & 0x03FF;
        let mapped = match primary {
            0x04 => match lang_id {
                0x0404 | 0x0C04 | 0x1404 => Some("zh-TW"),
                _ => Some("zh-CN"),
            },
            0x09 => Some("en"),
            0x07 => Some("de"),
            0x11 => Some("ja"),
            0x39 => Some("hi"),
            0x0C => Some("fr"),
            0x19 => Some("ru"),
            0x10 => Some("it"),
            0x16 => Some("pt"),
            0x12 => Some("ko"),
            0x0A => Some("es"),
            0x1F => Some("tr"),
            0x21 => Some("id"),
            0x13 => Some("nl"),
            0x01 => Some("ar"),
            0x2A => Some("vi"),
            _ => None,
        };
        if let Some(code) = mapped {
            return Some(code.to_string());
        }

        let mut loc_buf = [0u16; 85];
        let len = unsafe { GetUserDefaultLocaleName(loc_buf.as_mut_ptr(), loc_buf.len() as i32) };
        if len > 1 {
            let s = String::from_utf16_lossy(&loc_buf[..(len as usize - 1)]);
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        if let Ok(output) = std::process::Command::new("defaults")
            .args(["read", "-g", "AppleLocale"])
            .output()
        {
            if output.status.success() {
                let s = String::from_utf8_lossy(&output.stdout);
                let trimmed = s.trim().replace('_', "-");
                if !trimmed.is_empty() {
                    return Some(trimmed);
                }
            }
        }
    }

    for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(val) = std::env::var(key) {
            let clean = val
                .split('.')
                .next()
                .unwrap_or("")
                .split('@')
                .next()
                .unwrap_or("")
                .trim()
                .replace('_', "-");
            if !clean.is_empty()
                && !clean.eq_ignore_ascii_case("C")
                && !clean.eq_ignore_ascii_case("POSIX")
            {
                return Some(clean);
            }
        }
    }

    None
}

#[tauri::command]
pub async fn check_for_update_cmd(
    state: State<'_, AppState>,
    channel: Option<String>,
    _custom_endpoint: Option<String>,
) -> Result<crate::updater::UpdateCheckResult, String> {
    if cfg!(feature = "mac-app-store") {
        return Err(
            "Mac App Store 版本通过 App Store 统一更新 / Updates for the Mac App Store edition are delivered exclusively through the App Store"
                .to_string(),
        );
    }
    if state.policy.disable_update_checks {
        return Err(
            "企业策略已禁用更新检查 / Update checks are disabled by enterprise policy".to_string(),
        );
    }
    let ch = channel.unwrap_or_else(|| "stable".to_string());
    // Security: custom update endpoints are strictly IT-policy controlled (`policy.json`);
    // ignore frontend-supplied `_custom_endpoint` to prevent IPC SSRF or allowlist bypass.
    let endpoint = state.policy.update_endpoint_url.clone();
    let prefer_portable = state.portable || crate::updater::is_running_portable();
    tokio::task::spawn_blocking(move || {
        crate::updater::check(&ch, endpoint.as_deref(), prefer_portable)
    })
    .await
    .map_err(|e| format!("检查更新线程异常：{e} / Update check worker failed: {e}"))?
}

#[tauri::command]
pub async fn read_clipboard_text_cmd(state: State<'_, AppState>) -> Result<String, String> {
    let clipboard = Arc::clone(&state.clipboard);
    tokio::task::spawn_blocking(move || {
        let mut guard = clipboard.lock().map_err(map_err)?;
        if guard.is_none() {
            *guard = Some(arboard::Clipboard::new().map_err(map_err)?);
        }
        if let Some(cb) = guard.as_mut() {
            match cb.get_text() {
                Ok(text) => return Ok(text),
                Err(arboard::Error::ContentNotAvailable) => return Ok(String::new()),
                Err(_) => {
                    *guard = None;
                }
            }
        }
        let mut fresh = arboard::Clipboard::new().map_err(map_err)?;
        let res = match fresh.get_text() {
            Ok(text) => Ok(text),
            Err(arboard::Error::ContentNotAvailable) => Ok(String::new()),
            Err(e) => Err(e.to_string()),
        };
        *guard = Some(fresh);
        res
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn write_clipboard_text_cmd(
    state: State<'_, AppState>,
    text: String,
) -> Result<(), String> {
    let clipboard = Arc::clone(&state.clipboard);
    tokio::task::spawn_blocking(move || {
        let mut guard = clipboard.lock().map_err(map_err)?;
        if guard.is_none() {
            *guard = Some(arboard::Clipboard::new().map_err(map_err)?);
        }
        if let Some(cb) = guard.as_mut() {
            if cb.set_text(text.as_str()).is_ok() {
                return Ok(());
            }
            *guard = None;
        }
        let mut fresh = arboard::Clipboard::new().map_err(map_err)?;
        fresh.set_text(text).map_err(map_err)?;
        *guard = Some(fresh);
        Ok(())
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn get_shell_integration_status_cmd() -> Result<ShellMenuStatus, String> {
    if cfg!(feature = "mac-app-store") {
        return Ok(ShellMenuStatus {
            supported: false,
            registered: false,
            platform: std::env::consts::OS.to_string(),
            detail: "Mac App Store App Sandbox edition uses Finder Open With & drag-and-drop"
                .to_string(),
            saved_left_path: None,
        });
    }
    tokio::task::spawn_blocking(get_context_menu_status)
        .await
        .map_err(map_err)
}

#[tauri::command]
pub async fn register_shell_integration_cmd(
    locale: Option<String>,
) -> Result<ShellMenuStatus, String> {
    if cfg!(feature = "mac-app-store") {
        return Err(
            "Mac App Store 沙盒版不支持写入系统右键服务，请使用访达「打开方式」或拖入窗口 / Finder Services registration is unavailable in the sandboxed Mac App Store build; use Open With or drag-and-drop"
                .to_string(),
        );
    }
    tokio::task::spawn_blocking(move || register_context_menu(locale.as_deref().unwrap_or("en-US")))
        .await
        .map_err(map_err)?
}

#[tauri::command]
pub async fn unregister_shell_integration_cmd() -> Result<ShellMenuStatus, String> {
    if cfg!(feature = "mac-app-store") {
        return get_shell_integration_status_cmd().await;
    }
    tokio::task::spawn_blocking(unregister_context_menu)
        .await
        .map_err(map_err)?
}

/// Validates that `raw` is a clean, shell-safe `https://` URL before handing it to the OS launcher.
pub fn validate_https_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 {
        return Err("无效的 URL 长度 / Invalid URL length".into());
    }
    if !trimmed.starts_with("https://") {
        return Err("仅允许打开 https:// 链接 / Only https:// URLs are permitted".into());
    }
    if trimmed.chars().any(|c| {
        c.is_control()
            || c.is_whitespace()
            || matches!(c, '"' | '\'' | '`' | '<' | '>' | '\\' | '|' | ';' | '^')
    }) {
        return Err("URL 包含非法字符 / URL contains disallowed characters".into());
    }
    let rest = &trimmed["https://".len()..];
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') || !authority.contains('.') {
        return Err("无效的 URL 主机名 / Invalid URL host".into());
    }
    if !authority
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'))
    {
        return Err("URL 主机名包含非法字符 / Disallowed characters in URL host".into());
    }
    Ok(trimmed.to_string())
}

/// Validates that `raw` is a clean `https://` or local loopback `http://127.0.0.1` URL
/// before opening it in the OS browser for OAuth 2.0 PKCE authorization.
pub fn validate_oauth_authorize_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 4096 {
        return Err("无效的授权链接长度 / Invalid OAuth authorize URL length".into());
    }
    if trimmed.chars().any(|c| {
        c.is_control()
            || c.is_whitespace()
            || matches!(c, '"' | '\'' | '`' | '<' | '>' | '\\' | '|' | ';' | '^')
    }) {
        return Err("授权链接包含非法字符 / OAuth authorize URL contains disallowed characters".into());
    }
    if let Some(rest) = trimmed.strip_prefix("https://") {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        if authority.is_empty() || authority.contains('@') || !authority.contains('.') {
            return Err("无效的授权链接主机名 / Invalid OAuth URL host".into());
        }
        if !authority
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'))
        {
            return Err("授权链接主机名包含非法字符 / Disallowed characters in OAuth URL host".into());
        }
        return Ok(trimmed.to_string());
    }
    if let Some(rest) = trimmed.strip_prefix("http://") {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        if authority.contains('@') {
            return Err("授权链接不允许携带用户信息 / Userinfo is not allowed in OAuth URL".into());
        }
        let valid_loopback = authority == "127.0.0.1"
            || authority
                .strip_prefix("127.0.0.1:")
                .is_some_and(|p| !p.is_empty() && p.parse::<u16>().is_ok());
        if valid_loopback {
            return Ok(trimmed.to_string());
        }
    }
    Err(
        "OAuth 授权链接仅允许 https:// 或 http://127.0.0.1 / Only https:// or http://127.0.0.1 authorize URLs are permitted"
            .into(),
    )
}

fn open_url_in_system_browser(validated: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", validated])
            .spawn()
            .map_err(map_err)?;
    }
    #[cfg(target_os = "macos")]
    {
        use objc2_app_kit::NSWorkspace;
        use objc2_foundation::{NSString, NSURL};
        let ns_str = NSString::from_str(validated);
        let url = NSURL::URLWithString(&ns_str)
            .ok_or_else(|| "无效的 URL / Invalid URL".to_string())?;
        if !NSWorkspace::sharedWorkspace().openURL(&url) {
            return Err(
                "无法使用系统默认浏览器打开链接 / Failed to open URL via NSWorkspace".into(),
            );
        }
    }
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open")
            .arg(validated)
            .spawn()
            .map_err(map_err)?;
    }
    Ok(())
}

#[tauri::command]
pub async fn open_external_url_cmd(url: String) -> Result<(), String> {
    let validated = validate_https_url(&url)?;
    tokio::task::spawn_blocking(move || {
        let resolved = crate::updater::resolve_client_update_download_url(&validated);
        open_url_in_system_browser(&resolved)
    })
        .await
        .map_err(map_err)?
}

#[tauri::command]
pub async fn watch_active_paths_cmd(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    tab_id: String,
    paths: Vec<String>,
) -> Result<(), String> {
    let watcher = state.watcher.clone();
    tokio::task::spawn_blocking(move || watcher.watch_paths(app, tab_id, paths))
        .await
        .map_err(map_err)?
}

fn map_err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

const MAX_VIRTUAL_BLOB_BYTES: usize = 64 * 1024 * 1024;
const MAX_VIRTUAL_BLOB_CACHE: usize = 8;

/// Reference-counted temp file handle stored inside a private `0o700` per-process cache directory.
/// The underlying file is removed only when BOTH evicted from cache AND dropped by all active
/// concurrent readers (eliminating eviction TOCTOU races and world-readable `/tmp` leaks).
struct TempBlobGuard {
    path: PathBuf,
}

impl Drop for TempBlobGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn virtual_blob_cache_dir() -> &'static PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let parent = crate::shell_integration::shell_ipc_dir();
        let dir = parent.join(format!("vblobs-{}", std::process::id()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
            let mut b = std::fs::DirBuilder::new();
            b.recursive(true).mode(0o700);
            let _ = b.create(&dir);
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        #[cfg(not(unix))]
        {
            let _ = std::fs::create_dir_all(&dir);
        }
        dir
    })
}

type VirtualBlobEntry = (String, Arc<TempBlobGuard>);
static VIRTUAL_BLOB_CACHE: OnceLock<Mutex<Vec<VirtualBlobEntry>>> = OnceLock::new();

fn blob_cache() -> &'static Mutex<Vec<VirtualBlobEntry>> {
    VIRTUAL_BLOB_CACHE.get_or_init(|| Mutex::new(Vec::new()))
}

pub fn cleanup_virtual_blob_cache() {
    if let Some(cache) = VIRTUAL_BLOB_CACHE.get() {
        if let Ok(mut guard) = cache.lock() {
            guard.clear();
        }
    }
    let dir = virtual_blob_cache_dir();
    if dir.is_dir() {
        let _ = std::fs::remove_dir_all(dir);
    }
}

fn cache_lookup_blob(key: &str) -> Option<Arc<TempBlobGuard>> {
    let mut guard = blob_cache().lock().ok()?;
    if let Some(pos) = guard.iter().position(|(k, b)| k == key && b.path.is_file()) {
        let entry = guard.remove(pos);
        let blob = Arc::clone(&entry.1);
        guard.push(entry);
        return Some(blob);
    }
    None
}

fn cache_store_blob(
    key: String,
    ext: &str,
    bytes: &[u8],
) -> cleardiff_core::CoreResult<Arc<TempBlobGuard>> {
    let dir = virtual_blob_cache_dir();
    let _ = std::fs::create_dir_all(dir);
    let tmp_path = dir.join(format!("{}.{ext}", uuid::Uuid::new_v4()));
    #[cfg(unix)]
    let mut file = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&tmp_path)?
    };
    #[cfg(not(unix))]
    let mut file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&tmp_path)?;
    file.write_all(bytes)?;
    drop(file);

    let blob = Arc::new(TempBlobGuard { path: tmp_path });
    if let Ok(mut guard) = blob_cache().lock() {
        if let Some(pos) = guard.iter().position(|(k, _)| k == &key) {
            guard.remove(pos);
        }
        guard.push((key, Arc::clone(&blob)));
        while guard.len() > MAX_VIRTUAL_BLOB_CACHE {
            guard.remove(0);
        }
    }
    Ok(blob)
}

fn file_mtime_token(path: &Path) -> u128 {
    std::fs::metadata(path)
        .ok()
        .map(|m| {
            let len = m.len() as u128;
            let mt = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            mt ^ (len << 64)
        })
        .unwrap_or(0)
}

fn validate_virtual_rel_path(rel: &str) -> Result<String, cleardiff_core::CoreError> {
    if rel.is_empty() || rel.contains('\0') || rel.chars().any(|c| c.is_control()) {
        return Err(cleardiff_core::CoreError::InvalidInput(format!(
            "无效的虚拟相对路径 / Invalid virtual relative path: {rel}"
        )));
    }
    let normalized = rel.replace('\\', "/");
    let path = Path::new(&normalized);
    let mut parts: Vec<String> = Vec::new();
    for comp in path.components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                if s.is_empty() || s.eq_ignore_ascii_case(".git") {
                    return Err(cleardiff_core::CoreError::PermissionDenied(format!(
                        "禁止访问 .git 或非法路径段 / Disallowed path segment: {rel}"
                    )));
                }
                parts.push(s.into_owned());
            }
            Component::Prefix(_)
            | Component::RootDir
            | Component::ParentDir
            | Component::CurDir => {
                return Err(cleardiff_core::CoreError::PermissionDenied(format!(
                    "拒绝绝对/遍历虚拟路径 / Absolute or traversal virtual path rejected: {rel}"
                )));
            }
        }
    }
    if parts.is_empty() {
        return Err(cleardiff_core::CoreError::InvalidInput(
            "虚拟相对路径不能为空 / Virtual relative path cannot be empty".into(),
        ));
    }
    Ok(parts.join("/"))
}

fn is_virtual_archive_path(raw: &str) -> Option<(&str, &str)> {
    let pair = split_archive_virtual_path(raw)?;
    // If an actual file or directory with `!/` in its name exists on disk, treat it as a normal path.
    if Path::new(raw).exists() {
        return None;
    }
    Some(pair)
}

/// Detects a non-nested writable archive virtual entry path (`outer.zip!/inner/file.txt`,
/// `.jar`, `.war`, `.tar`, `.tar.gz`/`.tgz`, `.7z`), returning `(outer_archive_path, inner_rel_path)`.
fn split_writable_archive_virtual_path(raw: &str) -> Option<(&str, &str)> {
    let trimmed = raw.trim().trim_matches('"');
    let (outer, inner) = is_virtual_archive_path(trimmed)?;
    if inner.contains("!/") {
        return None;
    }
    if !matches!(
        archive_kind_from_name(outer),
        Some(ArchiveKind::Zip | ArchiveKind::Tar | ArchiveKind::TarGz | ArchiveKind::SevenZ)
    ) {
        return None;
    }
    Some((outer, inner))
}

fn should_create_bak_on_save(state: &AppState) -> bool {
    state
        .store
        .read()
        .map(|g| g.preferences.create_bak_on_save)
        .unwrap_or(false)
}

fn is_nested_virtual_archive_path(raw: &str) -> Option<Vec<&str>> {
    let parts = split_nested_archive_virtual_path(raw)?;
    if Path::new(raw).exists() {
        return None;
    }
    Some(parts)
}

fn is_readonly_virtual_path(raw: &str) -> bool {
    let trimmed = raw.trim().trim_matches('"');
    parse_git_virtual_path(trimmed).is_some()
        || is_virtual_archive_path(trimmed).is_some()
        || is_nested_virtual_archive_path(trimmed).is_some()
}

fn is_virtual_or_remote_path(raw: &str) -> bool {
    let trimmed = raw.trim().trim_matches('"');
    is_remote_uri(trimmed) || is_readonly_virtual_path(trimmed)
}

fn normalize_archive_virtual_input(raw: &str) -> Result<String, cleardiff_core::CoreError> {
    let trimmed = raw.trim().trim_matches('"');
    if let Some(parts) = split_nested_archive_virtual_path(trimmed) {
        let outer = resolve_user_path(parts[0])?;
        let mut rebuilt = clean_display_path(&outer);
        for seg in &parts[1..] {
            let clean_seg = validate_virtual_rel_path(seg)?;
            rebuilt.push_str("!/");
            rebuilt.push_str(&clean_seg);
        }
        return Ok(rebuilt);
    }
    let resolved = resolve_user_path(trimmed)?;
    Ok(clean_display_path(&resolved))
}

fn validate_single_entry_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.chars().any(|c| c.is_control())
    {
        return Err(format!("无效的名称 / Invalid name: {raw}"));
    }
    Ok(trimmed.to_string())
}

fn resolve_side_source(
    raw: &str,
    workspace_dir: &Path,
    portable: bool,
    policy: &EffectivePolicyDto,
) -> Result<SideSource, String> {
    if is_remote_uri(raw) {
        let (profile, secret, sub_path) =
            crate::remote_store::resolve_remote_uri(workspace_dir, portable, raw)?;
        ensure_remote_protocol_allowed(&profile, policy)?;
        Ok(SideSource::Remote {
            profile,
            secret,
            sub_path,
        })
    } else {
        Ok(SideSource::Local(resolve_user_path(raw).map_err(map_err)?))
    }
}

fn validate_report_output_path(path: &str) -> cleardiff_core::CoreResult<PathBuf> {
    if is_readonly_virtual_path(path) {
        return Err(cleardiff_core::CoreError::PermissionDenied(
            "无法直接将报告写入只读虚拟路径（Git 历史版本或压缩包条目） / Cannot write report to read-only virtual path"
                .into(),
        ));
    }
    let resolved = resolve_user_path(path)?;
    if cleardiff_core::document::document_format_of_path(&resolved).is_some()
        || cleardiff_core::document::document_format_of_name(path).is_some()
    {
        return Err(cleardiff_core::CoreError::PermissionDenied(
            "不能将报告覆盖写入 Word / PDF / 演示文稿 / RTF 文档原文件，请使用 .html / .csv / .patch / .txt / .md / Cannot overwrite an Office, PDF, or RTF document with a report"
                .into(),
        ));
    }
    Ok(resolved)
}

fn run_git_command(repo_root: &Path, args: &[&str]) -> std::io::Result<std::process::Output> {
    cleardiff_git::repo::git_command(Some(repo_root))
        .args(args)
        .output()
}

static GIT_INDEX_PATH_CACHE: OnceLock<Mutex<HashMap<PathBuf, PathBuf>>> = OnceLock::new();

fn resolve_git_index_path(repo_root: &Path) -> PathBuf {
    let cache = GIT_INDEX_PATH_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some(p) = guard.get(repo_root) {
            return p.clone();
        }
    }
    let resolved = run_git_command(repo_root, &["rev-parse", "--git-path", "index"])
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|s| {
            let p = PathBuf::from(s);
            if p.is_absolute() {
                p
            } else {
                repo_root.join(p)
            }
        })
        .unwrap_or_else(|| repo_root.join(".git").join("index"));
    if let Ok(mut guard) = cache.lock() {
        if guard.len() >= 64 {
            guard.clear();
        }
        guard.insert(repo_root.to_path_buf(), resolved.clone());
    }
    resolved
}

fn read_git_blob_bytes_bounded(
    repo_root: &Path,
    git_ref: &str,
    rel_norm: &str,
    allow_missing_as_empty: bool,
) -> cleardiff_core::CoreResult<Vec<u8>> {
    let spec = if git_ref == REF_INDEX {
        format!(":{rel_norm}")
    } else {
        format!("{git_ref}:{rel_norm}")
    };
    if let Ok(sz_out) = run_git_command(repo_root, &["cat-file", "-s", spec.as_str()]) {
        if sz_out.status.success() {
            if let Ok(sz) = String::from_utf8_lossy(&sz_out.stdout)
                .trim()
                .parse::<usize>()
            {
                if sz > MAX_VIRTUAL_BLOB_BYTES {
                    return Err(cleardiff_core::CoreError::FileTooLarge(format!(
                        "Git 对象体积 ({sz} B) 超过 64 MB 限制 / Git object exceeds 64 MB limit"
                    )));
                }
            }
        }
    }
    let output = cleardiff_git::repo::run_git_bounded(
        Some(repo_root),
        &[],
        &["show", "--no-textconv", spec.as_str()],
        MAX_VIRTUAL_BLOB_BYTES as u64,
        rel_norm,
    )?;
    if output.status.success() {
        Ok(output.stdout)
    } else if allow_missing_as_empty {
        Ok(Vec::new())
    } else {
        Err(cleardiff_core::CoreError::NotFound(format!(
            "Git 版本 '{git_ref}' 中不存在文件 / File not found in Git ref '{git_ref}': {rel_norm}"
        )))
    }
}

struct MaterializedPath {
    path: PathBuf,
    _blob_guard: Option<Arc<TempBlobGuard>>,
}

impl MaterializedPath {
    fn as_path(&self) -> &Path {
        &self.path
    }
}

/// RAII handle for any materialized comparison side (local file, `git::` blob,
/// single/nested `!/` archive entry, or `remote://` file). Any newly created temp file
/// is automatically deleted when dropped, while preserving its original file extension.
struct MaterializedPathGuard {
    path: PathBuf,
    _owned_temp: Option<TempBlobGuard>,
    _cached_blob: Option<Arc<TempBlobGuard>>,
}

impl MaterializedPathGuard {
    fn as_path(&self) -> &Path {
        &self.path
    }
}

fn write_owned_temp_file(ext: &str, bytes: &[u8]) -> Result<TempBlobGuard, String> {
    let dir = virtual_blob_cache_dir();
    let _ = std::fs::create_dir_all(dir);
    let tmp_path = dir.join(format!("{}.{ext}", uuid::Uuid::new_v4()));
    #[cfg(unix)]
    let mut file = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&tmp_path)
            .map_err(map_err)?
    };
    #[cfg(not(unix))]
    let mut file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&tmp_path)
        .map_err(map_err)?;
    if let Err(e) = file.write_all(bytes) {
        drop(file);
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e.to_string());
    }
    drop(file);
    Ok(TempBlobGuard { path: tmp_path })
}

fn safe_temp_ext(rel_norm: &str) -> &str {
    Path::new(rel_norm)
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| e.len() <= 12 && e.chars().all(|c| c.is_ascii_alphanumeric()))
        .unwrap_or("bin")
}

fn materialize_maybe_git_path(
    raw: &str,
    allow_missing_as_empty: bool,
) -> cleardiff_core::CoreResult<MaterializedPath> {
    if let Some((repo, git_ref, rel)) = parse_git_virtual_path(raw) {
        let repo_root = resolve_user_path(repo)?;
        let ref_trimmed = git_ref.trim();
        if ref_trimmed.is_empty()
            || ref_trimmed.starts_with('-')
            || ref_trimmed
                .chars()
                .any(|c| c.is_control() || c.is_whitespace())
        {
            return Err(cleardiff_core::CoreError::InvalidInput(format!(
                "无效的 Git 虚拟路径 / Invalid Git virtual path: {raw}"
            )));
        }
        let rel_norm = validate_virtual_rel_path(rel)?;

        if ref_trimmed == REF_WORKING_TREE {
            let disk_path =
                cleardiff_git::repo::resolve_confined_worktree_path(&repo_root, &rel_norm)?;
            if disk_path.is_file() {
                return Ok(MaterializedPath {
                    path: disk_path,
                    _blob_guard: None,
                });
            }
            if !allow_missing_as_empty {
                return Err(cleardiff_core::CoreError::NotFound(format!(
                    "工作区中不存在文件 / File not found in working tree: {rel_norm}"
                )));
            }
        }

        let cache_key = if ref_trimmed == REF_INDEX {
            let idx_path = resolve_git_index_path(&repo_root);
            let idx_tok = file_mtime_token(&idx_path);
            format!("git:{raw}:{allow_missing_as_empty}:idx={idx_tok}")
        } else {
            format!("git:{raw}:{allow_missing_as_empty}")
        };
        if let Some(blob) = cache_lookup_blob(&cache_key) {
            return Ok(MaterializedPath {
                path: blob.path.clone(),
                _blob_guard: Some(blob),
            });
        }

        let bytes = if ref_trimmed == GIT_EMPTY_TREE_SHA || ref_trimmed == REF_WORKING_TREE {
            if !allow_missing_as_empty {
                return Err(cleardiff_core::CoreError::NotFound(format!(
                    "Git 版本 '{ref_trimmed}' 中不存在文件 / File absent in Git ref '{ref_trimmed}': {rel_norm}"
                )));
            }
            Vec::new()
        } else {
            read_git_blob_bytes_bounded(&repo_root, ref_trimmed, &rel_norm, allow_missing_as_empty)?
        };

        let blob = cache_store_blob(cache_key, safe_temp_ext(&rel_norm), &bytes)?;
        return Ok(MaterializedPath {
            path: blob.path.clone(),
            _blob_guard: Some(blob),
        });
    }

    if let Some(parts) = is_nested_virtual_archive_path(raw) {
        let normalized = normalize_archive_virtual_input(raw)?;
        let final_seg = parts.last().copied().unwrap_or("");
        let outer_path = resolve_user_path(parts[0])?;
        let tok = file_mtime_token(&outer_path);
        let cache_key = format!("arch:{normalized}:{allow_missing_as_empty}:t={tok}");
        if let Some(blob) = cache_lookup_blob(&cache_key) {
            return Ok(MaterializedPath {
                path: blob.path.clone(),
                _blob_guard: Some(blob),
            });
        }
        let bytes = match read_nested_archive_entry_bytes(&normalized, None) {
            Ok(b) => {
                if b.len() > MAX_VIRTUAL_BLOB_BYTES {
                    return Err(cleardiff_core::CoreError::FileTooLarge(
                        "压缩包条目体积超过 64 MB 限制 / Archive entry exceeds 64 MB limit".into(),
                    ));
                }
                b
            }
            Err(_) if allow_missing_as_empty => Vec::new(),
            Err(e) => return Err(e),
        };
        let blob = cache_store_blob(cache_key, safe_temp_ext(final_seg), &bytes)?;
        return Ok(MaterializedPath {
            path: blob.path.clone(),
            _blob_guard: Some(blob),
        });
    }

    Ok(MaterializedPath {
        path: resolve_user_path(raw)?,
        _blob_guard: None,
    })
}

fn materialize_side_path_to_temp(
    raw_path: &str,
    workspace_dir: &Path,
    portable: bool,
    policy: &EffectivePolicyDto,
    archive_password: Option<&str>,
    allow_missing_as_empty: bool,
) -> Result<MaterializedPathGuard, String> {
    if is_remote_uri(raw_path) {
        let (profile, secret, sub_path) =
            crate::remote_store::resolve_remote_uri(workspace_dir, portable, raw_path)?;
        ensure_remote_protocol_allowed(&profile, policy)?;
        let bytes = match read_remote_file(&profile, &secret, &sub_path) {
            Ok(b) => {
                if b.len() > MAX_VIRTUAL_BLOB_BYTES {
                    return Err(
                        "远程文件体积超过 64 MB 限制 / Remote file exceeds 64 MB limit".into(),
                    );
                }
                b
            }
            Err(_) if allow_missing_as_empty => Vec::new(),
            Err(e) => return Err(e),
        };
        let guard = write_owned_temp_file(safe_temp_ext(&sub_path), &bytes)?;
        let path = guard.path.clone();
        return Ok(MaterializedPathGuard {
            path,
            _owned_temp: Some(guard),
            _cached_blob: None,
        });
    }

    if let Some(parts) = is_nested_virtual_archive_path(raw_path) {
        let normalized = normalize_archive_virtual_input(raw_path).map_err(map_err)?;
        let final_seg = parts.last().copied().unwrap_or("");
        let bytes = match read_nested_archive_entry_bytes(&normalized, archive_password) {
            Ok(b) => {
                if b.len() > MAX_VIRTUAL_BLOB_BYTES {
                    return Err(
                        "压缩包条目体积超过 64 MB 限制 / Archive entry exceeds 64 MB limit".into(),
                    );
                }
                b
            }
            Err(_) if allow_missing_as_empty => Vec::new(),
            Err(e) => return Err(e.to_string()),
        };
        let guard = write_owned_temp_file(safe_temp_ext(final_seg), &bytes)?;
        let path = guard.path.clone();
        return Ok(MaterializedPathGuard {
            path,
            _owned_temp: Some(guard),
            _cached_blob: None,
        });
    }

    let m = materialize_maybe_git_path(raw_path, allow_missing_as_empty).map_err(map_err)?;
    Ok(MaterializedPathGuard {
        path: m.path,
        _owned_temp: None,
        _cached_blob: m._blob_guard,
    })
}

#[tauri::command]
pub async fn get_app_info_cmd(state: State<'_, AppState>) -> Result<AppInfoDto, String> {
    Ok(AppInfoDto {
        version: env!("CARGO_PKG_VERSION").to_string(),
        platform: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        workspace_dir: clean_display_path(&state.workspace_dir),
        portable: state.portable,
        distribution_channel: if cfg!(feature = "mac-app-store") {
            "macAppStore".to_string()
        } else {
            "direct".to_string()
        },
    })
}

#[tauri::command]
pub async fn export_diagnostics_cmd(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<Option<String>, String> {
    let default_name = format!(
        "cleardiff-diagnostics-{}.txt",
        chrono::Utc::now().format("%Y%m%d-%H%M%S")
    );
    let builder = app
        .dialog()
        .file()
        .set_title(brand_dialog_title(Some(
            "导出本地诊断信息 / Export Diagnostics".into(),
        )))
        .set_file_name(default_name)
        .add_filter("Diagnostics Report", &["txt", "log"]);
    let (tx, rx) = tokio::sync::oneshot::channel();
    builder.save_file(move |p| {
        let _ = tx.send(p.and_then(|fp| fp.into_path().ok()));
    });
    let Some(picked) = rx.await.map_err(map_err)? else {
        return Ok(None);
    };
    let workspace_dir = state.workspace_dir.clone();
    let portable = state.portable;
    tokio::task::spawn_blocking(move || {
        let report = crate::diagnostics::build_diagnostics_report(&workspace_dir, portable);
        cleardiff_core::atomic_write_bytes(&picked, report.as_bytes()).map_err(map_err)?;
        crate::diagnostics::log_event("INFO", "User exported local diagnostics report");
        Ok(Some(clean_display_path(&picked)))
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn get_cli_launch_args_cmd(
    state: State<'_, AppState>,
) -> Result<Option<CliLaunchArgs>, String> {
    Ok(state.cli_launch.write().ok().and_then(|mut g| g.take()))
}

#[tauri::command]
pub async fn drain_pending_open_compares_cmd(
    state: State<'_, AppState>,
) -> Result<Vec<CliLaunchArgs>, String> {
    let Ok(mut pending) = state.pending_open_compares.lock() else {
        state
            .open_compare_listener_ready
            .store(true, Ordering::Release);
        return Ok(Vec::new());
    };
    state
        .open_compare_listener_ready
        .store(true, Ordering::Release);
    Ok(std::mem::take(&mut *pending))
}

#[tauri::command]
pub async fn drain_pending_license_imports_cmd(
    state: State<'_, AppState>,
) -> Result<Vec<LicenseImportIntent>, String> {
    let Ok(mut pending) = state.pending_license_imports.lock() else {
        return Ok(Vec::new());
    };
    Ok(std::mem::take(&mut *pending))
}

#[tauri::command]
pub async fn pick_file_cmd(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    title: Option<String>,
    filter_name: Option<String>,
    extensions: Option<Vec<String>>,
) -> Result<Option<String>, String> {
    let mut builder = app.dialog().file().set_title(brand_dialog_title(title));
    if let (Some(name), Some(exts)) = (filter_name, extensions) {
        if !exts.is_empty() {
            let refs: Vec<&str> = exts.iter().map(String::as_str).collect();
            builder = builder.add_filter(name, &refs);
        }
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    builder.pick_file(move |p| {
        let _ = tx.send(p.and_then(|fp| fp.into_path().ok()));
    });
    let picked = rx.await.map_err(map_err)?;
    Ok(picked.map(|p| {
        let cleaned = clean_display_path(&p);
        let ws = state.workspace_dir.clone();
        let bookmark_path = cleaned.clone();
        tauri::async_runtime::spawn_blocking(move || {
            crate::macos_bookmarks::remember_path(&ws, &bookmark_path);
        });
        cleaned
    }))
}

#[tauri::command]
pub async fn pick_folder_cmd(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    title: Option<String>,
) -> Result<Option<String>, String> {
    let builder = app.dialog().file().set_title(brand_dialog_title(title));
    let (tx, rx) = tokio::sync::oneshot::channel();
    builder.pick_folder(move |p| {
        let _ = tx.send(p.and_then(|fp| fp.into_path().ok()));
    });
    let picked = rx.await.map_err(map_err)?;
    Ok(picked.map(|p| {
        let cleaned = clean_display_path(&p);
        let ws = state.workspace_dir.clone();
        let bookmark_path = cleaned.clone();
        tauri::async_runtime::spawn_blocking(move || {
            crate::macos_bookmarks::remember_path(&ws, &bookmark_path);
        });
        cleaned
    }))
}

#[tauri::command]
pub async fn save_file_dialog_cmd(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    title: Option<String>,
    default_name: Option<String>,
    filter_name: Option<String>,
    extensions: Option<Vec<String>>,
) -> Result<Option<String>, String> {
    let mut builder = app.dialog().file().set_title(brand_dialog_title(title));
    if let Some(name) = default_name {
        builder = builder.set_file_name(name);
    }
    if let (Some(name), Some(exts)) = (filter_name, extensions) {
        if !exts.is_empty() {
            let refs: Vec<&str> = exts.iter().map(String::as_str).collect();
            builder = builder.add_filter(name, &refs);
        }
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    builder.save_file(move |p| {
        let _ = tx.send(p.and_then(|fp| fp.into_path().ok()));
    });
    let picked = rx.await.map_err(map_err)?;
    Ok(picked.map(|p| {
        let cleaned = clean_display_path(&p);
        let ws = state.workspace_dir.clone();
        let bookmark_path = cleaned.clone();
        tauri::async_runtime::spawn_blocking(move || {
            crate::macos_bookmarks::remember_path(&ws, &bookmark_path);
        });
        cleaned
    }))
}

#[tauri::command]
pub async fn reveal_in_explorer_cmd(path: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        let resolved = resolve_user_path(&path).map_err(map_err)?;
        if !resolved.exists() {
            return Err(format!(
                "路径不存在 / Path does not exist: {}",
                clean_display_path(&resolved)
            ));
        }
        let abs = std::fs::canonicalize(&resolved).unwrap_or(resolved);
        let clean = clean_display_path(&abs);
        if clean.contains('"') || clean.chars().any(|c| c.is_control()) {
            return Err("路径包含非法字符 / Path contains disallowed characters".into());
        }
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            let win_path = clean.replace('/', "\\");
            if abs.is_file() {
                std::process::Command::new("explorer")
                    .raw_arg(format!("/select,\"{win_path}\""))
                    .spawn()
                    .map_err(map_err)?;
            } else {
                std::process::Command::new("explorer")
                    .arg(&win_path)
                    .spawn()
                    .map_err(map_err)?;
            }
        }
        #[cfg(target_os = "macos")]
        {
            use objc2_app_kit::NSWorkspace;
            use objc2_foundation::{NSArray, NSString, NSURL};
            let ns_path = NSString::from_str(&clean);
            let url = NSURL::fileURLWithPath(&ns_path);
            let ws = NSWorkspace::sharedWorkspace();
            if abs.is_file() || !ws.openURL(&url) {
                let urls = NSArray::from_slice(&[&*url]);
                ws.activateFileViewerSelectingURLs(&urls);
            }
        }
        #[cfg(target_os = "linux")]
        {
            let dir = if abs.is_file() {
                abs.parent().unwrap_or(&abs)
            } else {
                &abs
            };
            let dir_clean = clean_display_path(dir);
            std::process::Command::new("xdg-open")
                .arg(&dir_clean)
                .spawn()
                .map_err(map_err)?;
        }
        Ok(())
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn detect_session_kind_cmd(
    left_path: String,
    right_path: String,
    base_path: Option<String>,
) -> Result<SessionKind, String> {
    tokio::task::spawn_blocking(move || {
        let is_reg = |p: &str| {
            crate::shell_integration::is_reg_file_path(p) || is_live_registry_path(p)
        };
        let l_trim = left_path.trim();
        let r_trim = right_path.trim();
        if base_path.as_deref().map(str::trim).unwrap_or("").is_empty()
            && ((is_reg(l_trim) && (r_trim.is_empty() || is_reg(r_trim)))
                || (l_trim.is_empty() && is_reg(r_trim)))
        {
            return SessionKind::RegistryCompare;
        }
        detect_session_kind(
            Path::new(&left_path),
            Path::new(&right_path),
            base_path.as_deref().map(Path::new),
        )
    })
    .await
    .map_err(map_err)
}

#[tauri::command]
pub async fn load_session_store_cmd(state: State<'_, AppState>) -> Result<SessionStoreData, String> {
    let guard = state.store.read().map_err(map_err)?;
    Ok(guard.clone())
}

async fn persist_store_snapshot(
    state: &AppState,
    bookmark_paths: Vec<String>,
) -> Result<(), String> {
    let ws = state.workspace_dir.clone();
    let store = state.store.clone();
    let save_lock = state.store_save_lock.clone();
    tokio::task::spawn_blocking(move || {
        crate::macos_bookmarks::remember_paths_batch(&ws, &bookmark_paths);
        let _io_guard = save_lock.lock().map_err(map_err)?;
        let snapshot = {
            let guard = store.read().map_err(map_err)?;
            guard.clone()
        };
        snapshot.save(&ws).map_err(map_err)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn upsert_session_cmd(
    state: State<'_, AppState>,
    session: SavedSession,
) -> Result<SavedSession, String> {
    let mut bookmarks = vec![session.left_path.clone(), session.right_path.clone()];
    if let Some(ref b) = session.base_path {
        bookmarks.push(b.clone());
    }
    if let Some(ref o) = session.output_path {
        bookmarks.push(o.clone());
    }
    let saved = {
        let mut guard = state.store.write().map_err(map_err)?;
        guard.upsert_session(session)
    };
    persist_store_snapshot(&state, bookmarks).await?;
    Ok(saved)
}

#[tauri::command]
pub async fn delete_session_cmd(state: State<'_, AppState>, id: String) -> Result<bool, String> {
    let removed = {
        let mut guard = state.store.write().map_err(map_err)?;
        guard.delete_session(&id)
    };
    persist_store_snapshot(&state, Vec::new()).await?;
    Ok(removed)
}

#[tauri::command]
pub async fn record_recent_cmd(
    state: State<'_, AppState>,
    kind: SessionKind,
    left_path: String,
    right_path: String,
    base_path: Option<String>,
) -> Result<SessionStoreData, String> {
    let mut bookmarks = vec![left_path.clone(), right_path.clone()];
    if let Some(ref b) = base_path {
        bookmarks.push(b.clone());
    }
    let snapshot = {
        let mut guard = state.store.write().map_err(map_err)?;
        guard.record_recent(kind, left_path, right_path, base_path);
        guard.clone()
    };
    persist_store_snapshot(&state, bookmarks).await?;
    Ok(snapshot)
}

#[tauri::command]
pub async fn delete_recent_cmd(
    state: State<'_, AppState>,
    id: String,
) -> Result<SessionStoreData, String> {
    let snapshot = {
        let mut guard = state.store.write().map_err(map_err)?;
        guard.delete_recent(&id);
        guard.clone()
    };
    persist_store_snapshot(&state, Vec::new()).await?;
    Ok(snapshot)
}

#[tauri::command]
pub async fn clear_recents_cmd(state: State<'_, AppState>) -> Result<SessionStoreData, String> {
    let snapshot = {
        let mut guard = state.store.write().map_err(map_err)?;
        guard.clear_recents();
        guard.clone()
    };
    persist_store_snapshot(&state, Vec::new()).await?;
    Ok(snapshot)
}

#[tauri::command]
pub async fn save_preferences_cmd(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    mut preferences: AppPreferences,
) -> Result<AppPreferences, String> {
    enforce_policy_on_preferences(&mut preferences, &state.policy);
    let prev_locale = {
        let mut guard = state.store.write().map_err(map_err)?;
        let prev = guard.preferences.locale.clone();
        guard.preferences = preferences.clone();
        prev
    };
    persist_store_snapshot(&state, Vec::new()).await?;
    #[cfg(target_os = "macos")]
    if prev_locale != preferences.locale {
        crate::refresh_macos_menu(&app, &preferences.locale);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (app, prev_locale);
    Ok(preferences)
}

#[tauri::command]
pub async fn upsert_filter_preset_cmd(
    state: State<'_, AppState>,
    preset: FolderFilterPreset,
) -> Result<Vec<FolderFilterPreset>, String> {
    let list = {
        let mut guard = state.store.write().map_err(map_err)?;
        guard.upsert_filter_preset(preset).map_err(map_err)?
    };
    persist_store_snapshot(&state, Vec::new()).await?;
    Ok(list)
}

#[tauri::command]
pub async fn upsert_workspace_cmd(
    state: State<'_, AppState>,
    workspace: SavedWorkspace,
) -> Result<Vec<SavedWorkspace>, String> {
    let mut bookmarks = Vec::new();
    for tab in &workspace.tabs {
        if !tab.left_path.is_empty() {
            bookmarks.push(tab.left_path.clone());
        }
        if !tab.right_path.is_empty() {
            bookmarks.push(tab.right_path.clone());
        }
        if let Some(ref b) = tab.base_path {
            bookmarks.push(b.clone());
        }
    }
    let list = {
        let mut guard = state.store.write().map_err(map_err)?;
        guard.upsert_workspace(workspace).map_err(map_err)?;
        guard.workspaces.clone()
    };
    persist_store_snapshot(&state, bookmarks).await?;
    Ok(list)
}

#[tauri::command]
pub async fn delete_workspace_cmd(
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<SavedWorkspace>, String> {
    let list = {
        let mut guard = state.store.write().map_err(map_err)?;
        guard.delete_workspace(&id);
        guard.workspaces.clone()
    };
    persist_store_snapshot(&state, Vec::new()).await?;
    Ok(list)
}

#[tauri::command]
pub async fn delete_filter_preset_cmd(
    state: State<'_, AppState>,
    name: String,
) -> Result<Vec<FolderFilterPreset>, String> {
    let out = {
        let mut guard = state.store.write().map_err(map_err)?;
        guard.delete_filter_preset(&name);
        guard.folder_filter_presets.clone()
    };
    persist_store_snapshot(&state, Vec::new()).await?;
    Ok(out)
}

#[tauri::command]
pub async fn ensure_demo_workspace_cmd(state: State<'_, AppState>) -> Result<DemoPathsDto, String> {
    let ws = state.workspace_dir.clone();
    tokio::task::spawn_blocking(move || ensure_demo_workspace(&ws))
        .await
        .map_err(map_err)?
        .map_err(map_err)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TextReadDocumentOptionsDto {
    pub include_comments_and_headers: Option<bool>,
    pub include_formatting: bool,
    pub include_media_manifest: bool,
    pub enable_ocr_fallback: bool,
    pub ocr_language: Option<String>,
    pub ocr_binary_path: Option<String>,
}

fn build_document_extract_options(
    pdf_password: Option<String>,
    extract_options: Option<&TextReadDocumentOptionsDto>,
    policy: &EffectivePolicyDto,
) -> Result<(DocumentExtractOptions, bool), String> {
    let mut doc_opts = DocumentExtractOptions {
        pdf_password,
        ..Default::default()
    };
    let mut has_rich_or_ocr = false;
    if let Some(ext) = extract_options {
        if ext.enable_ocr_fallback && policy.disable_ocr {
            return Err(
                "企业 IT 策略已禁用本地 OCR 文本识别 / Local OCR is disabled by enterprise policy"
                    .into(),
            );
        }
        if let Some(inc) = ext.include_comments_and_headers {
            doc_opts.include_comments_and_headers = inc;
            if !inc {
                has_rich_or_ocr = true;
            }
        }
        doc_opts.include_formatting = ext.include_formatting;
        doc_opts.include_media_manifest = ext.include_media_manifest;
        doc_opts.enable_ocr_fallback = !policy.disable_ocr && ext.enable_ocr_fallback;
        doc_opts.ocr_language = ext
            .ocr_language
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        doc_opts.ocr_binary_path = ext
            .ocr_binary_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if doc_opts.include_formatting
            || doc_opts.include_media_manifest
            || doc_opts.enable_ocr_fallback
        {
            has_rich_or_ocr = true;
        }
    }
    Ok((doc_opts, has_rich_or_ocr))
}

fn ensure_remote_protocol_allowed(
    profile: &RemoteProfile,
    policy: &EffectivePolicyDto,
) -> Result<(), String> {
    if policy.disable_cloud_drives && profile.protocol.is_cloud() {
        return Err(format!(
            "企业 IT 策略已禁用云盘连接 ({}) / Cloud storage connectors ({}) are disabled by enterprise policy",
            profile.protocol.label(),
            profile.protocol.label(),
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextFileDto {
    #[serde(flatten)]
    pub document: TextFileDocument,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub converted_by_rule: Option<String>,
}

impl From<TextFileDocument> for TextFileDto {
    fn from(document: TextFileDocument) -> Self {
        Self {
            document,
            converted_by_rule: None,
        }
    }
}

fn filter_conversion_rules_for_runtime(
    rules: Vec<FileFormatConversionRule>,
) -> Vec<FileFormatConversionRule> {
    if cfg!(feature = "mac-app-store") {
        rules
            .into_iter()
            .filter(|r| {
                r.builtin
                    .as_deref()
                    .map(str::trim)
                    .is_some_and(|b| !b.is_empty())
            })
            .collect()
    } else {
        rules
    }
}

#[tauri::command]
pub async fn read_text_file_cmd(
    state: State<'_, AppState>,
    path: String,
    encoding_override: Option<String>,
    pdf_password: Option<String>,
    extract_options: Option<TextReadDocumentOptionsDto>,
    archive_password: Option<String>,
) -> Result<TextFileDto, String> {
    let (doc_opts, has_rich_or_ocr) = build_document_extract_options(
        pdf_password.clone(),
        extract_options.as_ref(),
        &state.policy,
    )?;
    if is_remote_uri(&path) {
        let dir = state.workspace_dir.clone();
        let portable = state.portable;
        let policy = state.policy.clone();
        return tokio::task::spawn_blocking(move || {
            let (profile, secret, sub_path) =
                crate::remote_store::resolve_remote_uri(&dir, portable, &path)?;
            ensure_remote_protocol_allowed(&profile, &policy)?;
            let file_name = sub_path
                .rsplit('/')
                .next()
                .unwrap_or(&sub_path)
                .to_string();
            if has_rich_or_ocr
                && cleardiff_core::document::document_format_of_name(&file_name).is_some()
            {
                let raw = connect_remote(&profile, &secret)?.read_bytes(&sub_path)?;
                let mut doc = TextFileDocument {
                    language: "plaintext".into(),
                    path,
                    file_name,
                    content: String::new(),
                    encoding: "UTF-8".into(),
                    has_bom: false,
                    line_ending: "LF".into(),
                    byte_size: raw.len() as u64,
                    line_count: 0,
                    is_binary: false,
                    read_only: true,
                    modified_ms: None,
                    source_format: String::new(),
                    extraction_note: String::new(),
                };
                apply_document_extraction_with_options(&mut doc, &raw, &doc_opts)
                    .map_err(map_err)?;
                return Ok(TextFileDto::from(doc));
            }
            read_remote_text_document(
                &profile,
                &secret,
                &sub_path,
                encoding_override.as_deref(),
                pdf_password,
            )
            .map(TextFileDto::from)
        })
        .await
        .map_err(map_err)?;
    }
    let (max_bytes, conversion_rules) = state
        .store
        .read()
        .map(|g| {
            (
                effective_text_limit_bytes(&g.preferences, &state.policy),
                filter_conversion_rules_for_runtime(g.preferences.file_format_converters.clone()),
            )
        })
        .unwrap_or_else(|_| (cleardiff_core::encoding::MAX_TEXT_FILE_BYTES, Vec::new()));
    read_text_file_inner(
        path,
        encoding_override,
        pdf_password,
        doc_opts,
        has_rich_or_ocr,
        max_bytes,
        archive_password,
        conversion_rules,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn read_text_file_inner(
    path: String,
    encoding_override: Option<String>,
    pdf_password: Option<String>,
    doc_opts: DocumentExtractOptions,
    has_rich_or_ocr: bool,
    max_bytes: u64,
    archive_password: Option<String>,
    conversion_rules: Vec<FileFormatConversionRule>,
) -> Result<TextFileDto, String> {
    tokio::task::spawn_blocking(move || {
        // Support virtual Git blob paths formatted as `git::<repo>::<ref>::<rel_path>`
        if let Some((repo, git_ref, rel)) = parse_git_virtual_path(&path) {
            let rel_norm = rel.replace('\\', "/");
            let file_name = rel_norm.rsplit('/').next().unwrap_or(&rel_norm).to_string();
            let is_doc = cleardiff_core::document::document_format_of_name(&file_name).is_some();
            let enc_ovr = encoding_override
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if enc_ovr.is_some() || (is_doc && (has_rich_or_ocr || pdf_password.is_some())) {
                let materialized = materialize_maybe_git_path(&path, true)?;
                let file = std::fs::File::open(materialized.as_path())?;
                let mut raw = Vec::new();
                file.take(MAX_VIRTUAL_BLOB_BYTES as u64 + 1)
                    .read_to_end(&mut raw)?;
                if raw.len() > MAX_VIRTUAL_BLOB_BYTES {
                    return Err(cleardiff_core::CoreError::FileTooLarge(
                        "Git 文件体积超过 64 MB 限制 / Git file exceeds 64 MB limit".into(),
                    ));
                }
                let read_only = git_ref.trim() != REF_WORKING_TREE;
                if is_doc {
                    let mut doc = TextFileDocument {
                        language: "plaintext".to_string(),
                        path,
                        file_name,
                        content: String::new(),
                        encoding: "UTF-8".to_string(),
                        has_bom: false,
                        line_ending: "LF".to_string(),
                        byte_size: raw.len() as u64,
                        line_count: 0,
                        is_binary: false,
                        read_only: true,
                        modified_ms: None,
                        source_format: String::new(),
                        extraction_note: String::new(),
                    };
                    apply_document_extraction_with_options(&mut doc, &raw, &doc_opts)?;
                    return Ok(TextFileDto::from(doc));
                }
                let is_binary = is_probably_binary(&raw);
                let (content, encoding, has_bom, line_ending) = decode_bytes(&raw, enc_ovr);
                let line_count = if content.is_empty() {
                    0
                } else {
                    content.split('\n').count()
                };
                return Ok(TextFileDto::from(TextFileDocument {
                    language: detect_language_from_path(&rel_norm),
                    path,
                    file_name,
                    content,
                    encoding,
                    has_bom,
                    line_ending: line_ending.as_str().to_string(),
                    byte_size: raw.len() as u64,
                    line_count,
                    is_binary,
                    read_only,
                    modified_ms: None,
                    source_format: String::new(),
                    extraction_note: String::new(),
                }));
            }
            return read_git_file_content(Path::new(repo), git_ref, rel).map(TextFileDto::from);
        }
        // Support single and nested virtual archive paths (`archive.zip!/inner.tar.gz!/file.txt`)
        if let Some(parts) = is_nested_virtual_archive_path(&path) {
            let normalized_virt = normalize_archive_virtual_input(&path)?;
            let inner_norm = validate_virtual_rel_path(parts.last().copied().unwrap_or(""))?;
            let raw =
                read_nested_archive_entry_bytes(&normalized_virt, archive_password.as_deref())?;
            if raw.len() > MAX_VIRTUAL_BLOB_BYTES {
                return Err(cleardiff_core::CoreError::FileTooLarge(
                    "压缩包条目体积超过 64 MB 限制 / Archive entry exceeds 64 MB limit".into(),
                ));
            }
            let file_name = inner_norm
                .rsplit('/')
                .next()
                .unwrap_or(&inner_norm)
                .to_string();
            if cleardiff_core::document::document_format_of_name(&file_name).is_some() {
                let mut doc = TextFileDocument {
                    language: "plaintext".to_string(),
                    path,
                    file_name,
                    content: String::new(),
                    encoding: "UTF-8".to_string(),
                    has_bom: false,
                    line_ending: "LF".to_string(),
                    byte_size: raw.len() as u64,
                    line_count: 0,
                    is_binary: false,
                    read_only: true,
                    modified_ms: None,
                    source_format: String::new(),
                    extraction_note: String::new(),
                };
                apply_document_extraction_with_options(&mut doc, &raw, &doc_opts)?;
                return Ok(TextFileDto::from(doc));
            }
            let is_binary = is_probably_binary(&raw);
            let (content, encoding, has_bom, line_ending) =
                decode_bytes(&raw, encoding_override.as_deref());
            let line_count = if content.is_empty() {
                0
            } else {
                content.split('\n').count()
            };
            // Allow direct in-place editing & save-back for non-nested writable archive text entries
            // (.zip/.jar/.war/.apk, .tar, .tar.gz/.tgz, .7z)
            let archive_writable = !is_binary
                && split_writable_archive_virtual_path(&path).is_some_and(|(outer, _)| {
                    let is_tar_family = matches!(
                        archive_kind_from_name(outer),
                        Some(ArchiveKind::Tar | ArchiveKind::TarGz)
                    );
                    let no_pw = archive_password
                        .as_deref()
                        .map(str::trim)
                        .unwrap_or("")
                        .is_empty();
                    (is_tar_family || no_pw)
                        && resolve_user_path(outer)
                            .ok()
                            .and_then(|p| std::fs::metadata(p).ok())
                            .is_some_and(|m| !m.permissions().readonly())
                });
            return Ok(TextFileDto::from(TextFileDocument {
                language: detect_language_from_path(&inner_norm),
                path,
                file_name,
                content,
                encoding,
                has_bom,
                line_ending: line_ending.as_str().to_string(),
                byte_size: raw.len() as u64,
                line_count,
                is_binary,
                read_only: !archive_writable,
                modified_ms: None,
                source_format: String::new(),
                extraction_note: String::new(),
            }));
        }
        let resolved = resolve_user_path(&path)?;
        let is_office_or_pdf =
            cleardiff_core::document::document_format_of_path(&resolved).is_some();
        if has_rich_or_ocr && is_office_or_pdf {
            if !resolved.is_file() {
                return Err(cleardiff_core::CoreError::NotFound(
                    resolved.display().to_string(),
                ));
            }
            let cap_bytes = max_bytes.clamp(16 * 1024 * 1024, 512 * 1024 * 1024);
            let cap_mb = cap_bytes / (1024 * 1024);
            let meta = std::fs::metadata(&resolved)?;
            if meta.len() > cap_bytes {
                return Err(cleardiff_core::CoreError::FileTooLarge(format!(
                    "{} 超过文本对比上限 {cap_mb}MB / exceeds {cap_mb}MB text limit",
                    resolved.display()
                )));
            }
            let file = std::fs::File::open(&resolved)?;
            let mut raw = Vec::with_capacity((meta.len() as usize).min(4 * 1024 * 1024));
            file.take(cap_bytes.saturating_add(1))
                .read_to_end(&mut raw)?;
            if raw.len() as u64 > cap_bytes {
                return Err(cleardiff_core::CoreError::FileTooLarge(format!(
                    "{} 超过文本对比上限 {cap_mb}MB / exceeds {cap_mb}MB text limit",
                    resolved.display()
                )));
            }
            let display = clean_display_path(&resolved);
            let file_name = resolved
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();
            let modified_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64);
            let mut doc = TextFileDocument {
                language: "plaintext".to_string(),
                path: display,
                file_name,
                content: String::new(),
                encoding: "UTF-8".to_string(),
                has_bom: false,
                line_ending: LineEnding::Lf.as_str().to_string(),
                byte_size: raw.len() as u64,
                line_count: 0,
                is_binary: false,
                read_only: true,
                modified_ms,
                source_format: String::new(),
                extraction_note: String::new(),
            };
            apply_document_extraction_with_options(&mut doc, &raw, &doc_opts)?;
            return Ok(TextFileDto::from(doc));
        }
        // B10: Apply enabled built-in or external file format converter for matching local files
        if !is_office_or_pdf
            && resolved.is_file()
            && find_matching_conversion_rule(&resolved, &conversion_rules).is_some()
        {
            if let Some(converted) = convert_file_for_compare(&resolved, &conversion_rules)? {
                let display = clean_display_path(&resolved);
                let file_name = resolved
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_string();
                let meta = std::fs::metadata(&resolved).ok();
                let byte_size = meta
                    .as_ref()
                    .map(|m| m.len())
                    .unwrap_or(converted.content.len() as u64);
                let modified_ms = meta
                    .as_ref()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as i64);
                let line_count = if converted.content.is_empty() {
                    0
                } else {
                    converted.content.split('\n').count()
                };
                let language = if converted.suggested_language.trim().is_empty() {
                    "plaintext".to_string()
                } else {
                    converted.suggested_language
                };
                let extraction_note = if converted.truncated {
                    format!(
                        "已通过转换规则「{}」提取可比对文本（内容已截断至 16 MiB 上限，只读保护原文件） / Converted via '{}' (truncated to 16 MiB cap; read-only to protect original file)",
                        converted.rule_name, converted.rule_name
                    )
                } else {
                    format!(
                        "已通过转换规则「{}」提取可比对文本（只读保护原文件） / Converted via '{}' (read-only to protect original file)",
                        converted.rule_name, converted.rule_name
                    )
                };
                let doc = TextFileDocument {
                    path: display,
                    file_name,
                    content: converted.content,
                    encoding: "UTF-8".to_string(),
                    has_bom: false,
                    line_ending: LineEnding::Lf.as_str().to_string(),
                    byte_size,
                    line_count,
                    language,
                    is_binary: false,
                    read_only: true,
                    modified_ms,
                    source_format: converted.rule_id,
                    extraction_note,
                };
                return Ok(TextFileDto {
                    document: doc,
                    converted_by_rule: Some(converted.rule_name),
                });
            }
        }
        let read_opts = TextReadOptions {
            encoding_override,
            max_bytes: Some(max_bytes),
            pdf_password,
        };
        read_text_file_with_options(&resolved, &read_opts).map(TextFileDto::from)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn preview_external_conversion_cmd(
    state: State<'_, AppState>,
    path: String,
    rule: Option<FileFormatConversionRule>,
) -> Result<Option<ConvertedFileResult>, String> {
    let rules = match rule {
        Some(mut custom_rule) => {
            let is_builtin = custom_rule
                .builtin
                .as_deref()
                .map(str::trim)
                .is_some_and(|b| !b.is_empty());
            if cfg!(feature = "mac-app-store") && !is_builtin {
                return Err(
                    "Mac App Store 沙盒版不支持调用外部命令行格式转换器 / External CLI format converters are unavailable in the sandboxed Mac App Store edition"
                        .into(),
                );
            }
            custom_rule.enabled = true;
            vec![custom_rule]
        }
        None => {
            let saved = state
                .store
                .read()
                .map(|g| g.preferences.file_format_converters.clone())
                .unwrap_or_default();
            filter_conversion_rules_for_runtime(saved)
        }
    };
    tokio::task::spawn_blocking(move || {
        let resolved = resolve_user_path(&path)?;
        let mut effective_rules = rules;
        if effective_rules.len() == 1 && effective_rules[0].extensions.is_empty() {
            if let Some(ext) = resolved.extension().and_then(|e| e.to_str()) {
                effective_rules[0].extensions.push(ext.to_ascii_lowercase());
            }
        }
        convert_file_for_compare(&resolved, &effective_rules)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn read_large_text_window_cmd(
    left_path: String,
    right_path: String,
    window_index: usize,
    lines_per_window: Option<usize>,
    left_encoding: Option<String>,
    right_encoding: Option<String>,
) -> Result<LargeTextWindowPair, String> {
    tokio::task::spawn_blocking(move || {
        let lp = resolve_user_path(&left_path)?;
        let rp = resolve_user_path(&right_path)?;
        read_large_text_window_pair(
            &lp,
            &rp,
            window_index,
            lines_per_window.unwrap_or(DEFAULT_CHUNK_LINES),
            left_encoding.as_deref(),
            right_encoding.as_deref(),
        )
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn find_next_large_text_diff_window_cmd(
    left_path: String,
    right_path: String,
    from_window: usize,
    lines_per_window: Option<usize>,
) -> Result<Option<usize>, String> {
    tokio::task::spawn_blocking(move || {
        let lp = resolve_user_path(&left_path)?;
        let rp = resolve_user_path(&right_path)?;
        find_next_large_text_diff_window(
            &lp,
            &rp,
            from_window,
            lines_per_window.unwrap_or(DEFAULT_CHUNK_LINES),
        )
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn search_large_text_file_cmd(
    path: String,
    query: String,
    case_sensitive: Option<bool>,
    is_regex: Option<bool>,
    start_line: Option<usize>,
    max_matches: Option<usize>,
    encoding_override: Option<String>,
) -> Result<LargeTextSearchResult, String> {
    tokio::task::spawn_blocking(move || {
        let p = resolve_user_path(&path)?;
        search_large_text_file(
            &p,
            &query,
            case_sensitive.unwrap_or(false),
            is_regex.unwrap_or(false),
            start_line.unwrap_or(1),
            max_matches.unwrap_or(200),
            encoding_override.as_deref(),
        )
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn apply_large_text_window_edits_cmd(
    state: State<'_, AppState>,
    path: String,
    edits: Vec<LargeTextLineEdit>,
    encoding_override: Option<String>,
) -> Result<LargeTextEditSummary, String> {
    if is_readonly_virtual_path(&path) || is_remote_uri(&path) {
        return Err(
            "无法直接流式编辑只读虚拟路径或远程大文件 / Cannot stream-edit read-only virtual or remote file"
                .into(),
        );
    }
    let create_bak = should_create_bak_on_save(&state);
    if let Ok(p) = resolve_user_path(&path) {
        state.watcher.mark_self_write(&p);
    }
    let summary = tokio::task::spawn_blocking(move || {
        let p = resolve_user_path(&path)?;
        if !edits.is_empty() {
            create_bak_backup_if_enabled(&p, create_bak)?;
        }
        apply_large_text_window_edits(&p, &edits, encoding_override.as_deref())
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.watcher.mark_self_write(Path::new(&summary.path));
    state.record_audit(
        "large_text_edit",
        "ok",
        vec![summary.path.clone()],
        format!(
            "edits={}, removed={}, inserted={}, bytes={}",
            summary.edits_applied,
            summary.lines_removed,
            summary.lines_inserted,
            summary.new_byte_size
        ),
    );
    Ok(summary)
}

#[tauri::command]
pub async fn export_large_text_patch_cmd(
    state: State<'_, AppState>,
    left_path: String,
    right_path: String,
    output_path: String,
    encoding_override: Option<String>,
) -> Result<LargeTextPatchSummary, String> {
    if let Ok(out) = validate_report_output_path(&output_path) {
        state.watcher.mark_self_write(&out);
    }
    let summary = tokio::task::spawn_blocking(move || {
        let lp = resolve_user_path(&left_path)?;
        let rp = resolve_user_path(&right_path)?;
        let out = validate_report_output_path(&output_path)?;
        export_large_text_patch(&lp, &rp, &out, encoding_override.as_deref())
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.watcher.mark_self_write(Path::new(&summary.output_path));
    Ok(summary)
}

#[tauri::command]
pub async fn save_text_file_cmd(
    state: State<'_, AppState>,
    path: String,
    content: String,
    encoding: String,
    line_ending: String,
    with_bom: bool,
    archive_password: Option<String>,
) -> Result<TextFileStats, String> {
    let create_bak = should_create_bak_on_save(&state);
    if is_remote_uri(&path) {
        let dir = state.workspace_dir.clone();
        let portable = state.portable;
        let policy = state.policy.clone();
        let path_for_res = path.clone();
        let line_count = if content.is_empty() {
            0
        } else {
            content.split('\n').count()
        };
        let byte_size = content.len() as u64;
        let le = match line_ending.to_ascii_uppercase().as_str() {
            "CRLF" => LineEnding::CrLf,
            "CR" => LineEnding::Cr,
            _ => LineEnding::Lf,
        };
        let enc_for_res = encoding.clone();
        let le_str = le.as_str().to_string();
        tokio::task::spawn_blocking(move || {
            let (profile, secret, sub_path) =
                crate::remote_store::resolve_remote_uri(&dir, portable, &path)?;
            ensure_remote_protocol_allowed(&profile, &policy)?;
            write_remote_text_document(&profile, &secret, &sub_path, &content, &encoding, with_bom, le)
        })
        .await
        .map_err(map_err)??;
        state.record_audit("save_remote_text", "ok", vec![path_for_res.clone()], "saved remote file");
        return Ok(TextFileStats {
            path: path_for_res,
            byte_size,
            line_count,
            encoding: enc_for_res,
            has_bom: with_bom,
            line_ending: le_str,
        });
    }
    // Direct save-back for non-nested writable archive virtual entries
    // (.zip/.jar/.war/.apk, .tar, .tar.gz/.tgz, .7z)
    if let Some((outer_raw, inner_raw)) = split_writable_archive_virtual_path(&path) {
        let outer_owned = outer_raw.to_string();
        let inner_owned = inner_raw.to_string();
        if let Ok(outer_p) = resolve_user_path(&outer_owned) {
            state.watcher.mark_self_write(&outer_p);
        }
        let path_for_res = path.clone();
        let enc_for_res = encoding.clone();
        let le_str = LineEnding::from_label(&line_ending).as_str().to_string();
        let line_count = if content.is_empty() {
            0
        } else {
            content.split('\n').count()
        };
        let (outer_clean, byte_size, report) = tokio::task::spawn_blocking(move || {
            let outer_archive = resolve_user_path(&outer_owned)?;
            let entry_rel = validate_zip_inner_path(&inner_owned)?;
            let bytes = encode_text(&content, &encoding, &line_ending, with_bom);
            if bytes.len() as u64 > MAX_ARCHIVE_ENTRY_BYTES {
                return Err(cleardiff_core::CoreError::FileTooLarge(
                    "写入压缩包的文本体积超出上限 / Archive text entry exceeds size limit".into(),
                ));
            }
            let byte_len = bytes.len() as u64;
            let pw = archive_password.as_deref().filter(|s| !s.is_empty());
            let report = apply_archive_batch_ops_any(
                &outer_archive,
                &[ZipBatchOp::WriteBytes { entry_rel, bytes }],
                pw,
                create_bak,
            )?;
            Ok::<(String, u64, ZipMutationReport), cleardiff_core::CoreError>((
                clean_display_path(&outer_archive),
                byte_len,
                report,
            ))
        })
        .await
        .map_err(map_err)?
        .map_err(map_err)?;
        state.watcher.mark_self_write(Path::new(&outer_clean));
        state.record_audit(
            "save_archive_text",
            "ok",
            vec![path_for_res.clone()],
            format!(
                "bytes={}, lines={}, archive_bytes={}",
                byte_size, line_count, report.archive_size_bytes
            ),
        );
        return Ok(TextFileStats {
            path: path_for_res,
            byte_size,
            line_count,
            encoding: enc_for_res,
            has_bom: with_bom,
            line_ending: le_str,
        });
    }
    if let Ok(p) = resolve_user_path(&path) {
        state.watcher.mark_self_write(&p);
    }
    let res = tokio::task::spawn_blocking(move || {
        if is_readonly_virtual_path(&path) {
            return Err(cleardiff_core::CoreError::PermissionDenied(
                "无法直接覆盖只读虚拟路径（Git 历史版本或只读压缩包条目），请使用另存为 / Cannot overwrite read-only virtual path".into(),
            ));
        }
        let resolved = resolve_user_path(&path)?;
        if cleardiff_core::document::document_format_of_path(&resolved).is_none() {
            create_bak_backup_if_enabled(&resolved, create_bak)?;
        }
        write_text_file(&resolved, &content, &encoding, &line_ending, with_bom)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.watcher.mark_self_write(Path::new(&res.path));
    state.record_audit(
        "save_text",
        "ok",
        vec![res.path.clone()],
        format!("bytes={}, lines={}", res.byte_size, res.line_count),
    );
    Ok(res)
}

#[tauri::command]
pub async fn diff_texts_cmd(
    left: String,
    right: String,
    options: Option<TextDiffOptions>,
) -> Result<TextDiffResult, String> {
    tokio::task::spawn_blocking(move || {
        let opts = options.unwrap_or_default();
        diff_texts(&left, &right, &opts)
    })
    .await
    .map_err(map_err)
}

#[tauri::command]
pub async fn merge_three_way_cmd(
    left: String,
    base: String,
    right: String,
    options: Option<MergeOptions>,
) -> Result<ThreeWayMergeResult, String> {
    tokio::task::spawn_blocking(move || {
        let opts = options.unwrap_or_default();
        if !opts.manual_anchors.is_empty() {
            merge_three_way_with_anchors(&left, &base, &right, &opts, &opts.manual_anchors)
        } else {
            merge_three_way_with_options(&left, &base, &right, &opts)
        }
    })
    .await
    .map_err(map_err)
}

#[tauri::command]
pub async fn merge_three_way_structured_cmd(
    left_text: String,
    base_text: String,
    right_text: String,
    format: Option<StructuredFormat>,
    file_hint: Option<String>,
) -> Result<StructuredMergeResult, String> {
    tokio::task::spawn_blocking(move || {
        merge_three_way_structured(
            &left_text,
            &base_text,
            &right_text,
            format.unwrap_or(StructuredFormat::Auto),
            file_hint.as_deref(),
        )
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn compute_line_detail_alignment_cmd(
    left_line: String,
    right_line: String,
) -> Result<LineDetailAlignment, String> {
    tokio::task::spawn_blocking(move || compute_line_detail_alignment(&left_line, &right_line))
        .await
        .map_err(map_err)
}

#[tauri::command]
pub async fn merge_two_way_lines_cmd(
    left_text: String,
    right_text: String,
    options: Option<TextDiffOptions>,
) -> Result<TwoWayMergeResult, String> {
    tokio::task::spawn_blocking(move || {
        let opts = options.unwrap_or_default();
        merge_two_way_lines(&left_text, &right_text, &opts)
    })
    .await
    .map_err(map_err)
}

#[tauri::command]
pub async fn build_patch_side_by_side_preview_cmd(
    patch_text: String,
) -> Result<PatchVisualPreview, String> {
    tokio::task::spawn_blocking(move || build_patch_side_by_side_preview(&patch_text))
        .await
        .map_err(map_err)?
        .map_err(map_err)
}

#[tauri::command]
pub async fn parse_unified_patch_cmd(patch_text: String) -> Result<UnifiedPatch, String> {
    tokio::task::spawn_blocking(move || parse_unified_patch(&patch_text))
        .await
        .map_err(map_err)?
        .map_err(map_err)
}

#[tauri::command]
pub async fn apply_unified_patch_cmd(
    original: String,
    patch_text: String,
    file_index: Option<usize>,
    options: Option<PatchApplyOptions>,
) -> Result<PatchApplyResult, String> {
    tokio::task::spawn_blocking(move || {
        let opts = options.unwrap_or_default();
        apply_patch_text(&original, &patch_text, file_index.unwrap_or(0), &opts)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn apply_patch_to_directory_cmd(
    state: State<'_, AppState>,
    root_dir: String,
    patch_text: String,
    dry_run: bool,
    reverse: bool,
) -> Result<DirectoryPatchResult, String> {
    if !dry_run {
        if let Ok(r) = resolve_user_path(&root_dir) {
            state.watcher.mark_self_write_dir(&r);
        }
    }
    let root_audit = root_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        let root = resolve_user_path(&root_dir)?;
        apply_patch_to_directory(&root, &patch_text, dry_run, reverse)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    if !dry_run {
        if let Ok(r) = resolve_user_path(&root_audit) {
            state.watcher.mark_self_write_dir(&r);
        }
        state.record_audit(
            "apply_patch_directory",
            if res.clean { "ok" } else { "failed" },
            vec![root_audit],
            format!(
                "total={}, succeeded={}, failed={}, reverse={}, applied={}, rolled_back={}",
                res.files_total,
                res.files_succeeded,
                res.files_failed,
                res.reverse,
                res.applied,
                res.rolled_back
            ),
        );
    }
    Ok(res)
}

#[tauri::command]
pub async fn export_unified_patch_cmd(
    left_label: String,
    right_label: String,
    left: String,
    right: String,
    context_radius: Option<usize>,
) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        export_unified_patch(
            &left_label,
            &right_label,
            &left,
            &right,
            context_radius.unwrap_or(3),
        )
    })
    .await
    .map_err(map_err)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn export_text_diff_html_cmd(
    state: State<'_, AppState>,
    title: String,
    left_label: String,
    right_label: String,
    left: String,
    right: String,
    options: Option<TextDiffOptions>,
    locale: Option<String>,
) -> Result<String, String> {
    let active_locale = locale
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            state
                .store
                .read()
                .map(|g| g.preferences.locale.clone())
                .unwrap_or_else(|_| "auto".to_string())
        });
    tokio::task::spawn_blocking(move || {
        let opts = options.unwrap_or_default();
        let diff = diff_texts(&left, &right, &opts);
        export_text_diff_html_localized(&title, &left_label, &right_label, &diff, &active_locale)
    })
    .await
    .map_err(map_err)
}

struct CancelJobGuard {
    registry: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
    job_id: String,
}

impl Drop for CancelJobGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = self.registry.lock() {
            map.remove(&self.job_id);
        }
    }
}

fn register_cancel_job(
    registry: &Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
    job_id: Option<&str>,
) -> Option<(Arc<AtomicBool>, CancelJobGuard)> {
    let id = job_id?.trim();
    if id.is_empty() {
        return None;
    }
    let flag = Arc::new(AtomicBool::new(false));
    if let Ok(mut map) = registry.lock() {
        map.insert(id.to_string(), flag.clone());
    }
    Some((
        flag,
        CancelJobGuard {
            registry: registry.clone(),
            job_id: id.to_string(),
        },
    ))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct FolderCompareProgressEvent {
    job_id: String,
    phase: String,
    scanned: usize,
    done: usize,
    total: usize,
    current: String,
}

#[tauri::command]
pub async fn cancel_scan_job_cmd(
    state: State<'_, AppState>,
    job_id: String,
) -> Result<bool, String> {
    let id = job_id.trim();
    if id.is_empty() {
        return Ok(false);
    }
    if let Ok(map) = state.cancel_jobs.lock() {
        if let Some(flag) = map.get(id) {
            flag.store(true, Ordering::Relaxed);
            return Ok(true);
        }
    }
    Ok(false)
}

#[tauri::command]
pub async fn compare_folders_cmd(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    left_root: String,
    right_root: String,
    options: Option<FolderCompareOptions>,
    job_id: Option<String>,
) -> Result<FolderCompareResult, String> {
    use tauri::Emitter as _;
    let (cancel_flag, _cancel_guard) =
        register_cancel_job(&state.cancel_jobs, job_id.as_deref()).unzip();
    let progress_job_id = job_id.unwrap_or_default();
    if is_remote_uri(&left_root) || is_remote_uri(&right_root) {
        let dir = state.workspace_dir.clone();
        let portable = state.portable;
        let policy = state.policy.clone();
        return tokio::task::spawn_blocking(move || {
            if cancel_flag
                .as_ref()
                .is_some_and(|f| f.load(Ordering::Relaxed))
            {
                return Err(cleardiff_core::CoreError::Cancelled.to_string());
            }
            let left_src = resolve_side_source(&left_root, &dir, portable, &policy)?;
            let right_src = resolve_side_source(&right_root, &dir, portable, &policy)?;
            if cancel_flag
                .as_ref()
                .is_some_and(|f| f.load(Ordering::Relaxed))
            {
                return Err(cleardiff_core::CoreError::Cancelled.to_string());
            }
            let opts = options.unwrap_or_default();
            if progress_job_id.trim().is_empty() {
                compare_sides_with_remote_cancellable(left_src, right_src, &opts, cancel_flag, None)
            } else {
                let emit_app = app;
                let emit_job_id = progress_job_id;
                let cb = move |processed: u64, rel: &str| {
                    if processed == 1 || (processed & 15) == 0 {
                        let payload = FolderCompareProgressEvent {
                            job_id: emit_job_id.clone(),
                            phase: "compare".to_string(),
                            scanned: processed as usize,
                            done: processed as usize,
                            total: 0,
                            current: rel.to_string(),
                        };
                        let _ = emit_app.emit("folder-compare-progress", &payload);
                        let _ = emit_app.emit("scan-progress", &payload);
                    }
                };
                compare_sides_with_remote_cancellable(
                    left_src,
                    right_src,
                    &opts,
                    cancel_flag,
                    Some(&cb),
                )
            }
        })
        .await
        .map_err(map_err)?;
    }
    tokio::task::spawn_blocking(move || {
        let l = resolve_user_path(&left_root)?;
        let r = resolve_user_path(&right_root)?;
        let opts = options.unwrap_or_default();
        if progress_job_id.trim().is_empty() {
            compare_folders_with_control(
                &l,
                &r,
                &opts,
                cancel_flag.as_deref(),
                None::<fn(FolderCompareProgress)>,
            )
        } else {
            let emit_app = app;
            let emit_job_id = progress_job_id;
            compare_folders_with_control(
                &l,
                &r,
                &opts,
                cancel_flag.as_deref(),
                Some(move |p: FolderCompareProgress| {
                    let payload = FolderCompareProgressEvent {
                        job_id: emit_job_id.clone(),
                        phase: p.phase,
                        scanned: p.scanned,
                        done: p.done,
                        total: p.total,
                        current: p.current,
                    };
                    let _ = emit_app.emit("folder-compare-progress", &payload);
                    let _ = emit_app.emit("scan-progress", &payload);
                }),
            )
        }
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn plan_folder_sync_cmd(
    state: State<'_, AppState>,
    left_root: String,
    right_root: String,
    preset: SyncPreset,
    options: Option<FolderCompareOptions>,
    use_stateful_two_way_db: Option<bool>,
) -> Result<SyncPlan, String> {
    if is_remote_uri(&left_root) || is_remote_uri(&right_root) {
        let dir = state.workspace_dir.clone();
        let portable = state.portable;
        let policy = state.policy.clone();
        return tokio::task::spawn_blocking(move || {
            let left_src = resolve_side_source(&left_root, &dir, portable, &policy)?;
            let right_src = resolve_side_source(&right_root, &dir, portable, &policy)?;
            let opts = options.unwrap_or_default();
            let cmp = compare_sides_with_remote_cancellable(left_src, right_src, &opts, None, None)?;
            Ok(plan_remote_folder_sync(&cmp, preset))
        })
        .await
        .map_err(map_err)?;
    }
    let state_dir = state.workspace_dir.join("sync-state");
    let use_stateful = use_stateful_two_way_db == Some(true) && preset == SyncPreset::TwoWayUpdate;
    tokio::task::spawn_blocking(move || {
        let l = resolve_user_path(&left_root)?;
        let r = resolve_user_path(&right_root)?;
        let opts = options.unwrap_or_default();
        let cmp = compare_folders(&l, &r, &opts)?;
        if use_stateful {
            let db_path = default_sync_state_db_path(
                &state_dir,
                &clean_display_path(&l),
                &clean_display_path(&r),
            );
            let prev_db = load_sync_state_db(&db_path)?;
            Ok::<SyncPlan, cleardiff_core::CoreError>(plan_stateful_two_way_sync(
                &cmp,
                prev_db.as_ref(),
            ))
        } else {
            Ok::<SyncPlan, cleardiff_core::CoreError>(plan_folder_sync(&cmp, preset))
        }
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn execute_folder_sync_cmd(
    state: State<'_, AppState>,
    left_root: String,
    right_root: String,
    items: Vec<SyncActionItem>,
    permanent_delete: Option<bool>,
    backup_dir: Option<String>,
    sync_permissions: Option<bool>,
    verify_after_copy: Option<bool>,
    use_stateful_two_way_db: Option<bool>,
    max_bytes_per_sec: Option<u64>,
    max_parallel_jobs: Option<usize>,
    sync_win_attributes: Option<bool>,
    conflict_policy: Option<SyncConflictPolicy>,
) -> Result<SyncExecutionReport, String> {
    let pref_perm = state
        .store
        .read()
        .map(|g| g.preferences.permanent_delete)
        .unwrap_or(false);
    let perm = !state.policy.disable_permanent_delete
        && permanent_delete.unwrap_or(pref_perm)
        && pref_perm;
    let clean_backup_dir = backup_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let sync_perms = sync_permissions.unwrap_or(false);
    let verify_copy = verify_after_copy.unwrap_or(false);
    let save_stateful_db = use_stateful_two_way_db == Some(true);
    let bps_cap = max_bytes_per_sec.filter(|&v| v > 0);
    let jobs_cap = max_parallel_jobs.filter(|&v| v > 0);
    let sync_win_attrs = sync_win_attributes.unwrap_or(false);
    let conflict_pol = conflict_policy.unwrap_or_default();

    if is_remote_uri(&left_root) || is_remote_uri(&right_root) {
        let left_is_remote = is_remote_uri(&left_root);
        let right_is_remote = is_remote_uri(&right_root);
        if state.policy.disable_permanent_delete {
            let has_remote_delete = items.iter().any(|item| {
                item.enabled
                    && ((left_is_remote && item.action == SyncActionKind::DeleteLeft)
                        || (right_is_remote && item.action == SyncActionKind::DeleteRight))
            });
            if has_remote_delete {
                return Err(
                    "企业 IT 策略已禁止永久删除操作，远程删除已被阻止 / Permanent deletion is disabled by enterprise policy; remote deletion is blocked"
                        .into(),
                );
            }
        }
        if !left_is_remote {
            if let Ok(l) = resolve_user_path(&left_root) {
                state.watcher.mark_self_write_dir(&l);
            }
        }
        if !right_is_remote {
            if let Ok(r) = resolve_user_path(&right_root) {
                state.watcher.mark_self_write_dir(&r);
            }
        }
        let dir = state.workspace_dir.clone();
        let portable = state.portable;
        let policy = state.policy.clone();
        let l_after = left_root.clone();
        let r_after = right_root.clone();
        let res = tokio::task::spawn_blocking(move || -> Result<SyncExecutionReport, String> {
            let left_src = resolve_side_source(&left_root, &dir, portable, &policy)?;
            let right_src = resolve_side_source(&right_root, &dir, portable, &policy)?;
            let remote_opts = RemoteFolderSyncOptions {
                preset: SyncPreset::UpdateLeftToRight,
                dry_run: false,
                backup_dir: clean_backup_dir,
                permanent_delete: perm,
                preserve_mtime: true,
            };
            execute_remote_folder_sync(&left_src, &right_src, &items, &remote_opts, None, None)
        })
        .await
        .map_err(map_err)??;
        if !left_is_remote {
            if let Ok(l) = resolve_user_path(&l_after) {
                state.watcher.mark_self_write_dir(&l);
            }
        }
        if !right_is_remote {
            if let Ok(r) = resolve_user_path(&r_after) {
                state.watcher.mark_self_write_dir(&r);
            }
        }
        state.record_audit(
            "folder_sync",
            if res.errors.is_empty() { "ok" } else { "partial" },
            vec![l_after, r_after],
            format!(
                "remote=true, copied={}, deleted={}, backed_up={}, skipped={}, bytes={}, permanent={}",
                res.copied_files,
                res.deleted_items,
                res.backed_up_count,
                res.skipped_items,
                res.bytes_transferred,
                perm
            ),
        );
        return Ok(res);
    }

    if let Ok(l) = resolve_user_path(&left_root) {
        state.watcher.mark_self_write_dir(&l);
    }
    if let Ok(r) = resolve_user_path(&right_root) {
        state.watcher.mark_self_write_dir(&r);
    }
    let l_after = left_root.clone();
    let r_after = right_root.clone();
    let state_dir = state.workspace_dir.join("sync-state");
    let sync_opts = SyncOptions {
        permanent_delete: perm,
        backup_dir: clean_backup_dir,
        sync_permissions: sync_perms,
        verify_after_copy: verify_copy,
        max_bytes_per_sec: bps_cap,
        max_parallel_jobs: jobs_cap,
        sync_win_attributes: sync_win_attrs,
        conflict_policy: conflict_pol,
    };
    let res = tokio::task::spawn_blocking(move || {
        let l = resolve_user_path(&left_root)?;
        let r = resolve_user_path(&right_root)?;
        let exec = execute_folder_sync_with_config(&l, &r, &items, &sync_opts)?;
        if save_stateful_db && exec.errors.is_empty() && exec.verification_failures == 0 {
            let post_cmp = compare_folders(&l, &r, &FolderCompareOptions::default())?;
            let db = build_sync_state_db_from_compare(&post_cmp);
            let _ = std::fs::create_dir_all(&state_dir);
            let db_path = default_sync_state_db_path(
                &state_dir,
                &clean_display_path(&l),
                &clean_display_path(&r),
            );
            save_sync_state_db(&db_path, &db)?;
        }
        Ok::<SyncExecutionReport, cleardiff_core::CoreError>(exec)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    if let Ok(l) = resolve_user_path(&l_after) {
        state.watcher.mark_self_write_dir(&l);
    }
    if let Ok(r) = resolve_user_path(&r_after) {
        state.watcher.mark_self_write_dir(&r);
    }
    state.record_audit(
        "folder_sync",
        if res.errors.is_empty() && res.verification_failures == 0 {
            "ok"
        } else {
            "partial"
        },
        vec![l_after, r_after],
        format!(
            "copied={}, deleted={}, backed_up={}, skipped={}, bytes={}, permanent={}, sync_perms={}, sync_win_attrs={}, stateful={}, verified={}, verify_failures={}, conflict_policy={conflict_pol:?}, conflict_copies={}",
            res.copied_files,
            res.deleted_items,
            res.backed_up_count,
            res.skipped_items,
            res.bytes_transferred,
            perm,
            sync_perms,
            sync_win_attrs,
            save_stateful_db,
            res.verified_files,
            res.verification_failures,
            res.conflict_copies_created
        ),
    );
    Ok(res)
}

#[tauri::command]
pub async fn compare_folders_three_way_cmd(
    state: State<'_, AppState>,
    left_root: String,
    base_root: String,
    right_root: String,
    options: Option<FolderCompareOptions>,
) -> Result<FolderMergePlan, String> {
    let perm = state
        .store
        .read()
        .map(|g| g.preferences.permanent_delete)
        .unwrap_or(false);
    if is_remote_uri(&left_root) || is_remote_uri(&base_root) || is_remote_uri(&right_root) {
        let dir = state.workspace_dir.clone();
        let portable = state.portable;
        let policy = state.policy.clone();
        return tokio::task::spawn_blocking(move || {
            let left_src = resolve_side_source(&left_root, &dir, portable, &policy)?;
            let base_src = resolve_side_source(&base_root, &dir, portable, &policy)?;
            let right_src = resolve_side_source(&right_root, &dir, portable, &policy)?;
            let opts = options.unwrap_or_default();
            let mut plan =
                compare_remote_folders_three_way(left_src, base_src, right_src, &opts, None)?;
            plan.permanent_delete = perm;
            Ok(plan)
        })
        .await
        .map_err(map_err)?;
    }
    tokio::task::spawn_blocking(move || {
        let l = resolve_user_path(&left_root)?;
        let b = resolve_user_path(&base_root)?;
        let r = resolve_user_path(&right_root)?;
        let opts = options.unwrap_or_default();
        let mut plan = compare_folders_three_way(&l, &b, &r, &opts)?;
        plan.permanent_delete = perm;
        Ok::<FolderMergePlan, cleardiff_core::CoreError>(plan)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn execute_folder_merge_cmd(
    state: State<'_, AppState>,
    plan: FolderMergePlan,
    output_dir: String,
) -> Result<FolderMergeReport, String> {
    let perm = state
        .store
        .read()
        .map(|g| g.preferences.permanent_delete)
        .unwrap_or(false);
    let watcher = state.watcher.clone();
    let out_audit = output_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        let out = resolve_user_path(&output_dir)?;
        watcher.mark_self_write_dir(&out);
        let res = execute_folder_merge_with_options(&plan, &out, perm);
        watcher.mark_self_write_dir(&out);
        res
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.record_audit(
        "folder_merge",
        if res.errors.is_empty() {
            "ok"
        } else {
            "partial"
        },
        vec![out_audit],
        format!(
            "written={}, auto_merged={}, deleted={}, conflicts={}",
            res.written_files,
            res.auto_merged_files,
            res.deleted_items,
            res.conflicts.len()
        ),
    );
    Ok(res)
}

#[tauri::command]
pub async fn copy_path_cmd(
    state: State<'_, AppState>,
    src: String,
    dst: String,
) -> Result<u64, String> {
    if is_remote_uri(&src) || is_remote_uri(&dst) {
        let dir = state.workspace_dir.clone();
        let portable = state.portable;
        let policy = state.policy.clone();
        let dst_local = if !is_remote_uri(&dst) {
            resolve_user_path(&dst).ok()
        } else {
            None
        };
        if let Some(ref dp) = dst_local {
            state.watcher.mark_self_write(dp);
            if dp.is_dir() {
                state.watcher.mark_self_write_dir(dp);
            }
        }
        let src_audit = src.clone();
        let dst_audit = dst.clone();
        let report = tokio::task::spawn_blocking(move || -> Result<RemoteRecursiveCopyReport, String> {
            let src_side = resolve_side_source(&src, &dir, portable, &policy)?;
            let dst_side = resolve_side_source(&dst, &dir, portable, &policy)?;
            copy_remote_recursive(&src_side, &dst_side, None, None)
        })
        .await
        .map_err(map_err)??;
        if let Some(ref dp) = dst_local {
            state.watcher.mark_self_write(dp);
            if dp.is_dir() {
                state.watcher.mark_self_write_dir(dp);
            }
        }
        if !report.errors.is_empty() && report.files_copied == 0 && report.dirs_created == 0 {
            return Err(report.errors.join("; "));
        }
        state.record_audit(
            "copy_remote_path",
            if report.errors.is_empty() {
                "ok"
            } else {
                "partial"
            },
            vec![src_audit, dst_audit],
            format!(
                "files={}, dirs={}, bytes={}",
                report.files_copied, report.dirs_created, report.bytes_copied
            ),
        );
        return Ok(report.bytes_copied);
    }
    let watcher = state.watcher.clone();
    tokio::task::spawn_blocking(move || {
        let s = resolve_user_path(&src)?;
        let d = resolve_user_path(&dst)?;
        watcher.mark_self_write(&d);
        if d.is_dir() {
            watcher.mark_self_write_dir(&d);
        }
        let res = copy_path(&s, &d);
        watcher.mark_self_write(&d);
        if d.is_dir() {
            watcher.mark_self_write_dir(&d);
        }
        res
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn delete_path_cmd(
    state: State<'_, AppState>,
    target: String,
    permanent: Option<bool>,
) -> Result<(), String> {
    if is_remote_uri(&target) {
        let dir = state.workspace_dir.clone();
        let portable = state.portable;
        let policy = state.policy.clone();
        let target_audit = target.clone();
        tokio::task::spawn_blocking(move || -> Result<(), String> {
            let (p, s, sub) = crate::remote_store::resolve_remote_uri(&dir, portable, &target)?;
            ensure_remote_protocol_allowed(&p, &policy)?;
            let backend = connect_remote(&p, &s)?;
            backend
                .delete_path(&sub, false)
                .or_else(|_| backend.delete_path(&sub, true))
        })
        .await
        .map_err(map_err)??;
        state.record_audit("delete_remote_path", "ok", vec![target_audit], "deleted remote path");
        return Ok(());
    }
    // Enforce server preference for permanent_delete (never allow escalation from untrusted call)
    let pref_perm = state
        .store
        .read()
        .map(|g| g.preferences.permanent_delete)
        .unwrap_or(false);
    let perm = permanent.unwrap_or(pref_perm) && pref_perm;
    let watcher = state.watcher.clone();
    let target_audit = target.clone();
    tokio::task::spawn_blocking(move || {
        let t = resolve_user_path(&target)?;
        watcher.mark_self_write(&t);
        if t.is_dir() {
            watcher.mark_self_write_dir(&t);
        }
        let res = delete_path_with_mode(&t, perm);
        watcher.mark_self_write(&t);
        res
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.record_audit(
        "delete_path",
        "ok",
        vec![target_audit],
        format!("permanent={perm}"),
    );
    Ok(())
}

#[tauri::command]
pub async fn touch_path_cmd(
    state: State<'_, AppState>,
    target: String,
    timestamp_ms: Option<i64>,
) -> Result<(), String> {
    if is_remote_uri(&target) {
        let dir = state.workspace_dir.clone();
        let portable = state.portable;
        let policy = state.policy.clone();
        let unix_secs = timestamp_ms.unwrap_or_else(|| now_epoch_ms() as i64) / 1000;
        return tokio::task::spawn_blocking(move || -> Result<(), String> {
            let (profile, secret, sub_path) =
                crate::remote_store::resolve_remote_uri(&dir, portable, &target)?;
            ensure_remote_protocol_allowed(&profile, &policy)?;
            set_remote_mtime(&profile, &secret, &sub_path, unix_secs)
        })
        .await
        .map_err(map_err)?;
    }
    let watcher = state.watcher.clone();
    tokio::task::spawn_blocking(move || {
        let t = resolve_user_path(&target)?;
        watcher.mark_self_write(&t);
        let res = touch_path(&t, timestamp_ms);
        watcher.mark_self_write(&t);
        res
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn save_folder_snapshot_cmd(
    state: State<'_, AppState>,
    root_path: String,
    out_path: String,
    include_hashes: bool,
    options: Option<FolderCompareOptions>,
) -> Result<usize, String> {
    if is_remote_uri(&root_path) {
        let dir = state.workspace_dir.clone();
        let portable = state.portable;
        let policy = state.policy.clone();
        return tokio::task::spawn_blocking(move || -> Result<usize, String> {
            let (profile, secret, sub_path) =
                crate::remote_store::resolve_remote_uri(&dir, portable, &root_path)?;
            ensure_remote_protocol_allowed(&profile, &policy)?;
            let out = resolve_user_path(&out_path).map_err(map_err)?;
            let opts = options.unwrap_or_default();
            let snap = save_remote_snapshot(
                &profile,
                &secret,
                &sub_path,
                &out,
                include_hashes,
                &opts,
                None,
            )?;
            Ok(snap.entries.len())
        })
        .await
        .map_err(map_err)?;
    }
    tokio::task::spawn_blocking(move || {
        let root = resolve_user_path(&root_path)?;
        let out = resolve_user_path(&out_path)?;
        let opts = options.unwrap_or_default();
        let snap = save_folder_snapshot(&root, &out, include_hashes, &opts)?;
        Ok::<usize, cleardiff_core::CoreError>(snap.entries.len())
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn export_folder_diff_html_cmd(
    state: State<'_, AppState>,
    title: String,
    result: FolderCompareResult,
    locale: Option<String>,
) -> Result<String, String> {
    let active_locale = locale
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            state
                .store
                .read()
                .map(|g| g.preferences.locale.clone())
                .unwrap_or_else(|_| "auto".to_string())
        });
    tokio::task::spawn_blocking(move || {
        export_folder_diff_html_localized(&title, &result, &active_locale)
    })
    .await
    .map_err(map_err)
}

#[tauri::command]
pub async fn compare_table_files_cmd(
    state: State<'_, AppState>,
    left_path: String,
    right_path: String,
    options: Option<TableCompareOptions>,
    archive_password: Option<String>,
) -> Result<TableCompareResult, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    tokio::task::spawn_blocking(move || -> Result<TableCompareResult, String> {
        let l = materialize_side_path_to_temp(
            &left_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            false,
        )?;
        let r = materialize_side_path_to_temp(
            &right_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            false,
        )?;
        let opts = options.unwrap_or_default();
        compare_table_files(l.as_path(), r.as_path(), &opts).map_err(map_err)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn compare_workbook_sheets_cmd(
    state: State<'_, AppState>,
    left_path: String,
    right_path: String,
    options: Option<TableCompareOptions>,
    archive_password: Option<String>,
) -> Result<Vec<SheetDiffSummary>, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    tokio::task::spawn_blocking(move || -> Result<Vec<SheetDiffSummary>, String> {
        let l = materialize_side_path_to_temp(
            &left_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            false,
        )?;
        let r = materialize_side_path_to_temp(
            &right_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            false,
        )?;
        let opts = options.unwrap_or_default();
        compare_workbook_sheets(l.as_path(), r.as_path(), &opts).map_err(map_err)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn compare_table_texts_cmd(
    left_text: String,
    right_text: String,
    is_json: bool,
    options: Option<TableCompareOptions>,
) -> Result<TableCompareResult, String> {
    tokio::task::spawn_blocking(move || {
        let opts = options.unwrap_or_default();
        let l = load_table_from_text_with_options(&left_text, is_json, &opts)?;
        let r = load_table_from_text_with_options(&right_text, is_json, &opts)?;
        Ok::<TableCompareResult, cleardiff_core::CoreError>(compare_tables(&l, &r, &opts))
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn save_table_cell_edits_cmd(
    state: State<'_, AppState>,
    path: String,
    delimiter: Option<String>,
    has_header: bool,
    edits: Vec<TableCellEdit>,
    sheet_name: Option<String>,
) -> Result<usize, String> {
    if is_remote_uri(&path) || is_readonly_virtual_path(&path) {
        return Err(
            "无法直接修改只读虚拟路径或远程表格 / Cannot save edits to read-only virtual or remote path"
                .into(),
        );
    }
    let create_bak = should_create_bak_on_save(&state);
    if let Ok(p) = resolve_user_path(&path) {
        state.watcher.mark_self_write(&p);
    }
    let p_after = path.clone();
    let res = tokio::task::spawn_blocking(move || {
        let p = resolve_user_path(&path)?;
        if !edits.is_empty() && is_table_editable(&p) {
            create_bak_backup_if_enabled(&p, create_bak)?;
        }
        save_table_cell_edits_for_sheet(
            &p,
            sheet_name.as_deref(),
            delimiter.as_deref(),
            has_header,
            &edits,
        )
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    if let Ok(p) = resolve_user_path(&p_after) {
        state.watcher.mark_self_write(&p);
    }
    Ok(res)
}

#[tauri::command]
pub async fn apply_table_structural_edits_cmd(
    state: State<'_, AppState>,
    path: String,
    sheet_name: Option<String>,
    edits: Vec<TableStructuralEdit>,
) -> Result<TableEditResult, String> {
    if is_remote_uri(&path) || is_readonly_virtual_path(&path) {
        return Err(
            "无法直接结构化编辑只读虚拟路径或远程表格 / Cannot structurally edit read-only virtual or remote table"
                .into(),
        );
    }
    let create_bak = should_create_bak_on_save(&state);
    if let Ok(p) = resolve_user_path(&path) {
        state.watcher.mark_self_write(&p);
    }
    let res = tokio::task::spawn_blocking(move || {
        let p = resolve_user_path(&path)?;
        if !edits.is_empty() && is_table_editable(&p) {
            create_bak_backup_if_enabled(&p, create_bak)?;
        }
        apply_table_structural_edits(&p, sheet_name.as_deref(), &edits)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.watcher.mark_self_write(Path::new(&res.path));
    state.record_audit(
        "table_structural_edit",
        "ok",
        vec![res.path.clone()],
        format!(
            "applied={}, rows={}, cols={}",
            res.applied_edits, res.row_count, res.col_count
        ),
    );
    Ok(res)
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DualFileChecksumsDto {
    pub left: FileChecksumDto,
    pub right: FileChecksumDto,
    pub identical: bool,
}

#[tauri::command]
pub async fn compute_file_checksums_cmd(
    state: State<'_, AppState>,
    left_path: String,
    right_path: String,
    archive_password: Option<String>,
) -> Result<DualFileChecksumsDto, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    tokio::task::spawn_blocking(move || -> Result<DualFileChecksumsDto, String> {
        let l_guard = materialize_side_path_to_temp(
            &left_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            false,
        )?;
        let r_guard = materialize_side_path_to_temp(
            &right_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            false,
        )?;
        let lp = l_guard.as_path();
        let rp = r_guard.as_path();
        let (left_res, right_res) = std::thread::scope(|s| {
            let lh = s.spawn(|| compute_file_checksum(lp).map_err(map_err));
            let r = compute_file_checksum(rp).map_err(map_err);
            let l = lh
                .join()
                .unwrap_or_else(|_| Err("左侧校验计算线程异常".into()));
            (l, r)
        });
        let left = left_res?;
        let right = right_res?;
        let identical =
            left.size == right.size && left.crc32 == right.crc32 && left.sha256 == right.sha256;
        Ok(DualFileChecksumsDto {
            left,
            right,
            identical,
        })
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn export_table_diff_html_cmd(
    state: State<'_, AppState>,
    result: TableCompareResult,
    left_label: String,
    right_label: String,
    only_diffs: bool,
    locale: Option<String>,
) -> Result<String, String> {
    let active_locale = locale
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            state
                .store
                .read()
                .map(|g| g.preferences.locale.clone())
                .unwrap_or_else(|_| "auto".to_string())
        });
    tokio::task::spawn_blocking(move || {
        export_table_diff_html_localized(
            &result,
            &left_label,
            &right_label,
            only_diffs,
            &active_locale,
        )
    })
    .await
    .map_err(map_err)
}

#[tauri::command]
pub async fn scan_hex_diff_cmd(
    state: State<'_, AppState>,
    left_path: String,
    right_path: String,
    archive_password: Option<String>,
) -> Result<HexScanSummary, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    tokio::task::spawn_blocking(move || -> Result<HexScanSummary, String> {
        let l = materialize_side_path_to_temp(
            &left_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            true,
        )?;
        let r = materialize_side_path_to_temp(
            &right_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            true,
        )?;
        scan_hex_diff(l.as_path(), r.as_path()).map_err(map_err)
    })
    .await
    .map_err(map_err)?
}

fn read_local_file_slice(path: &Path, offset: u64, len: usize) -> Result<(u64, Vec<u8>), String> {
    use std::io::{Seek as _, SeekFrom};
    cleardiff_core::validate_path(path).map_err(map_err)?;
    let mut file = std::fs::File::open(path).map_err(map_err)?;
    let size = file.metadata().map_err(map_err)?.len();
    if offset >= size || len == 0 {
        return Ok((size, Vec::new()));
    }
    file.seek(SeekFrom::Start(offset)).map_err(map_err)?;
    let to_read = ((size - offset).min(len as u64)) as usize;
    let mut buf = vec![0u8; to_read];
    let mut filled = 0;
    while filled < to_read {
        match file.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(map_err(e)),
        }
    }
    buf.truncate(filled);
    Ok((size, buf))
}

#[allow(clippy::too_many_arguments)]
fn read_hex_side_slice(
    side_path: &str,
    offset: u64,
    clamped_size: usize,
    workspace_dir: &Path,
    portable: bool,
    policy: &EffectivePolicyDto,
    archive_password: Option<&str>,
) -> Result<(u64, Vec<u8>), String> {
    if is_remote_uri(side_path) {
        let (profile, secret, sub_path) =
            crate::remote_store::resolve_remote_uri(workspace_dir, portable, side_path)?;
        ensure_remote_protocol_allowed(&profile, policy)?;
        let chunk = read_remote_file_range(&profile, &secret, &sub_path, offset, clamped_size)?;
        let mut bytes = chunk.bytes;
        if bytes.len() > clamped_size {
            bytes.truncate(clamped_size);
        }
        let total = chunk
            .total_size
            .unwrap_or_else(|| offset.saturating_add(bytes.len() as u64));
        return Ok((total, bytes));
    }
    let mat = materialize_side_path_to_temp(
        side_path,
        workspace_dir,
        portable,
        policy,
        archive_password,
        true,
    )?;
    read_local_file_slice(mat.as_path(), offset, clamped_size)
}

#[tauri::command]
pub async fn read_remote_file_range_cmd(
    state: State<'_, AppState>,
    remote_uri: String,
    offset: u64,
    max_len: usize,
) -> Result<RemoteRangeChunk, String> {
    if !is_remote_uri(&remote_uri) {
        return Err(format!("无效的远程路径 / Invalid remote URI: {remote_uri}"));
    }
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    tokio::task::spawn_blocking(move || -> Result<RemoteRangeChunk, String> {
        let (profile, secret, sub_path) =
            crate::remote_store::resolve_remote_uri(&dir, portable, &remote_uri)?;
        ensure_remote_protocol_allowed(&profile, &policy)?;
        read_remote_file_range(&profile, &secret, &sub_path, offset, max_len)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn read_hex_page_cmd(
    state: State<'_, AppState>,
    left_path: String,
    right_path: String,
    offset: u64,
    page_size: usize,
    archive_password: Option<String>,
) -> Result<HexPageResult, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    tokio::task::spawn_blocking(move || -> Result<HexPageResult, String> {
        if is_remote_uri(&left_path) || is_remote_uri(&right_path) {
            let clamped_size = page_size.clamp(16, MAX_HEX_PAGE_BYTES);
            let (left_size, left_bytes) = read_hex_side_slice(
                &left_path,
                offset,
                clamped_size,
                &dir,
                portable,
                &policy,
                archive_password.as_deref(),
            )?;
            let (right_size, right_bytes) = read_hex_side_slice(
                &right_path,
                offset,
                clamped_size,
                &dir,
                portable,
                &policy,
                archive_password.as_deref(),
            )?;
            return Ok(HexPageResult {
                offset,
                page_size: clamped_size,
                left_size,
                right_size,
                left_bytes,
                right_bytes,
            });
        }
        let l = materialize_side_path_to_temp(
            &left_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            true,
        )?;
        let r = materialize_side_path_to_temp(
            &right_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            true,
        )?;
        read_hex_page(l.as_path(), r.as_path(), offset, page_size).map_err(map_err)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn find_hex_pattern_cmd(
    state: State<'_, AppState>,
    path: String,
    pattern: Vec<u8>,
    start_offset: u64,
    archive_password: Option<String>,
) -> Result<Option<u64>, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    tokio::task::spawn_blocking(move || -> Result<Option<u64>, String> {
        let p = materialize_side_path_to_temp(
            &path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            true,
        )?;
        find_hex_pattern(p.as_path(), &pattern, start_offset).map_err(map_err)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn patch_hex_file_cmd(
    state: State<'_, AppState>,
    path: String,
    patches: Vec<HexBytePatch>,
) -> Result<u64, String> {
    if is_remote_uri(&path) || is_readonly_virtual_path(&path) {
        return Err(
            "无法直接修改只读虚拟路径或远程二进制文件 / Cannot patch read-only virtual or remote binary"
                .into(),
        );
    }
    let create_bak = should_create_bak_on_save(&state);
    if let Ok(p) = resolve_user_path(&path) {
        state.watcher.mark_self_write(&p);
    }
    let p_after = path.clone();
    let res = tokio::task::spawn_blocking(move || {
        let p = resolve_user_path(&path)?;
        if !patches.is_empty() {
            create_bak_backup_if_enabled(&p, create_bak)?;
        }
        patch_hex_file(&p, &patches)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    if let Ok(p) = resolve_user_path(&p_after) {
        state.watcher.mark_self_write(&p);
    }
    Ok(res)
}

#[tauri::command]
pub async fn apply_hex_edits_cmd(
    state: State<'_, AppState>,
    path: String,
    ops: Vec<HexEditOp>,
) -> Result<HexEditResult, String> {
    if is_remote_uri(&path) || is_readonly_virtual_path(&path) {
        return Err(
            "无法直接编辑只读虚拟路径或远程二进制文件 / Cannot edit read-only virtual or remote binary"
                .into(),
        );
    }
    let create_bak = should_create_bak_on_save(&state);
    if let Ok(p) = resolve_user_path(&path) {
        state.watcher.mark_self_write(&p);
    }
    let res = tokio::task::spawn_blocking(move || {
        let p = resolve_user_path(&path)?;
        if !ops.is_empty() {
            create_bak_backup_if_enabled(&p, create_bak)?;
        }
        apply_hex_edits(&p, &ops)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.watcher.mark_self_write(Path::new(&res.path));
    state.record_audit(
        "hex_apply_edits",
        "ok",
        vec![res.path.clone()],
        format!(
            "ops={}, old_size={}, new_size={}",
            res.applied_ops, res.old_size, res.new_size
        ),
    );
    Ok(res)
}

#[tauri::command]
pub async fn inspect_binary_structure_cmd(
    state: State<'_, AppState>,
    path: String,
    archive_password: Option<String>,
) -> Result<BinaryStructureReport, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    tokio::task::spawn_blocking(move || -> Result<BinaryStructureReport, String> {
        let m = materialize_side_path_to_temp(
            &path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            false,
        )?;
        inspect_binary_structure(m.as_path()).map_err(map_err)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn find_next_hex_diff_cmd(
    state: State<'_, AppState>,
    left_path: String,
    right_path: String,
    from_offset: Option<u64>,
    backward: bool,
    archive_password: Option<String>,
) -> Result<Option<HexDiffRange>, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    tokio::task::spawn_blocking(move || -> Result<Option<HexDiffRange>, String> {
        let l = materialize_side_path_to_temp(
            &left_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            true,
        )?;
        let r = materialize_side_path_to_temp(
            &right_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            true,
        )?;
        find_next_hex_diff(l.as_path(), r.as_path(), from_offset, backward).map_err(map_err)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn scan_hex_aligned_cmd(
    state: State<'_, AppState>,
    left_path: String,
    right_path: String,
    options: Option<HexResyncOptions>,
    archive_password: Option<String>,
) -> Result<HexAlignedScan, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    tokio::task::spawn_blocking(move || -> Result<HexAlignedScan, String> {
        let l = materialize_side_path_to_temp(
            &left_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            true,
        )?;
        let r = materialize_side_path_to_temp(
            &right_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            true,
        )?;
        let opts = options.unwrap_or_default();
        scan_hex_aligned(l.as_path(), r.as_path(), &opts).map_err(map_err)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn read_hex_dual_slice_cmd(
    state: State<'_, AppState>,
    left_path: String,
    left_offset: u64,
    left_len: usize,
    right_path: String,
    right_offset: u64,
    right_len: usize,
    archive_password: Option<String>,
) -> Result<HexDualSlice, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    tokio::task::spawn_blocking(move || -> Result<HexDualSlice, String> {
        let l = materialize_side_path_to_temp(
            &left_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            true,
        )?;
        let r = materialize_side_path_to_temp(
            &right_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            true,
        )?;
        read_hex_dual_slice(
            l.as_path(),
            left_offset,
            left_len,
            r.as_path(),
            right_offset,
            right_len,
        )
        .map_err(map_err)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn compare_images_cmd(
    state: State<'_, AppState>,
    left_path: String,
    right_path: String,
    tolerance: u8,
    ignore_alpha: bool,
    archive_password: Option<String>,
) -> Result<ImageCompareResult, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    tokio::task::spawn_blocking(move || -> Result<ImageCompareResult, String> {
        let l = materialize_side_path_to_temp(
            &left_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            false,
        )?;
        let r = materialize_side_path_to_temp(
            &right_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            false,
        )?;
        let mut res =
            compare_images(l.as_path(), r.as_path(), tolerance, ignore_alpha).map_err(map_err)?;
        if is_virtual_or_remote_path(&left_path) {
            res.left.path = left_path;
        }
        if is_virtual_or_remote_path(&right_path) {
            res.right.path = right_path;
        }
        Ok(res)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn compare_image_metadata_cmd(
    state: State<'_, AppState>,
    left_path: String,
    right_path: String,
    archive_password: Option<String>,
) -> Result<ImageMetadataCompare, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    tokio::task::spawn_blocking(move || -> Result<ImageMetadataCompare, String> {
        let l = materialize_side_path_to_temp(
            &left_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            false,
        )?;
        let r = materialize_side_path_to_temp(
            &right_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            false,
        )?;
        let mut res = compare_image_metadata(l.as_path(), r.as_path()).map_err(map_err)?;
        if is_virtual_or_remote_path(&left_path) {
            res.left.path = left_path;
        }
        if is_virtual_or_remote_path(&right_path) {
            res.right.path = right_path;
        }
        Ok(res)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn write_report_file_cmd(
    state: State<'_, AppState>,
    path: String,
    content: String,
) -> Result<String, String> {
    if let Ok(p) = validate_report_output_path(&path) {
        state.watcher.mark_self_write(&p);
    }
    let res = tokio::task::spawn_blocking(move || {
        let p = validate_report_output_path(&path)?;
        cleardiff_core::atomic_write_bytes(&p, content.as_bytes())?;
        Ok::<String, cleardiff_core::CoreError>(clean_display_path(&p))
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.watcher.mark_self_write(Path::new(&res));
    Ok(res)
}

#[tauri::command]
pub async fn write_binary_file_cmd(
    state: State<'_, AppState>,
    path: String,
    base64_content: String,
) -> Result<String, String> {
    if let Ok(p) = resolve_user_path(&path) {
        state.watcher.mark_self_write(&p);
    }
    let res = tokio::task::spawn_blocking(move || {
        if is_readonly_virtual_path(&path) {
            return Err(cleardiff_core::CoreError::PermissionDenied(
                "无法直接覆盖只读虚拟路径 / Cannot overwrite read-only virtual path".into(),
            ));
        }
        let p = resolve_user_path(&path)?;
        let bytes =
            cleardiff_media::decode_base64_bounded(&base64_content, MAX_VIRTUAL_BLOB_BYTES)?;
        cleardiff_core::atomic_write_bytes(&p, &bytes)?;
        Ok::<String, cleardiff_core::CoreError>(clean_display_path(&p))
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.watcher.mark_self_write(Path::new(&res));
    Ok(res)
}

#[tauri::command]
pub async fn format_structured_text_cmd(
    text: String,
    kind: String,
    sort_keys: Option<bool>,
) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        format_structured_text(&text, &kind, sort_keys.unwrap_or(false))
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn rename_path_cmd(
    state: State<'_, AppState>,
    src: String,
    new_name: String,
) -> Result<String, String> {
    if is_remote_uri(&src) {
        let clean_name = validate_single_entry_name(&new_name)?;
        let dir = state.workspace_dir.clone();
        let portable = state.portable;
        let policy = state.policy.clone();
        let src_audit = src.clone();
        let new_uri = tokio::task::spawn_blocking(move || -> Result<String, String> {
            let (profile, secret, sub_path) =
                crate::remote_store::resolve_remote_uri(&dir, portable, &src)?;
            ensure_remote_protocol_allowed(&profile, &policy)?;
            let old_clean = normalize_remote_rel_path(&sub_path);
            if old_clean.is_empty() {
                return Err(
                    "无法重命名远程根目录 / Cannot rename remote root directory".into(),
                );
            }
            let new_sub = match old_clean.rsplit_once('/') {
                Some((parent_sub, _)) => join_remote_paths(parent_sub, &clean_name),
                None => clean_name,
            };
            rename_remote_entry(&profile, &secret, &old_clean, &new_sub)?;
            Ok(build_remote_uri(&profile.id, &new_sub))
        })
        .await
        .map_err(map_err)??;
        state.record_audit(
            "rename_remote_path",
            "ok",
            vec![src_audit, new_uri.clone()],
            "renamed remote entry",
        );
        return Ok(new_uri);
    }
    if let Ok(s) = resolve_user_path(&src) {
        state.watcher.mark_self_write(&s);
        if let Some(parent) = s.parent() {
            state.watcher.mark_self_write(&parent.join(&new_name));
        }
    }
    let res = tokio::task::spawn_blocking(move || {
        let s = resolve_user_path(&src)?;
        rename_path(&s, &new_name)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.watcher.mark_self_write(Path::new(&res));
    Ok(res)
}

#[tauri::command]
pub async fn create_dir_path_cmd(
    state: State<'_, AppState>,
    parent: String,
    dir_name: String,
) -> Result<String, String> {
    if is_remote_uri(&parent) {
        let clean_name = validate_single_entry_name(&dir_name)?;
        let dir = state.workspace_dir.clone();
        let portable = state.portable;
        let policy = state.policy.clone();
        let created_uri = tokio::task::spawn_blocking(move || -> Result<String, String> {
            let (profile, secret, sub_path) =
                crate::remote_store::resolve_remote_uri(&dir, portable, &parent)?;
            ensure_remote_protocol_allowed(&profile, &policy)?;
            let target_sub = join_remote_paths(&sub_path, &clean_name);
            let client = connect_remote(&profile, &secret)?;
            client.create_dir(&target_sub)?;
            Ok(build_remote_uri(&profile.id, &target_sub))
        })
        .await
        .map_err(map_err)??;
        state.record_audit(
            "create_remote_dir",
            "ok",
            vec![created_uri.clone()],
            "created remote directory",
        );
        return Ok(created_uri);
    }
    if let Ok(p) = resolve_user_path(&parent) {
        state.watcher.mark_self_write(&p.join(&dir_name));
    }
    let res = tokio::task::spawn_blocking(move || {
        let p = resolve_user_path(&parent)?;
        create_dir_path(&p, &dir_name)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.watcher.mark_self_write(Path::new(&res));
    Ok(res)
}

#[tauri::command]
pub async fn export_folder_diff_csv_cmd(result: FolderCompareResult) -> Result<String, String> {
    tokio::task::spawn_blocking(move || export_folder_diff_csv(&result))
        .await
        .map_err(map_err)
}

#[tauri::command]
pub async fn find_duplicate_files_cmd(
    state: State<'_, AppState>,
    root: String,
    job_id: Option<String>,
) -> Result<Vec<DuplicateGroup>, String> {
    let (cancel_flag, _cancel_guard) =
        register_cancel_job(&state.cancel_jobs, job_id.as_deref()).unzip();
    tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&root)?;
        find_duplicate_files_cancellable(&r, cancel_flag.as_deref())
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn inspect_git_repo_cmd(path: String) -> Result<GitRepoInfo, String> {
    if cfg!(feature = "mac-app-store") {
        return Err(
            "Mac App Store 沙盒版不支持调用外部 git 命令 / External git CLI integration is unavailable in the sandboxed Mac App Store edition"
                .into(),
        );
    }
    tokio::task::spawn_blocking(move || {
        let p = resolve_user_path(&path)?;
        inspect_git_repo(&p)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn compare_git_refs_cmd(
    repo_root: String,
    left_ref: String,
    right_ref: String,
) -> Result<GitCompareResult, String> {
    if cfg!(feature = "mac-app-store") {
        return Err(
            "Mac App Store 沙盒版不支持调用外部 git 命令 / External git CLI integration is unavailable in the sandboxed Mac App Store edition"
                .into(),
        );
    }
    tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        compare_git_refs(&r, &left_ref, &right_ref)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn compare_git_commit_cmd(
    repo_root: String,
    commit_hash: String,
) -> Result<GitCompareResult, String> {
    if cfg!(feature = "mac-app-store") {
        return Err(
            "Mac App Store 沙盒版不支持调用外部 git 命令 / External git CLI integration is unavailable in the sandboxed Mac App Store edition"
                .into(),
        );
    }
    tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        compare_git_commit(&r, &commit_hash)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

fn ensure_git_allowed() -> Result<(), String> {
    if cfg!(feature = "mac-app-store") {
        return Err(
            "Mac App Store 沙盒版不支持调用外部 Git 命令 / External Git CLI is unavailable in the Mac App Store sandboxed edition"
                .to_string(),
        );
    }
    Ok(())
}

#[tauri::command]
pub async fn read_git_file_content_cmd(
    repo_root: String,
    git_ref: String,
    rel_path: String,
) -> Result<TextFileDocument, String> {
    ensure_git_allowed()?;
    tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        read_git_file_content(&r, &git_ref, &rel_path)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn get_git_file_history_cmd(
    repo_root: String,
    rel_path: String,
    max_count: Option<usize>,
) -> Result<Vec<GitCommitInfo>, String> {
    ensure_git_allowed()?;
    tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        get_git_file_history(&r, &rel_path, max_count.unwrap_or(30))
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn get_git_file_blame_cmd(
    repo_root: String,
    git_ref: String,
    rel_path: String,
) -> Result<Vec<GitBlameLine>, String> {
    ensure_git_allowed()?;
    tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        get_git_file_blame(&r, &git_ref, &rel_path)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn read_git_conflict_stages_cmd(
    repo_root: String,
    rel_path: String,
) -> Result<GitConflictStages, String> {
    ensure_git_allowed()?;
    tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        read_git_conflict_stages(&r, &rel_path)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn checkout_git_file_cmd(
    state: State<'_, AppState>,
    repo_root: String,
    source_ref: String,
    rel_path: String,
) -> Result<(), String> {
    ensure_git_allowed()?;
    if let Ok(r) = resolve_user_path(&repo_root) {
        state.watcher.mark_self_write(&r.join(&rel_path));
    }
    let repo_after = repo_root.clone();
    let rel_after = rel_path.clone();
    tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        checkout_git_file(&r, &source_ref, &rel_path)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    if let Ok(r) = resolve_user_path(&repo_after) {
        state.watcher.mark_self_write(&r.join(&rel_after));
    }
    Ok(())
}

#[tauri::command]
pub async fn export_git_diff_patch_cmd(
    repo_root: String,
    left_ref: String,
    right_ref: String,
) -> Result<String, String> {
    ensure_git_allowed()?;
    tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        export_git_diff_patch(&r, &left_ref, &right_ref)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn export_git_diff_html_cmd(
    state: State<'_, AppState>,
    repo_root: String,
    result: GitCompareResult,
    locale: Option<String>,
) -> Result<String, String> {
    ensure_git_allowed()?;
    let active_locale = locale
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            state
                .store
                .read()
                .map(|g| g.preferences.locale.clone())
                .unwrap_or_else(|_| "auto".to_string())
        });
    tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        Ok::<String, cleardiff_core::CoreError>(export_git_diff_html_localized(
            &r,
            &result,
            &active_locale,
        ))
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn list_path_completions_cmd(prefix: String) -> Vec<String> {
    tokio::task::spawn_blocking(move || {
        let raw = prefix.trim();
        if raw.is_empty()
            || is_remote_uri(raw)
            || raw.starts_with("git:")
            || raw.starts_with("archive:")
        {
            return Vec::new();
        }
        let expanded = if raw == "~" || raw.starts_with("~/") || raw.starts_with("~\\") {
            let home = std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(PathBuf::from);
            match home {
                Some(h) if raw == "~" => clean_display_path(&h),
                Some(h) => clean_display_path(&h.join(&raw[2..])),
                None => raw.to_string(),
            }
        } else {
            raw.to_string()
        };

        let ends_with_sep = expanded.ends_with('/') || expanded.ends_with('\\');
        let path_obj = Path::new(&expanded);
        let (dir_path, name_filter): (PathBuf, String) = if ends_with_sep && path_obj.is_dir() {
            (path_obj.to_path_buf(), String::new())
        } else {
            let parent = match path_obj.parent() {
                Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
                _ => return Vec::new(),
            };
            let fname = path_obj
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            (parent, fname)
        };

        let Ok(read_dir) = std::fs::read_dir(&dir_path) else {
            return Vec::new();
        };
        let needle = name_filter.to_ascii_lowercase();
        let mut dirs = Vec::new();
        let mut files = Vec::new();
        for entry in read_dir.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if !needle.is_empty() && !name.to_ascii_lowercase().starts_with(&needle) {
                continue;
            }
            // Skip dotfiles unless user explicitly started typing a dot
            if name.starts_with('.') && !needle.starts_with('.') {
                continue;
            }
            let full = clean_display_path(&entry.path());
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if is_dir {
                dirs.push(full);
            } else {
                files.push(full);
            }
            if dirs.len() + files.len() >= 120 {
                break;
            }
        }
        dirs.sort_by_key(|s| s.to_ascii_lowercase());
        files.sort_by_key(|s| s.to_ascii_lowercase());
        dirs.into_iter().chain(files).take(20).collect()
    })
    .await
    .unwrap_or_default()
}

#[tauri::command]
pub async fn configure_git_external_tool_cmd(_exe_path: Option<String>) -> Result<String, String> {
    if cfg!(feature = "mac-app-store") {
        return Err(
            "Mac App Store 沙盒版不支持修改 ~/.gitconfig / Modifying ~/.gitconfig is unavailable in the sandboxed Mac App Store edition"
                .into(),
        );
    }
    // Always resolve current executable path in Rust; never accept an untrusted frontend exe_path
    // for writing global `~/.gitconfig` difftool/mergetool commands.
    tokio::task::spawn_blocking(move || {
        let cur = crate::shell_integration::current_app_exe_path()?;
        let resolved_exe = clean_display_path(&cur);
        configure_git_external_tool(&resolved_exe)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn find_git_merge_base_cmd(
    repo_root: String,
    left_ref: String,
    right_ref: String,
) -> Result<String, String> {
    ensure_git_allowed()?;
    tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        find_git_merge_base(&r, &left_ref, &right_ref)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn compare_git_refs_merge_base_cmd(
    repo_root: String,
    left_ref: String,
    right_ref: String,
) -> Result<GitCompareResult, String> {
    ensure_git_allowed()?;
    tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        compare_git_refs_merge_base(&r, &left_ref, &right_ref)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn search_git_commits_cmd(
    repo_root: String,
    query: String,
    all_refs: Option<bool>,
    max_count: Option<usize>,
) -> Result<Vec<GitCommitInfo>, String> {
    ensure_git_allowed()?;
    tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        search_git_commits(
            &r,
            &query,
            all_refs.unwrap_or(false),
            max_count.unwrap_or(80),
        )
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn get_git_status_entries_cmd(repo_root: String) -> Result<Vec<GitStatusEntry>, String> {
    ensure_git_allowed()?;
    tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        get_git_status_entries(&r)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn stage_git_file_cmd(repo_root: String, rel_path: String) -> Result<(), String> {
    ensure_git_allowed()?;
    tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        stage_git_file(&r, &rel_path)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn unstage_git_file_cmd(repo_root: String, rel_path: String) -> Result<(), String> {
    ensure_git_allowed()?;
    tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        unstage_git_file(&r, &rel_path)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn git_commit_staged_cmd(
    state: State<'_, AppState>,
    repo_root: String,
    message: String,
    amend: Option<bool>,
) -> Result<GitCommitResult, String> {
    ensure_git_allowed()?;
    let do_amend = amend.unwrap_or(false);
    let repo_audit = repo_root.clone();
    let res = tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        git_commit_staged(&r, &message, do_amend)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.record_audit(
        "git_commit",
        "ok",
        vec![repo_audit],
        format!(
            "sha={}, branch={}, amend={}",
            res.short_hash, res.branch, res.amended
        ),
    );
    Ok(res)
}

#[tauri::command]
pub async fn git_stage_hunk_cmd(
    repo_root: String,
    patch_text: String,
    reverse: Option<bool>,
) -> Result<(), String> {
    ensure_git_allowed()?;
    let do_reverse = reverse.unwrap_or(false);
    tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        git_stage_hunk(&r, &patch_text, do_reverse)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn git_stash_push_cmd(
    state: State<'_, AppState>,
    repo_root: String,
    message: Option<String>,
    include_untracked: Option<bool>,
) -> Result<String, String> {
    ensure_git_allowed()?;
    let untracked = include_untracked.unwrap_or(false);
    if let Ok(r) = resolve_user_path(&repo_root) {
        state.watcher.mark_self_write_dir(&r);
    }
    let repo_after = repo_root.clone();
    let out = tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        git_stash_push(&r, message.as_deref(), untracked)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    if let Ok(r) = resolve_user_path(&repo_after) {
        state.watcher.mark_self_write_dir(&r);
    }
    state.record_audit("git_stash_push", "ok", vec![repo_after], out.clone());
    Ok(out)
}

#[tauri::command]
pub async fn git_stash_apply_cmd(
    state: State<'_, AppState>,
    repo_root: String,
    stash_ref: String,
) -> Result<(), String> {
    ensure_git_allowed()?;
    if let Ok(r) = resolve_user_path(&repo_root) {
        state.watcher.mark_self_write_dir(&r);
    }
    let repo_after = repo_root.clone();
    tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        git_stash_apply(&r, &stash_ref)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    if let Ok(r) = resolve_user_path(&repo_after) {
        state.watcher.mark_self_write_dir(&r);
    }
    Ok(())
}

#[tauri::command]
pub async fn git_stash_pop_cmd(
    state: State<'_, AppState>,
    repo_root: String,
    stash_ref: String,
) -> Result<(), String> {
    ensure_git_allowed()?;
    if let Ok(r) = resolve_user_path(&repo_root) {
        state.watcher.mark_self_write_dir(&r);
    }
    let repo_after = repo_root.clone();
    tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        git_stash_pop(&r, &stash_ref)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    if let Ok(r) = resolve_user_path(&repo_after) {
        state.watcher.mark_self_write_dir(&r);
    }
    Ok(())
}

#[tauri::command]
pub async fn git_stash_drop_cmd(
    state: State<'_, AppState>,
    repo_root: String,
    stash_ref: String,
) -> Result<(), String> {
    ensure_git_allowed()?;
    let repo_audit = repo_root.clone();
    let ref_audit = stash_ref.clone();
    tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        git_stash_drop(&r, &stash_ref)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.record_audit("git_stash_drop", "ok", vec![repo_audit], ref_audit);
    Ok(())
}

#[tauri::command]
pub async fn git_list_submodules_cmd(
    repo_root: String,
) -> Result<Vec<GitSubmoduleStatus>, String> {
    ensure_git_allowed()?;
    tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        git_list_submodules(&r)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn git_create_branch_cmd(
    state: State<'_, AppState>,
    repo_root: String,
    branch_name: String,
    start_point: Option<String>,
    checkout: bool,
) -> Result<GitActionResult, String> {
    ensure_git_allowed()?;
    if checkout {
        if let Ok(r) = resolve_user_path(&repo_root) {
            state.watcher.mark_self_write_dir(&r);
        }
    }
    let repo_audit = repo_root.clone();
    let branch_audit = branch_name.clone();
    let res = tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        git_create_branch(&r, &branch_name, start_point.as_deref(), checkout)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    if checkout {
        if let Ok(r) = resolve_user_path(&repo_audit) {
            state.watcher.mark_self_write_dir(&r);
        }
    }
    state.record_audit(
        "git_create_branch",
        if res.ok { "ok" } else { "error" },
        vec![repo_audit],
        format!("branch={branch_audit}, checkout={checkout}"),
    );
    Ok(res)
}

#[tauri::command]
pub async fn git_switch_branch_cmd(
    state: State<'_, AppState>,
    repo_root: String,
    branch_name: String,
) -> Result<GitActionResult, String> {
    ensure_git_allowed()?;
    if let Ok(r) = resolve_user_path(&repo_root) {
        state.watcher.mark_self_write_dir(&r);
    }
    let repo_audit = repo_root.clone();
    let branch_audit = branch_name.clone();
    let res = tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        git_switch_branch(&r, &branch_name)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    if let Ok(r) = resolve_user_path(&repo_audit) {
        state.watcher.mark_self_write_dir(&r);
    }
    state.record_audit(
        "git_switch_branch",
        if res.ok { "ok" } else { "error" },
        vec![repo_audit],
        format!("branch={branch_audit}"),
    );
    Ok(res)
}

#[tauri::command]
pub async fn git_delete_branch_cmd(
    state: State<'_, AppState>,
    repo_root: String,
    branch_name: String,
    force: bool,
) -> Result<GitActionResult, String> {
    ensure_git_allowed()?;
    let repo_audit = repo_root.clone();
    let branch_audit = branch_name.clone();
    let res = tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        git_delete_branch(&r, &branch_name, force)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.record_audit(
        "git_delete_branch",
        if res.ok { "ok" } else { "error" },
        vec![repo_audit],
        format!("branch={branch_audit}, force={force}"),
    );
    Ok(res)
}

#[tauri::command]
pub async fn git_fetch_remote_cmd(
    state: State<'_, AppState>,
    repo_root: String,
    remote: Option<String>,
    prune: bool,
) -> Result<GitActionResult, String> {
    ensure_git_allowed()?;
    let repo_audit = repo_root.clone();
    let remote_audit = remote.clone().unwrap_or_else(|| "origin".into());
    let res = tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        git_fetch_remote(&r, remote.as_deref(), prune)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.record_audit(
        "git_fetch_remote",
        if res.ok { "ok" } else { "error" },
        vec![repo_audit],
        format!("remote={remote_audit}, prune={prune}"),
    );
    Ok(res)
}

#[tauri::command]
pub async fn git_pull_remote_cmd(
    state: State<'_, AppState>,
    repo_root: String,
    remote: Option<String>,
    branch: Option<String>,
    rebase: bool,
) -> Result<GitActionResult, String> {
    ensure_git_allowed()?;
    if let Ok(r) = resolve_user_path(&repo_root) {
        state.watcher.mark_self_write_dir(&r);
    }
    let repo_audit = repo_root.clone();
    let remote_audit = remote.clone().unwrap_or_else(|| "origin".into());
    let res = tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        git_pull_remote(&r, remote.as_deref(), branch.as_deref(), rebase)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    if let Ok(r) = resolve_user_path(&repo_audit) {
        state.watcher.mark_self_write_dir(&r);
    }
    state.record_audit(
        "git_pull_remote",
        if res.ok { "ok" } else { "error" },
        vec![repo_audit],
        format!(
            "remote={remote_audit}, rebase={rebase}, conflicts={}",
            res.has_conflicts
        ),
    );
    Ok(res)
}

#[tauri::command]
pub async fn git_push_remote_cmd(
    state: State<'_, AppState>,
    repo_root: String,
    remote: Option<String>,
    branch: Option<String>,
    set_upstream: bool,
) -> Result<GitActionResult, String> {
    ensure_git_allowed()?;
    let repo_audit = repo_root.clone();
    let remote_audit = remote.clone().unwrap_or_else(|| "origin".into());
    let res = tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        git_push_remote(&r, remote.as_deref(), branch.as_deref(), set_upstream)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.record_audit(
        "git_push_remote",
        if res.ok { "ok" } else { "error" },
        vec![repo_audit],
        format!("remote={remote_audit}, set_upstream={set_upstream}"),
    );
    Ok(res)
}

#[tauri::command]
pub async fn git_merge_branch_cmd(
    state: State<'_, AppState>,
    repo_root: String,
    target_ref: String,
    no_ff: bool,
) -> Result<GitActionResult, String> {
    ensure_git_allowed()?;
    if let Ok(r) = resolve_user_path(&repo_root) {
        state.watcher.mark_self_write_dir(&r);
    }
    let repo_audit = repo_root.clone();
    let target_audit = target_ref.clone();
    let res = tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        git_merge_branch(&r, &target_ref, no_ff)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    if let Ok(r) = resolve_user_path(&repo_audit) {
        state.watcher.mark_self_write_dir(&r);
    }
    state.record_audit(
        "git_merge_branch",
        if res.ok { "ok" } else { "error" },
        vec![repo_audit],
        format!(
            "target={target_audit}, no_ff={no_ff}, conflicts={}",
            res.has_conflicts
        ),
    );
    Ok(res)
}

#[tauri::command]
pub async fn git_abort_merge_cmd(
    state: State<'_, AppState>,
    repo_root: String,
) -> Result<GitActionResult, String> {
    ensure_git_allowed()?;
    if let Ok(r) = resolve_user_path(&repo_root) {
        state.watcher.mark_self_write_dir(&r);
    }
    let repo_audit = repo_root.clone();
    let res = tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        git_abort_merge(&r)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    if let Ok(r) = resolve_user_path(&repo_audit) {
        state.watcher.mark_self_write_dir(&r);
    }
    state.record_audit(
        "git_abort_merge",
        if res.ok { "ok" } else { "error" },
        vec![repo_audit],
        res.summary.clone(),
    );
    Ok(res)
}

#[tauri::command]
pub async fn git_cherry_pick_cmd(
    state: State<'_, AppState>,
    repo_root: String,
    commit_hash: String,
) -> Result<GitActionResult, String> {
    ensure_git_allowed()?;
    if let Ok(r) = resolve_user_path(&repo_root) {
        state.watcher.mark_self_write_dir(&r);
    }
    let repo_audit = repo_root.clone();
    let commit_audit = commit_hash.clone();
    let res = tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        git_cherry_pick(&r, &commit_hash)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    if let Ok(r) = resolve_user_path(&repo_audit) {
        state.watcher.mark_self_write_dir(&r);
    }
    state.record_audit(
        "git_cherry_pick",
        if res.ok { "ok" } else { "error" },
        vec![repo_audit],
        format!("commit={commit_audit}, conflicts={}", res.has_conflicts),
    );
    Ok(res)
}

#[tauri::command]
pub async fn git_mark_conflict_resolved_cmd(
    state: State<'_, AppState>,
    repo_root: String,
    rel_path: String,
) -> Result<GitActionResult, String> {
    ensure_git_allowed()?;
    if let Ok(r) = resolve_user_path(&repo_root) {
        state.watcher.mark_self_write_dir(&r);
    }
    let repo_audit = repo_root.clone();
    let rel_audit = rel_path.clone();
    let res = tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        git_mark_conflict_resolved(&r, &rel_path)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    if let Ok(r) = resolve_user_path(&repo_audit) {
        state.watcher.mark_self_write_dir(&r);
    }
    state.record_audit(
        "git_mark_conflict_resolved",
        if res.ok { "ok" } else { "error" },
        vec![repo_audit, rel_audit],
        format!("conflicts_remaining={}", res.has_conflicts),
    );
    Ok(res)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalImportSummaryDto {
    pub source_format: String,
    pub imported_sessions: usize,
    pub imported_presets: usize,
    pub warnings: Vec<String>,
    pub store: SessionStoreData,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IdeIntegrationSnippetDto {
    pub id: String,
    pub tool_name: String,
    pub diff_command: String,
    pub merge_command: String,
    pub notes_zh: String,
    pub notes_en: String,
}

fn read_bounded_utf8_file(path: &Path, max_bytes: u64, label: &str) -> Result<String, String> {
    use std::io::Read as _;
    let f = std::fs::File::open(path).map_err(map_err)?;
    let mut buf = Vec::new();
    f.take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(map_err)?;
    if buf.len() as u64 > max_bytes {
        return Err(format!(
            "{label} 超过大小安全上限 ({} KB) / {label} exceeds safety size limit",
            max_bytes / 1024
        ));
    }
    String::from_utf8(buf).map_err(map_err)
}

#[tauri::command]
pub async fn get_license_status_cmd(state: State<'_, AppState>) -> Result<LicenseStatusDto, String> {
    let dir = state.workspace_dir.clone();
    tokio::task::spawn_blocking(move || load_license_status(&dir))
        .await
        .map_err(map_err)
}

#[tauri::command]
pub async fn activate_license_cmd(
    state: State<'_, AppState>,
    raw_or_path: String,
) -> Result<LicenseStatusDto, String> {
    if cfg!(feature = "mac-app-store") {
        return Err(
            "Mac App Store 版本不适用外部授权码机制 / External license keys are not used in the Mac App Store edition"
                .into(),
        );
    }
    let dir = state.workspace_dir.clone();
    let trimmed = raw_or_path.trim().to_string();
    let status = tokio::task::spawn_blocking(move || -> Result<LicenseStatusDto, String> {
        let content = if !trimmed.starts_with("CLEARDIFF1.")
            && !trimmed.starts_with('{')
            && !trimmed.starts_with("-----BEGIN")
            && Path::new(&trimmed).is_file()
        {
            let p = resolve_user_path(&trimmed).map_err(map_err)?;
            read_bounded_utf8_file(&p, 64 * 1024, "授权证书文件 / License file")?
        } else {
            trimmed
        };
        install_license(&dir, &content).map_err(map_err)
    })
    .await
    .map_err(map_err)??;
    state.record_audit(
        "license_activate",
        "ok",
        vec![status.license_id.clone().unwrap_or_default()],
        format!("edition={:?}, seats={}", status.edition, status.seats),
    );
    Ok(status)
}

#[tauri::command]
pub async fn remove_license_cmd(state: State<'_, AppState>) -> Result<LicenseStatusDto, String> {
    let dir = state.workspace_dir.clone();
    if cfg!(feature = "mac-app-store") {
        return tokio::task::spawn_blocking(move || load_license_status(&dir))
            .await
            .map_err(map_err);
    }
    let status = tokio::task::spawn_blocking(move || remove_workspace_license(&dir).map_err(map_err))
        .await
        .map_err(map_err)??;
    state.record_audit("license_remove", "ok", vec![], "removed workspace license");
    Ok(status)
}

#[tauri::command]
pub async fn verify_license_online_cmd(
    state: State<'_, AppState>,
) -> Result<LicenseStatusDto, String> {
    if cfg!(feature = "mac-app-store") {
        let dir = state.workspace_dir.clone();
        return tokio::task::spawn_blocking(move || load_license_status(&dir))
            .await
            .map_err(map_err);
    }
    if state.policy.disable_update_checks {
        return Err(
            "企业 IT 策略已禁止联网核验，当前保持纯离线验签 / Online license check disabled by enterprise policy"
                .into(),
        );
    }
    let dir = state.workspace_dir.clone();
    tokio::task::spawn_blocking(move || -> Result<LicenseStatusDto, String> {
        use std::io::Read as _;
        let Some(token) = read_active_license_token(&dir) else {
            return Ok(load_license_status(&dir));
        };
        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout_connect(std::time::Duration::from_secs(8))
            .timeout_read(std::time::Duration::from_secs(12))
            .user_agent(&format!("ClearDiff/{}", env!("CARGO_PKG_VERSION")))
            .build();
        let body = serde_json::json!({ "token": token }).to_string();
        let resp = agent
            .post("https://fwpt.cn/cleardiff-api/api/v1/license/verify")
            .set("Content-Type", "application/json")
            .send_string(&body)
            .map_err(|e| {
                format!("无法连接授权核验服务（离线模式不受影响） / Unable to reach license verification service (offline mode unaffected): {e}")
            })?;
        const MAX_VERIFY_BODY: u64 = 256 * 1024;
        let mut raw_buf = Vec::new();
        resp.into_reader()
            .take(MAX_VERIFY_BODY + 1)
            .read_to_end(&mut raw_buf)
            .map_err(|e| format!("读取授权核验响应失败 / Failed to read license verification response: {e}"))?;
        if raw_buf.len() as u64 > MAX_VERIFY_BODY {
            return Err("授权核验响应体积异常 / License verification response exceeds size limit".into());
        }
        let val: serde_json::Value = serde_json::from_slice(&raw_buf)
            .map_err(|e| format!("解析授权核验响应失败 / Failed to parse license verification response: {e}"))?;
        if let Some(att) = val.get("attestation").and_then(|v| v.as_str()) {
            apply_signed_revocation_attestation(&dir, att).map_err(map_err)?;
        }
        Ok(load_license_status(&dir))
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn get_enterprise_policy_cmd(
    state: State<'_, AppState>,
) -> Result<EffectivePolicyDto, String> {
    Ok(state.policy.clone())
}

#[tauri::command]
pub async fn get_audit_log_cmd(
    state: State<'_, AppState>,
    limit: Option<usize>,
) -> Result<Vec<AuditLogEntry>, String> {
    let dir = state.workspace_dir.clone();
    let custom = state.policy.audit_log_path.clone();
    let capped = limit.unwrap_or(100).clamp(1, 500);
    tokio::task::spawn_blocking(move || read_recent_audit_entries(&dir, custom.as_deref(), capped))
        .await
        .map_err(map_err)
}

#[tauri::command]
pub async fn verify_audit_log_cmd(state: State<'_, AppState>) -> Result<AuditVerifyReport, String> {
    let dir = state.workspace_dir.clone();
    let custom = state.policy.audit_log_path.clone();
    tokio::task::spawn_blocking(move || verify_audit_log(&dir, custom.as_deref()))
        .await
        .map_err(map_err)
}

#[tauri::command]
pub async fn import_external_config_cmd(
    state: State<'_, AppState>,
    file_path: String,
) -> Result<ExternalImportSummaryDto, String> {
    let (path, file_name, parsed) = tokio::task::spawn_blocking(move || -> Result<_, String> {
        let path = resolve_user_path(&file_path).map_err(map_err)?;
        let raw = read_bounded_utf8_file(&path, 16 * 1024 * 1024, "外部配置文件 / External config file")?;
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("config.xml")
            .to_string();
        let parsed = import_external_config(&file_name, &raw);
        Ok((path, file_name, parsed))
    })
    .await
    .map_err(map_err)??;
    let _ = file_name;
    let (staged, imported_sessions, imported_presets) = {
        let mut guard = state.store.write().map_err(map_err)?;
        let mut imported_sessions = 0usize;
        for s in parsed.sessions {
            guard.upsert_session(s);
            imported_sessions += 1;
        }
        let mut imported_presets = 0usize;
        for p in parsed.filter_presets {
            if guard.upsert_filter_preset(p).is_ok() {
                imported_presets += 1;
            }
        }
        (guard.clone(), imported_sessions, imported_presets)
    };
    persist_store_snapshot(&state, Vec::new()).await?;
    state.record_audit(
        "import_external_config",
        "ok",
        vec![clean_display_path(&path)],
        format!(
            "format={}, sessions={}, presets={}",
            parsed.source_format, imported_sessions, imported_presets
        ),
    );
    Ok(ExternalImportSummaryDto {
        source_format: parsed.source_format,
        imported_sessions,
        imported_presets,
        warnings: parsed.warnings,
        store: staged,
    })
}

#[tauri::command]
pub async fn get_ide_integration_snippets_cmd() -> Result<Vec<IdeIntegrationSnippetDto>, String> {
    let exe = crate::shell_integration::current_app_exe_path()
        .map(|p| clean_display_path(&p))
        .unwrap_or_else(|_| "ClearDiff".to_string());
    let quoted = format!("\"{exe}\"");
    Ok(vec![
        IdeIntegrationSnippetDto {
            id: "vscode".into(),
            tool_name: "VS Code".into(),
            diff_command: format!("{quoted} \"$1\" \"$2\""),
            merge_command: format!("{quoted} \"$LOCAL\" \"$REMOTE\" \"$BASE\" \"$MERGED\""),
            notes_zh: "在 VS Code 中配合「Open in External Diff Tool」或终端任务使用，可直接把当前对比文件送入 ClearDiff。".into(),
            notes_en: "Use with VS Code external diff extensions or tasks to open side-by-side or 3-way merges in ClearDiff.".into(),
        },
        IdeIntegrationSnippetDto {
            id: "jetbrains".into(),
            tool_name: "JetBrains IDEs (IDEA / WebStorm / PyCharm / CLion)".into(),
            diff_command: format!("Program: {exe}\nParameters: %1 %2"),
            merge_command: format!("Program: {exe}\nParameters: %1 %2 %3 %4"),
            notes_zh: "打开 Settings → Tools → Diff & Merge → External Diff Tools，填入上方程序路径与参数即可替换默认差异/合并器。".into(),
            notes_en: "Open Settings → Tools → Diff & Merge → External Diff Tools and paste the executable path and parameters.".into(),
        },
        IdeIntegrationSnippetDto {
            id: "tortoisegit".into(),
            tool_name: "TortoiseGit".into(),
            diff_command: format!("{quoted} %base %mine"),
            merge_command: format!("{quoted} %mine %theirs %base %merged"),
            notes_zh: "在 TortoiseGit Settings → Diff Viewer / Merge Tool 选择 External 并粘贴上方命令行。".into(),
            notes_en: "Select External under TortoiseGit Settings → Diff Viewer / Merge Tool and paste the command line.".into(),
        },
        IdeIntegrationSnippetDto {
            id: "svn".into(),
            tool_name: "Subversion (SVN / TortoiseSVN)".into(),
            diff_command: format!("svn diff --diff-cmd {quoted}"),
            merge_command: format!("{quoted} %mine %theirs %base %merged"),
            notes_zh: "TortoiseSVN 在 Settings → External Programs → Diff Viewer / Merge Tool 选 External 填入参数；命令行 SVN 使用 --diff-cmd。".into(),
            notes_en: "In TortoiseSVN, configure External Programs → Diff Viewer / Merge Tool; CLI SVN accepts --diff-cmd.".into(),
        },
    ])
}

#[tauri::command]
pub async fn get_fwpt_account_cmd(
    state: State<'_, AppState>,
) -> Result<crate::account::AccountPublicView, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    tokio::task::spawn_blocking(move || crate::account::get_account_public(&dir, portable))
        .await
        .map_err(|e| format!("读取账号状态失败: {e}"))
}

#[tauri::command]
pub async fn login_fwpt_account_cmd(
    state: State<'_, AppState>,
    account: String,
    password: String,
) -> Result<crate::account::AccountPublicView, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    tokio::task::spawn_blocking(move || {
        crate::account::login_direct(&dir, portable, account, password)
    })
    .await
    .map_err(|e| format!("登录线程异常: {e}"))?
}

#[tauri::command]
pub async fn register_fwpt_account_cmd(
    state: State<'_, AppState>,
    username: String,
    password: String,
    email: String,
) -> Result<crate::account::AccountPublicView, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    tokio::task::spawn_blocking(move || {
        crate::account::register_direct(&dir, portable, username, password, email)
    })
    .await
    .map_err(|e| format!("注册线程异常: {e}"))?
}

#[tauri::command]
pub async fn logout_fwpt_account_cmd(state: State<'_, AppState>) -> Result<(), String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    tokio::task::spawn_blocking(move || crate::account::logout(&dir, portable))
        .await
        .map_err(|e| format!("退出登录失败: {e}"))
}

#[tauri::command]
pub async fn delete_fwpt_account_cmd(
    state: State<'_, AppState>,
    password: String,
) -> Result<String, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    tokio::task::spawn_blocking(move || crate::account::delete_account(&dir, portable, password))
        .await
        .map_err(|e| format!("注销线程异常: {e}"))?
}

#[tauri::command]
pub async fn submit_app_feedback_cmd(
    state: State<'_, AppState>,
    input: crate::account::FeedbackSubmitInput,
) -> Result<serde_json::Value, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    tokio::task::spawn_blocking(move || crate::account::submit_feedback(&dir, portable, input))
        .await
        .map_err(|e| format!("提交反馈异常: {e}"))?
}

#[tauri::command]
pub async fn list_my_feedbacks_cmd(
    state: State<'_, AppState>,
) -> Result<serde_json::Value, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    tokio::task::spawn_blocking(move || crate::account::list_my_feedbacks(&dir, portable))
        .await
        .map_err(|e| format!("查询反馈列表异常: {e}"))?
}

#[tauri::command]
pub async fn mark_feedback_read_cmd(
    state: State<'_, AppState>,
    feedback_id: Option<i64>,
    all: Option<bool>,
) -> Result<(), String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let mark_all = all.unwrap_or(false);
    tokio::task::spawn_blocking(move || {
        crate::account::mark_feedback_read(&dir, portable, feedback_id, mark_all)
    })
    .await
    .map_err(|e| format!("标记已读异常: {e}"))?
}

#[tauri::command]
pub async fn list_remote_profiles_cmd(
    state: State<'_, AppState>,
) -> Result<Vec<RemoteProfile>, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    tokio::task::spawn_blocking(move || crate::remote_store::load_profiles(&dir, portable))
        .await
        .map_err(map_err)
}

#[tauri::command]
pub async fn save_remote_profile_cmd(
    state: State<'_, AppState>,
    profile: RemoteProfile,
    secret: Option<RemoteSecret>,
) -> Result<RemoteProfile, String> {
    ensure_remote_protocol_allowed(&profile, &state.policy)?;
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    tokio::task::spawn_blocking(move || {
        crate::remote_store::upsert_profile(&dir, portable, profile, secret)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn delete_remote_profile_cmd(
    state: State<'_, AppState>,
    id: String,
) -> Result<bool, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    tokio::task::spawn_blocking(move || crate::remote_store::delete_profile(&dir, portable, &id))
        .await
        .map_err(map_err)?
}

#[tauri::command]
pub async fn test_remote_profile_cmd(
    state: State<'_, AppState>,
    profile: RemoteProfile,
    secret: Option<RemoteSecret>,
) -> Result<RemoteTestResult, String> {
    ensure_remote_protocol_allowed(&profile, &state.policy)?;
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    tokio::task::spawn_blocking(move || {
        let effective_secret = match secret {
            Some(s) if s.has_any_secret() => s,
            _ if !profile.id.is_empty() => {
                // Security: only attach persisted credentials when the target endpoint identity
                // matches the saved profile on disk, preventing credential exfiltration by
                // editing host/port/bucket/username/endpoint before clicking "Test Connection".
                let saved = crate::remote_store::load_profiles_raw(&dir)
                    .into_iter()
                    .find(|p| p.id == profile.id);
                let identity_matches = saved.as_ref().is_some_and(|s| {
                    s.protocol == profile.protocol
                        && s.host.trim().eq_ignore_ascii_case(profile.host.trim())
                        && s.port == profile.port
                        && s.region.trim().eq_ignore_ascii_case(profile.region.trim())
                        && s.bucket.trim() == profile.bucket.trim()
                        && s.path_style == profile.path_style
                        && s.use_tls == profile.use_tls
                        && s.username.trim() == profile.username.trim()
                        && s.drive_id.trim() == profile.drive_id.trim()
                        && s.api_endpoint
                            .trim()
                            .eq_ignore_ascii_case(profile.api_endpoint.trim())
                        && s.oauth_client_id.trim() == profile.oauth_client_id.trim()
                });
                if identity_matches {
                    crate::remote_store::load_secret_for_profile(&dir, portable, &profile.id)
                } else {
                    return Err(
                        "连接主机、端口、协议或用户名已变更，请重新输入密码/密钥后再测试连接 / Connection target changed; please re-enter credentials before testing"
                            .to_string(),
                    );
                }
            }
            _ => RemoteSecret::default(),
        };
        let backend = connect_remote(&profile, &effective_secret)?;
        backend.test_connection("")
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn compare_file_info_cmd(
    state: State<'_, AppState>,
    left_path: String,
    right_path: String,
    archive_password: Option<String>,
) -> Result<FileInfoCompare, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    tokio::task::spawn_blocking(move || -> Result<FileInfoCompare, String> {
        let l = materialize_side_path_to_temp(
            &left_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            false,
        )?;
        let r = materialize_side_path_to_temp(
            &right_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            false,
        )?;
        let mut res = compare_file_info(l.as_path(), r.as_path()).map_err(map_err)?;
        if is_virtual_or_remote_path(&left_path) {
            res.left.path = left_path;
        }
        if is_virtual_or_remote_path(&right_path) {
            res.right.path = right_path;
        }
        Ok(res)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn compare_images_ex_cmd(
    state: State<'_, AppState>,
    left_path: String,
    right_path: String,
    options: ImageCompareOptions,
    archive_password: Option<String>,
) -> Result<ImageCompareResult, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    tokio::task::spawn_blocking(move || -> Result<ImageCompareResult, String> {
        let l = materialize_side_path_to_temp(
            &left_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            false,
        )?;
        let r = materialize_side_path_to_temp(
            &right_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            false,
        )?;
        let mut res =
            compare_images_with_options(l.as_path(), r.as_path(), &options).map_err(map_err)?;
        if is_virtual_or_remote_path(&left_path) {
            res.left.path = left_path;
        }
        if is_virtual_or_remote_path(&right_path) {
            res.right.path = right_path;
        }
        Ok(res)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn auto_align_images_cmd(
    state: State<'_, AppState>,
    left_path: String,
    right_path: String,
    max_shift: Option<i32>,
    archive_password: Option<String>,
) -> Result<ImageAlignResult, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    tokio::task::spawn_blocking(move || -> Result<ImageAlignResult, String> {
        let l = materialize_side_path_to_temp(
            &left_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            false,
        )?;
        let r = materialize_side_path_to_temp(
            &right_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            false,
        )?;
        auto_align_images(l.as_path(), r.as_path(), max_shift.unwrap_or(24)).map_err(map_err)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn copy_entries_to_folder_cmd(
    state: State<'_, AppState>,
    source_root: String,
    target_root: String,
    rel_paths: Vec<String>,
) -> Result<CopyToFolderReport, String> {
    let src_copy = source_root.clone();
    let dst_copy = target_root.clone();
    let report = tokio::task::spawn_blocking(move || {
        let src = resolve_user_path(&source_root)?;
        let dst = resolve_user_path(&target_root)?;
        copy_entries_to_folder(&src, &dst, &rel_paths)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.record_audit(
        "copy_to_folder",
        if report.errors.is_empty() { "ok" } else { "partial" },
        vec![src_copy, dst_copy],
        format!("copied={} bytes={}", report.copied_files, report.bytes_copied),
    );
    Ok(report)
}

#[tauri::command]
pub async fn batch_rename_entries_cmd(
    state: State<'_, AppState>,
    root: String,
    rel_paths: Vec<String>,
    options: BatchRenameOptions,
) -> Result<BatchRenameReport, String> {
    let root_copy = root.clone();
    let dry = options.dry_run;
    let report = tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&root)?;
        batch_rename_entries(&r, &rel_paths, &options)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    if !dry {
        state.record_audit(
            "batch_rename",
            if report.errors.is_empty() { "ok" } else { "partial" },
            vec![root_copy],
            format!("renamed={} conflicts={}", report.renamed_count, report.conflict_count),
        );
    }
    Ok(report)
}

#[tauri::command]
pub async fn export_folder_diff_patch_cmd(
    result: FolderCompareResult,
    max_files: Option<usize>,
) -> Result<String, String> {
    tokio::task::spawn_blocking(move || export_folder_diff_patch(&result, max_files.unwrap_or(200)))
        .await
        .map_err(map_err)
}

#[tauri::command]
pub async fn export_hex_diff_html_cmd(
    state: State<'_, AppState>,
    left_path: String,
    right_path: String,
    start_offset: u64,
    max_bytes: usize,
    bytes_per_row: usize,
) -> Result<String, String> {
    let locale = state
        .store
        .read()
        .map(|s| s.preferences.locale.clone())
        .unwrap_or_else(|_| "auto".into());
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    tokio::task::spawn_blocking(move || -> Result<String, String> {
        let l = materialize_side_path_to_temp(&left_path, &dir, portable, &policy, None, true)?;
        let r = materialize_side_path_to_temp(&right_path, &dir, portable, &policy, None, true)?;
        export_hex_diff_html_localized(
            l.as_path(),
            r.as_path(),
            start_offset,
            max_bytes,
            bytes_per_row,
            &locale,
        )
        .map_err(map_err)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn merge_three_way_ex_cmd(
    left: String,
    base: String,
    right: String,
    options: MergeOptions,
) -> Result<ThreeWayMergeResult, String> {
    tokio::task::spawn_blocking(move || {
        if !options.manual_anchors.is_empty() {
            merge_three_way_with_anchors(&left, &base, &right, &options, &options.manual_anchors)
        } else {
            merge_three_way_with_options(&left, &base, &right, &options)
        }
    })
    .await
    .map_err(map_err)
}

#[tauri::command]
pub async fn export_three_way_merge_html_cmd(
    state: State<'_, AppState>,
    title: String,
    left_label: String,
    base_label: String,
    right_label: String,
    result: ThreeWayMergeResult,
) -> Result<String, String> {
    let locale = state
        .store
        .read()
        .map(|s| s.preferences.locale.clone())
        .unwrap_or_else(|_| "auto".into());
    tokio::task::spawn_blocking(move || {
        export_three_way_merge_html_localized(
            &title,
            &left_label,
            &base_label,
            &right_label,
            &result,
            &locale,
        )
    })
    .await
    .map_err(map_err)
}

// ============================================================================
// Rich Office / Local Offline OCR / Visual PDF Page Diff Commands
// ============================================================================

#[tauri::command]
pub async fn detect_ocr_engine_cmd(
    state: State<'_, AppState>,
    custom_path: Option<String>,
) -> Result<OcrEngineInfo, String> {
    if state.policy.disable_ocr {
        return Ok(OcrEngineInfo {
            available: false,
            kind: OcrEngineKind::Unavailable,
            engine_name: "Disabled by Policy".into(),
            binary_path: None,
            version: None,
            detail: "企业 IT 策略已禁用本地 OCR 文本识别 / Local OCR is disabled by enterprise policy"
                .into(),
        });
    }
    tokio::task::spawn_blocking(move || detect_local_ocr_engine(custom_path.as_deref()))
        .await
        .map_err(map_err)
}

#[tauri::command]
pub async fn run_ocr_on_file_cmd(
    state: State<'_, AppState>,
    path: String,
    language: Option<String>,
    custom_path: Option<String>,
    max_pages: Option<usize>,
    pdf_password: Option<String>,
) -> Result<OcrResult, String> {
    if state.policy.disable_ocr {
        return Err(
            "企业 IT 策略已禁用本地 OCR 文本识别 / Local OCR is disabled by enterprise policy"
                .into(),
        );
    }
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    tokio::task::spawn_blocking(move || -> Result<OcrResult, String> {
        let materialized =
            materialize_side_path_to_temp(&path, &dir, portable, &policy, None, false)?;
        let mut opts = OcrOptions {
            language: language
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            custom_binary_path: custom_path
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            pdf_password,
            ..Default::default()
        };
        if let Some(mp) = max_pages {
            opts.max_pages = mp;
        }
        let is_pdf = path
            .trim()
            .to_ascii_lowercase()
            .ends_with(".pdf")
            || materialized
                .as_path()
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
        if is_pdf {
            run_local_ocr_on_pdf(materialized.as_path(), &opts).map_err(map_err)
        } else {
            run_local_ocr_on_image(materialized.as_path(), &opts).map_err(map_err)
        }
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn inspect_pdf_document_cmd(
    state: State<'_, AppState>,
    path: String,
    password: Option<String>,
) -> Result<PdfDocumentInfo, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    tokio::task::spawn_blocking(move || -> Result<PdfDocumentInfo, String> {
        let materialized =
            materialize_side_path_to_temp(&path, &dir, portable, &policy, None, false)?;
        let mut info =
            inspect_pdf_pages(materialized.as_path(), password.as_deref()).map_err(map_err)?;
        if is_virtual_or_remote_path(&path) {
            info.path = path;
        }
        Ok(info)
    })
    .await
    .map_err(map_err)?
}

fn resolve_effective_pdf_renderer_path(
    state: &AppState,
    override_path: Option<String>,
) -> Option<String> {
    let from_override = override_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if from_override.is_some() {
        return from_override;
    }
    state
        .store
        .read()
        .ok()
        .and_then(|g| g.preferences.pdf_renderer_path.clone())
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

#[tauri::command]
pub async fn render_pdf_page_cmd(
    state: State<'_, AppState>,
    path: String,
    page_index: usize,
    dpi: Option<u32>,
    password: Option<String>,
    renderer_path_override: Option<String>,
) -> Result<RenderedPdfPage, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    let custom_renderer = resolve_effective_pdf_renderer_path(&state, renderer_path_override);
    tokio::task::spawn_blocking(move || -> Result<RenderedPdfPage, String> {
        let materialized =
            materialize_side_path_to_temp(&path, &dir, portable, &policy, None, false)?;
        render_pdf_page_png_with_renderer(
            materialized.as_path(),
            page_index,
            dpi.unwrap_or(144),
            password.as_deref(),
            custom_renderer.as_deref(),
        )
        .map_err(map_err)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn compare_pdf_visual_page_cmd(
    state: State<'_, AppState>,
    left_path: String,
    right_path: String,
    page_index: usize,
    dpi: Option<u32>,
    left_password: Option<String>,
    right_password: Option<String>,
    renderer_path_override: Option<String>,
) -> Result<PdfPageVisualDiff, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    let custom_renderer = resolve_effective_pdf_renderer_path(&state, renderer_path_override);
    tokio::task::spawn_blocking(move || -> Result<PdfPageVisualDiff, String> {
        let l = materialize_side_path_to_temp(&left_path, &dir, portable, &policy, None, false)?;
        let r = materialize_side_path_to_temp(&right_path, &dir, portable, &policy, None, false)?;
        compare_pdf_pages_visual_with_renderer(
            l.as_path(),
            r.as_path(),
            page_index,
            dpi.unwrap_or(144),
            left_password.as_deref(),
            right_password.as_deref(),
            custom_renderer.as_deref(),
        )
        .map_err(map_err)
    })
    .await
    .map_err(map_err)?
}

// ============================================================================
// Atomic ZIP Archive Write-Back & Portable / MTP Device Discovery
// ============================================================================

#[tauri::command]
pub async fn write_archive_entry_cmd(
    state: State<'_, AppState>,
    archive_path: String,
    inner_path: String,
    content_base64: Option<String>,
    text_content: Option<String>,
) -> Result<ArchiveWriteSummary, String> {
    if let Ok(arch) = resolve_user_path(&archive_path) {
        state.watcher.mark_self_write(&arch);
    }
    let inner_audit = inner_path.clone();
    let summary = tokio::task::spawn_blocking(move || {
        let arch = resolve_user_path(&archive_path)?;
        let bytes = if let Some(b64) = content_base64 {
            cleardiff_media::decode_base64_bounded(&b64, MAX_ARCHIVE_ENTRY_BYTES as usize)?
        } else if let Some(txt) = text_content {
            if txt.len() as u64 > MAX_ARCHIVE_ENTRY_BYTES {
                return Err(cleardiff_core::CoreError::FileTooLarge(
                    "写入压缩包的文本体积超出上限 / Archive text entry exceeds size limit".into(),
                ));
            }
            txt.into_bytes()
        } else {
            return Err(cleardiff_core::CoreError::InvalidInput(
                "必须提供 contentBase64 或 textContent / Either contentBase64 or textContent is required"
                    .into(),
            ));
        };
        write_zip_entry(&arch, &inner_path, &bytes)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.watcher.mark_self_write(Path::new(&summary.archive_path));
    state.record_audit(
        "archive_write_entry",
        "ok",
        vec![format!("{}!/{inner_audit}", summary.archive_path)],
        format!(
            "written={}, updated={}, added={}, bytes={}",
            summary.entries_written,
            summary.entries_updated,
            summary.entries_added,
            summary.archive_size_bytes
        ),
    );
    Ok(summary)
}

#[tauri::command]
pub async fn copy_file_into_archive_cmd(
    state: State<'_, AppState>,
    src_path: String,
    archive_path: String,
    inner_path: String,
) -> Result<ArchiveWriteSummary, String> {
    if let Ok(arch) = resolve_user_path(&archive_path) {
        state.watcher.mark_self_write(&arch);
    }
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    let src_audit = src_path.clone();
    let inner_audit = inner_path.clone();
    let summary = tokio::task::spawn_blocking(move || -> Result<ArchiveWriteSummary, String> {
        let src = materialize_side_path_to_temp(&src_path, &dir, portable, &policy, None, false)?;
        let arch = resolve_user_path(&archive_path).map_err(map_err)?;
        copy_file_into_zip(src.as_path(), &arch, &inner_path).map_err(map_err)
    })
    .await
    .map_err(map_err)??;
    state.watcher.mark_self_write(Path::new(&summary.archive_path));
    state.record_audit(
        "archive_copy_entry",
        "ok",
        vec![src_audit, format!("{}!/{inner_audit}", summary.archive_path)],
        format!(
            "written={}, updated={}, added={}, bytes={}",
            summary.entries_written,
            summary.entries_updated,
            summary.entries_added,
            summary.archive_size_bytes
        ),
    );
    Ok(summary)
}

#[tauri::command]
pub async fn delete_archive_entry_cmd(
    state: State<'_, AppState>,
    archive_path: String,
    inner_path: String,
) -> Result<ArchiveWriteSummary, String> {
    if state.policy.disable_permanent_delete {
        return Err(
            "企业 IT 策略已禁止永久删除操作，无法从压缩包内永久移除条目 / Permanent deletion is disabled by enterprise policy; cannot delete entries inside an archive"
                .into(),
        );
    }
    if let Ok(arch) = resolve_user_path(&archive_path) {
        state.watcher.mark_self_write(&arch);
    }
    let inner_audit = inner_path.clone();
    let summary = tokio::task::spawn_blocking(move || {
        let arch = resolve_user_path(&archive_path)?;
        delete_zip_entry(&arch, &inner_path)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.watcher.mark_self_write(Path::new(&summary.archive_path));
    state.record_audit(
        "archive_delete_entry",
        "ok",
        vec![format!("{}!/{inner_audit}", summary.archive_path)],
        format!(
            "deleted={}, remaining={}, bytes={}",
            summary.entries_deleted, summary.total_entries, summary.archive_size_bytes
        ),
    );
    Ok(summary)
}

#[tauri::command]
pub async fn rename_archive_entry_cmd(
    state: State<'_, AppState>,
    archive_path: String,
    old_inner: String,
    new_inner: String,
) -> Result<ArchiveWriteSummary, String> {
    if let Ok(arch) = resolve_user_path(&archive_path) {
        state.watcher.mark_self_write(&arch);
    }
    let old_audit = old_inner.clone();
    let new_audit = new_inner.clone();
    let summary = tokio::task::spawn_blocking(move || {
        let arch = resolve_user_path(&archive_path)?;
        rename_zip_entry(&arch, &old_inner, &new_inner)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.watcher.mark_self_write(Path::new(&summary.archive_path));
    state.record_audit(
        "archive_rename_entry",
        "ok",
        vec![
            format!("{}!/{old_audit}", summary.archive_path),
            format!("{}!/{new_audit}", summary.archive_path),
        ],
        format!(
            "total={}, bytes={}",
            summary.total_entries, summary.archive_size_bytes
        ),
    );
    Ok(summary)
}

#[tauri::command]
pub async fn list_nested_archive_entries_cmd(
    virtual_archive_path: String,
    password: Option<String>,
) -> Result<Vec<NestedArchiveEntry>, String> {
    tokio::task::spawn_blocking(move || {
        let normalized = normalize_archive_virtual_input(&virtual_archive_path)?;
        list_nested_archive_entries(&normalized, password.as_deref())
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn list_portable_devices_cmd() -> Result<Vec<PortableDeviceInfo>, String> {
    tokio::task::spawn_blocking(list_portable_devices)
        .await
        .map_err(map_err)
}

// ============================================================================
// Cloud Storage Listing, Remote Rename, SSH/AWS Discovery & Remote Sync
// ============================================================================

#[tauri::command]
pub async fn list_remote_dir_cmd(
    state: State<'_, AppState>,
    profile_id: String,
    sub_path: Option<String>,
    max_depth: Option<usize>,
) -> Result<Vec<RemoteEntry>, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    tokio::task::spawn_blocking(move || {
        let (profile, secret) =
            crate::remote_store::load_profile_with_secret(&dir, portable, &profile_id)?;
        ensure_remote_protocol_allowed(&profile, &policy)?;
        list_remote_dir(&profile, &secret, sub_path.as_deref().unwrap_or(""), max_depth)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn rename_remote_entry_cmd(
    state: State<'_, AppState>,
    profile_id: String,
    old_path: String,
    new_path: String,
) -> Result<(), String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    let old_audit = build_remote_uri(&profile_id, &old_path);
    let new_audit = build_remote_uri(&profile_id, &new_path);
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        let (profile, secret) =
            crate::remote_store::load_profile_with_secret(&dir, portable, &profile_id)?;
        ensure_remote_protocol_allowed(&profile, &policy)?;
        rename_remote_entry(&profile, &secret, &old_path, &new_path)
    })
    .await
    .map_err(map_err)??;
    state.record_audit(
        "rename_remote_entry",
        "ok",
        vec![old_audit, new_audit],
        "renamed remote entry",
    );
    Ok(())
}

#[tauri::command]
pub async fn import_ssh_known_hosts_cmd() -> Result<Vec<KnownHostEntry>, String> {
    tokio::task::spawn_blocking(import_system_known_hosts)
        .await
        .map_err(map_err)
}

#[tauri::command]
pub async fn parse_ssh_config_cmd(host: String) -> Result<Option<SshConfigHint>, String> {
    tokio::task::spawn_blocking(move || parse_ssh_config_for_host(&host))
        .await
        .map_err(map_err)
}

#[tauri::command]
pub async fn load_aws_profile_cmd(
    profile_name: String,
) -> Result<Option<AwsProfileCredentials>, String> {
    tokio::task::spawn_blocking(move || load_aws_credentials_profile(&profile_name))
        .await
        .map_err(map_err)
}

fn parse_remote_sync_direction(raw: &str) -> Result<RemoteSyncDirection, String> {
    match raw.trim().to_ascii_lowercase().replace('_', "-").as_str() {
        "lefttoright" | "left-to-right" | "lr" | "update-lr" => {
            Ok(RemoteSyncDirection::LeftToRight)
        }
        "righttoleft" | "right-to-left" | "rl" | "update-rl" => {
            Ok(RemoteSyncDirection::RightToLeft)
        }
        "mirrorlefttoright" | "mirror-left-to-right" | "mirror-lr" | "mirror" => {
            Ok(RemoteSyncDirection::MirrorLeftToRight)
        }
        "bidirectional" | "twoway" | "two-way" => Ok(RemoteSyncDirection::Bidirectional),
        other => Err(format!(
            "不支持的远程同步方向 ({other}) / Unsupported remote sync direction"
        )),
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn sync_remote_to_remote_cmd(
    state: State<'_, AppState>,
    left_profile_id: String,
    left_sub_path: String,
    right_profile_id: String,
    right_sub_path: String,
    direction: String,
    dry_run: bool,
    resume_checkpoint: Option<bool>,
) -> Result<RemoteToRemoteSyncResult, String> {
    let sync_dir = parse_remote_sync_direction(&direction)?;
    if !dry_run
        && sync_dir == RemoteSyncDirection::MirrorLeftToRight
        && state.policy.disable_permanent_delete
    {
        return Err(
            "企业 IT 策略已禁止永久删除操作，镜像同步（删除目标端多余文件）已被阻止 / Permanent deletion is disabled by enterprise policy; mirror sync deletion is blocked"
                .into(),
        );
    }
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    let use_checkpoint = resume_checkpoint != Some(false);
    let left_audit = format!("remote://{left_profile_id}/{left_sub_path}");
    let right_audit = format!("remote://{right_profile_id}/{right_sub_path}");

    let res = tokio::task::spawn_blocking(move || -> Result<RemoteToRemoteSyncResult, String> {
        let (left_profile, left_secret) =
            crate::remote_store::load_profile_with_secret(&dir, portable, &left_profile_id)?;
        let (right_profile, right_secret) =
            crate::remote_store::load_profile_with_secret(&dir, portable, &right_profile_id)?;
        ensure_remote_protocol_allowed(&left_profile, &policy)?;
        ensure_remote_protocol_allowed(&right_profile, &policy)?;

        let left_cfg =
            RemoteConnectionConfig::new(left_profile, left_secret).with_sub_path(&left_sub_path);
        let right_cfg = RemoteConnectionConfig::new(right_profile, right_secret)
            .with_sub_path(&right_sub_path);
        let req = RemoteToRemoteSyncRequest {
            direction: sync_dir,
            dry_run,
            left_sub_path: String::new(),
            right_sub_path: String::new(),
            resume_from_checkpoint: use_checkpoint,
            ..Default::default()
        };
        let pair_hash = cleardiff_core::sha256_hex(
            format!("{}->{}", left_cfg.endpoint_uri(), right_cfg.endpoint_uri()).as_bytes(),
        );
        let ckpt_path = dir
            .join("remote-sync")
            .join(&pair_hash[..16])
            .join(DEFAULT_CHECKPOINT_FILENAME);
        let ckpt_arg = if use_checkpoint {
            Some(ckpt_path.as_path())
        } else {
            None
        };
        sync_remote_to_remote(&left_cfg, &right_cfg, &req, ckpt_arg).map_err(map_err)
    })
    .await
    .map_err(map_err)??;

    if !dry_run {
        state.record_audit(
            "remote_to_remote_sync",
            if res.errors.is_empty() { "ok" } else { "partial" },
            vec![left_audit, right_audit],
            format!(
                "direction={direction}, transferred={}, skipped={}, deleted={}, bytes={}",
                res.files_transferred,
                res.files_skipped_resumed,
                res.files_deleted,
                res.bytes_transferred
            ),
        );
    }
    Ok(res)
}

// ============================================================================
// Structural Semantic Code Diff
// ============================================================================

#[tauri::command]
pub async fn compare_semantic_code_cmd(
    left_text: String,
    right_text: String,
    language: String,
) -> Result<SemanticDiffResult, String> {
    tokio::task::spawn_blocking(move || compare_semantic(&left_text, &right_text, &language))
        .await
        .map_err(map_err)
}

// ============================================================================
// Enterprise Floating Seat Leases & Signed CRL Revocation Sync
// ============================================================================

const DEFAULT_LICENSE_SERVER_URL: &str = "https://fwpt.cn/cleardiff-api";

fn is_loopback_host(host: &str) -> bool {
    let lower = host.trim().to_ascii_lowercase();
    lower == "localhost"
        || lower == "127.0.0.1"
        || lower == "[::1]"
        || lower == "::1"
        || lower.starts_with("127.")
}

fn is_forbidden_metadata_host(host: &str) -> bool {
    let lower = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    lower.is_empty()
        || lower == "0.0.0.0"
        || lower == "::"
        || lower.starts_with("169.254.")
        || lower.starts_with("fe80:")
        || lower == "100.100.100.200"
        || lower == "metadata.google.internal"
        || lower == "metadata"
}

fn extract_host_from_authority(authority: &str) -> &str {
    if let Some(rest) = authority.strip_prefix('[') {
        if let Some(end) = rest.find(']') {
            return &authority[..=end + 1];
        }
    }
    authority.split(':').next().unwrap_or(authority)
}

pub fn validate_license_server_url(
    raw: &str,
    allow_http_non_loopback: bool,
) -> Result<String, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() || trimmed.len() > 512 {
        return Err("无效的授权服务器地址 / Invalid license server URL".into());
    }
    if trimmed.chars().any(|c| {
        c.is_control()
            || c.is_whitespace()
            || matches!(c, '@' | '?' | '#' | '\\' | '"' | '\'' | '`' | '<' | '>')
    }) {
        return Err(
            "授权服务器地址包含非法字符 / License server URL contains disallowed characters".into(),
        );
    }
    let (is_http, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        (false, r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        (true, r)
    } else {
        return Err(
            "授权服务器地址必须使用 https://（本机调试允许 http://127.0.0.1） / License server URL must use https://"
                .into(),
        );
    };
    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() {
        return Err("无效的授权服务器主机名 / Invalid license server host".into());
    }
    let host = extract_host_from_authority(authority);
    if is_forbidden_metadata_host(host) {
        return Err(
            "拒绝访问保留元数据或非法主机地址 / Refusing disallowed or link-local metadata host"
                .into(),
        );
    }
    if is_http && !allow_http_non_loopback && !is_loopback_host(host) {
        return Err(
            "非本机授权服务器必须使用 https:// / Non-loopback license server URLs must use https://"
                .into(),
        );
    }
    Ok(trimmed.to_string())
}

fn resolve_license_server_base(
    policy: &EffectivePolicyDto,
    requested_url: Option<&str>,
) -> Result<String, String> {
    if let Some(ref locked) = policy.floating_license_url {
        return validate_license_server_url(locked, true);
    }
    if let Some(custom) = requested_url.map(str::trim).filter(|s| !s.is_empty()) {
        return validate_license_server_url(custom, false);
    }
    Ok(DEFAULT_LICENSE_SERVER_URL.to_string())
}

fn load_or_create_device_id(workspace_dir: &Path) -> String {
    let path = workspace_dir.join("device_id.txt");
    if let Ok(raw) = std::fs::read_to_string(&path) {
        let trimmed = raw.trim();
        if (8..=128).contains(&trimmed.len())
            && trimmed
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        {
            return trimmed.to_string();
        }
    }
    let generated = format!("cd-{}", uuid::Uuid::new_v4().simple());
    let _ = cleardiff_core::atomic_write_bytes(&path, generated.as_bytes());
    generated
}

fn current_device_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(64).collect())
        .unwrap_or_else(|| format!("ClearDiff ({})", std::env::consts::OS))
}

fn license_http_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .redirects(0)
        .timeout_connect(std::time::Duration::from_secs(8))
        .timeout_read(std::time::Duration::from_secs(15))
        .timeout_write(std::time::Duration::from_secs(10))
        .user_agent(&format!("ClearDiff/{}", env!("CARGO_PKG_VERSION")))
        .build()
}

fn read_bounded_ureq_response(
    res: Result<ureq::Response, ureq::Error>,
    max_bytes: u64,
    context_label: &str,
) -> Result<(u16, String), String> {
    let (status, resp) = match res {
        Ok(r) => (r.status(), r),
        Err(ureq::Error::Status(st, r)) => (st, r),
        Err(e) => {
            return Err(format!(
                "无法连接{context_label} / Unable to reach {context_label}: {e}"
            ));
        }
    };
    let mut buf = Vec::new();
    resp.into_reader()
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| format!("读取{context_label}响应失败 / Failed to read response: {e}"))?;
    if buf.len() as u64 > max_bytes {
        return Err(format!(
            "{context_label}响应体积超出安全上限 / Response exceeds safety size limit"
        ));
    }
    String::from_utf8(buf)
        .map(|s| (status, s))
        .map_err(|e| format!("{context_label}响应编码无效 / Invalid UTF-8 response: {e}"))
}

fn extract_api_error_message(val: &serde_json::Value, status: u16, fallback: &str) -> String {
    val.get("message")
        .or_else(|| val.get("error"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("{fallback} (HTTP {status})"))
}

#[tauri::command]
pub async fn checkout_floating_seat_cmd(
    state: State<'_, AppState>,
    server_url: Option<String>,
    mode: Option<String>,
) -> Result<SeatLeaseState, String> {
    if cfg!(feature = "mac-app-store") {
        return Err(
            "Mac App Store 版本不适用企业浮动席位签出 / Floating seat checkout is not used in the Mac App Store edition"
                .into(),
        );
    }
    if state.policy.disable_update_checks {
        return Err(
            "企业 IT 策略已启用纯离线模式，禁止联网签出浮动席位 / Floating seat checkout is disabled by enterprise offline policy"
                .into(),
        );
    }
    let normalized_mode = match mode.as_deref().map(str::trim).unwrap_or("floating") {
        "" | "floating" | "Floating" => "floating",
        "fixed" | "Fixed" => "fixed",
        other => {
            return Err(format!(
                "不支持的席位模式 ({other})，仅支持 floating 或 fixed / Unsupported seat mode"
            ));
        }
    };
    let base_url = resolve_license_server_base(&state.policy, server_url.as_deref())?;
    let dir = state.workspace_dir.clone();

    let lease = tokio::task::spawn_blocking(move || -> Result<SeatLeaseState, String> {
        let token = read_active_license_token(&dir).ok_or_else(|| {
            "尚未安装商业授权证书，无法签出浮动席位 / No active commercial license installed"
                .to_string()
        })?;
        let device_id = load_or_create_device_id(&dir);
        let device_name = current_device_name();
        let url = format!("{base_url}/api/v1/seats/checkout");
        let body = serde_json::json!({
            "licenseToken": token,
            "deviceId": device_id,
            "deviceName": device_name,
            "appVersion": env!("CARGO_PKG_VERSION"),
            "platform": std::env::consts::OS,
            "mode": normalized_mode,
        })
        .to_string();
        let (status, raw_text) = read_bounded_ureq_response(
            license_http_agent()
                .post(&url)
                .set("Content-Type", "application/json")
                .send_string(&body),
            256 * 1024,
            "企业浮动席位服务",
        )?;
        let val: serde_json::Value = serde_json::from_str(&raw_text)
            .map_err(|e| format!("解析席位签出响应失败 / Failed to parse checkout response: {e}"))?;
        if status != 200 || !val.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
            return Err(extract_api_error_message(
                &val,
                status,
                "浮动席位签出失败 / Seat checkout failed",
            ));
        }
        let lease_token = val
            .get("leaseToken")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "服务器未返回签名的席位租约令牌 / Missing signed leaseToken".to_string())?;
        let verified =
            verify_seat_lease_token(lease_token, None, now_epoch_ms()).map_err(map_err)?;
        save_seat_lease(&dir, &verified).map_err(map_err)?;
        Ok(verified)
    })
    .await
    .map_err(map_err)??;

    state.record_audit(
        "seat_checkout",
        "ok",
        vec![lease.license_id.clone()],
        format!(
            "lease_id={}, mode={:?}, used={}/{}",
            lease.lease_id, lease.mode, lease.seats_used, lease.seats_total
        ),
    );
    Ok(lease)
}

#[tauri::command]
pub async fn heartbeat_floating_seat_cmd(
    state: State<'_, AppState>,
    server_url: Option<String>,
) -> Result<SeatLeaseState, String> {
    if cfg!(feature = "mac-app-store") {
        return Err(
            "Mac App Store 版本不适用企业浮动席位心跳 / Floating seat heartbeat is not used in the Mac App Store edition"
                .into(),
        );
    }
    if state.policy.disable_update_checks {
        return Err(
            "企业 IT 策略已启用纯离线模式，禁止联网续租浮动席位 / Floating seat heartbeat is disabled by enterprise offline policy"
                .into(),
        );
    }
    let base_url = resolve_license_server_base(&state.policy, server_url.as_deref())?;
    let dir = state.workspace_dir.clone();

    tokio::task::spawn_blocking(move || -> Result<SeatLeaseState, String> {
        let cached = load_seat_lease(&dir);
        let license_token = read_active_license_token(&dir);
        if cached.is_none() && license_token.is_none() {
            return Err(
                "当前无活跃席位租约或商业授权，请先签出租约 / No active seat lease or license found"
                    .into(),
            );
        }
        let device_id = cached
            .as_ref()
            .map(|c| c.device_id.clone())
            .unwrap_or_else(|| load_or_create_device_id(&dir));
        let mut payload = serde_json::Map::new();
        payload.insert("deviceId".into(), serde_json::Value::String(device_id));
        payload.insert(
            "appVersion".into(),
            serde_json::Value::String(env!("CARGO_PKG_VERSION").to_string()),
        );
        if let Some(ref c) = cached {
            payload.insert(
                "licenseId".into(),
                serde_json::Value::String(c.license_id.clone()),
            );
            payload.insert(
                "leaseId".into(),
                serde_json::Value::String(c.lease_id.clone()),
            );
            if let Some(ref lt) = c.lease_token {
                payload.insert("leaseToken".into(), serde_json::Value::String(lt.clone()));
            }
        }
        if let Some(ref tok) = license_token {
            payload.insert("licenseToken".into(), serde_json::Value::String(tok.clone()));
        }
        let body = serde_json::Value::Object(payload).to_string();
        let url = format!("{base_url}/api/v1/seats/heartbeat");
        let (status, raw_text) = read_bounded_ureq_response(
            license_http_agent()
                .post(&url)
                .set("Content-Type", "application/json")
                .send_string(&body),
            256 * 1024,
            "企业浮动席位心跳服务",
        )?;
        let val: serde_json::Value = serde_json::from_str(&raw_text)
            .map_err(|e| format!("解析席位心跳响应失败 / Failed to parse heartbeat response: {e}"))?;
        if status != 200 || !val.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
            if matches!(status, 403 | 404 | 409) {
                let _ = clear_seat_lease(&dir);
            }
            return Err(extract_api_error_message(
                &val,
                status,
                "浮动席位续租失败 / Seat heartbeat failed",
            ));
        }
        let lease_token = val
            .get("leaseToken")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "服务器未返回续签的席位租约令牌 / Missing renewed leaseToken".to_string())?;
        let verified =
            verify_seat_lease_token(lease_token, None, now_epoch_ms()).map_err(map_err)?;
        save_seat_lease(&dir, &verified).map_err(map_err)?;
        Ok(verified)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn release_floating_seat_cmd(
    state: State<'_, AppState>,
    server_url: Option<String>,
) -> Result<bool, String> {
    if cfg!(feature = "mac-app-store") {
        return Ok(false);
    }
    if state.policy.disable_update_checks {
        return Err(
            "企业 IT 策略已启用纯离线模式，无法在线释放浮动席位 / Floating seat release is disabled by enterprise offline policy"
                .into(),
        );
    }
    let base_url = resolve_license_server_base(&state.policy, server_url.as_deref())?;
    let dir = state.workspace_dir.clone();

    let released = tokio::task::spawn_blocking(move || -> Result<bool, String> {
        let cached = load_seat_lease(&dir);
        let license_token = read_active_license_token(&dir);
        if cached.is_none() && license_token.is_none() {
            let _ = clear_seat_lease(&dir);
            return Ok(false);
        }
        let device_id = cached
            .as_ref()
            .map(|c| c.device_id.clone())
            .unwrap_or_else(|| load_or_create_device_id(&dir));
        let mut payload = serde_json::Map::new();
        payload.insert("deviceId".into(), serde_json::Value::String(device_id));
        if let Some(ref c) = cached {
            payload.insert(
                "licenseId".into(),
                serde_json::Value::String(c.license_id.clone()),
            );
            if let Some(ref lt) = c.lease_token {
                payload.insert("leaseToken".into(), serde_json::Value::String(lt.clone()));
            }
        }
        if let Some(ref tok) = license_token {
            payload.insert("licenseToken".into(), serde_json::Value::String(tok.clone()));
        }
        let body = serde_json::Value::Object(payload).to_string();
        let url = format!("{base_url}/api/v1/seats/release");
        let (status, raw_text) = read_bounded_ureq_response(
            license_http_agent()
                .post(&url)
                .set("Content-Type", "application/json")
                .send_string(&body),
            256 * 1024,
            "企业浮动席位释放服务",
        )?;
        let val: serde_json::Value = serde_json::from_str(&raw_text)
            .map_err(|e| format!("解析席位释放响应失败 / Failed to parse release response: {e}"))?;
        if status != 200 || !val.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
            return Err(extract_api_error_message(
                &val,
                status,
                "浮动席位释放失败 / Seat release failed",
            ));
        }
        clear_seat_lease(&dir).map_err(map_err)?;
        Ok(val.get("released").and_then(|v| v.as_bool()).unwrap_or(true))
    })
    .await
    .map_err(map_err)??;

    state.record_audit(
        "seat_release",
        "ok",
        vec![],
        format!("released={released}"),
    );
    Ok(released)
}

#[tauri::command]
pub async fn get_seat_lease_status_cmd(
    state: State<'_, AppState>,
) -> Result<Option<SeatLeaseState>, String> {
    let dir = state.workspace_dir.clone();
    tokio::task::spawn_blocking(move || load_seat_lease(&dir))
        .await
        .map_err(map_err)
}

#[tauri::command]
pub async fn sync_signed_crl_cmd(
    state: State<'_, AppState>,
    server_url: Option<String>,
) -> Result<SignedCrlPayload, String> {
    if cfg!(feature = "mac-app-store") {
        return Err(
            "Mac App Store 版本不适用外部吊销列表同步 / External CRL sync is not used in the Mac App Store edition"
                .into(),
        );
    }
    if state.policy.disable_update_checks {
        return Err(
            "企业 IT 策略已启用纯离线模式，禁止联网同步吊销列表 / Signed CRL sync is disabled by enterprise offline policy"
                .into(),
        );
    }
    let base_url = resolve_license_server_base(&state.policy, server_url.as_deref())?;
    let dir = state.workspace_dir.clone();

    let crl = tokio::task::spawn_blocking(move || -> Result<SignedCrlPayload, String> {
        let url = format!("{base_url}/api/v1/license/crl");
        let (status, raw_text) = read_bounded_ureq_response(
            license_http_agent()
                .get(&url)
                .set("Accept", "application/json")
                .call(),
            4 * 1024 * 1024,
            "授权吊销列表服务",
        )?;
        if status != 200 {
            let val: serde_json::Value =
                serde_json::from_str(&raw_text).unwrap_or(serde_json::Value::Null);
            return Err(extract_api_error_message(
                &val,
                status,
                "同步授权吊销列表失败 / Failed to fetch signed CRL",
            ));
        }
        let _ = verify_signed_crl(&raw_text, None).map_err(map_err)?;
        save_cached_crl(&dir, &raw_text, None).map_err(map_err)
    })
    .await
    .map_err(map_err)??;

    state.record_audit(
        "crl_sync",
        "ok",
        vec![],
        format!(
            "version={}, revoked_count={}",
            crl.version,
            crl.revoked_license_ids.len()
        ),
    );
    Ok(crl)
}

// ============================================================================
// Mac App Store StoreKit 2 Commands
// ============================================================================

#[tauri::command]
pub async fn storekit_query_products_cmd() -> Result<Vec<StoreKitProduct>, String> {
    tokio::task::spawn_blocking(crate::storekit_macos::query_storekit_products)
        .await
        .map_err(map_err)
}

#[tauri::command]
pub async fn storekit_purchase_product_cmd(
    state: State<'_, AppState>,
    product_id: String,
) -> Result<StoreKitPurchaseResult, String> {
    let pid_audit = product_id.clone();
    let res = tokio::task::spawn_blocking(move || {
        crate::storekit_macos::purchase_storekit_product(&product_id)
    })
    .await
    .map_err(map_err)?;
    state.record_audit(
        "storekit_purchase",
        if res.ok { "ok" } else { "failed" },
        vec![pid_audit],
        format!("status={}", res.status),
    );
    Ok(res)
}

#[tauri::command]
pub async fn storekit_restore_purchases_cmd(
    state: State<'_, AppState>,
) -> Result<StoreKitEntitlementStatus, String> {
    let status = tokio::task::spawn_blocking(|| {
        let restore_res = crate::storekit_macos::restore_storekit_purchases();
        let mut ent = crate::storekit_macos::get_storekit_entitlement_status();
        if restore_res.ok && !ent.entitled && restore_res.status == "restored" {
            ent.entitled = true;
            ent.status = "active".to_string();
            if !restore_res.product_id.is_empty() {
                ent.is_lifetime =
                    restore_res.product_id == crate::storekit_macos::PRO_LIFETIME_PRODUCT_ID;
                ent.active_product_id = Some(restore_res.product_id);
            }
            if restore_res.original_transaction_id.is_some() {
                ent.original_transaction_id = restore_res.original_transaction_id;
            }
            if restore_res.expires_at.is_some() {
                ent.expires_at = restore_res.expires_at;
            }
        } else if !restore_res.ok && ent.message.is_none() {
            ent.message = restore_res.error;
        }
        ent
    })
    .await
    .map_err(map_err)?;
    state.record_audit(
        "storekit_restore",
        if status.entitled { "ok" } else { "none" },
        vec![],
        format!("status={}, entitled={}", status.status, status.entitled),
    );
    Ok(status)
}

#[tauri::command]
pub async fn storekit_entitlement_status_cmd() -> Result<StoreKitEntitlementStatus, String> {
    tokio::task::spawn_blocking(crate::storekit_macos::get_storekit_entitlement_status)
        .await
        .map_err(map_err)
}

// ============================================================================
// One-Click IDE / VCS Integration Wizard
// ============================================================================

#[tauri::command]
pub async fn detect_ide_vcs_integrations_cmd() -> Result<IdeVcsIntegrationReport, String> {
    if cfg!(feature = "mac-app-store") {
        return Ok(IdeVcsIntegrationReport {
            platform: std::env::consts::OS.to_string(),
            executable_path: None,
            tools: Vec::new(),
        });
    }
    tokio::task::spawn_blocking(crate::ide_vcs_integration::detect_ide_vcs_integrations)
        .await
        .map_err(map_err)
}

#[tauri::command]
pub async fn configure_ide_vcs_tool_cmd(
    state: State<'_, AppState>,
    tool_id: String,
    enable: bool,
) -> Result<IdeVcsToolStatus, String> {
    if cfg!(feature = "mac-app-store") {
        return Err(
            "Mac App Store 沙盒版不支持写入外部 IDE / VCS 配置文件 / External IDE/VCS configuration is unavailable in the sandboxed Mac App Store edition"
                .into(),
        );
    }
    let tool_audit = tool_id.clone();
    let status = tokio::task::spawn_blocking(move || -> Result<IdeVcsToolStatus, String> {
        let exe_path = crate::shell_integration::current_app_exe_path().map_err(map_err)?;
        crate::ide_vcs_integration::configure_ide_vcs_tool(&tool_id, enable, &exe_path)
    })
    .await
    .map_err(map_err)??;
    state.record_audit(
        "ide_vcs_integration",
        "ok",
        vec![tool_audit],
        format!("enable={enable}, registered={}", status.registered),
    );
    Ok(status)
}

// ============================================================================
// ClearDiff v1.9.0 Commands: Bulk Archive Ops, Registry Compare, Cross-Dir Move,
// Linked Folder HTML Report, Table XLSX Export, Hex Find/Replace & Diff-Only Fold,
// and Cloud OAuth 2.0 PKCE Browser Login / Refresh
// ============================================================================

#[tauri::command]
pub async fn apply_archive_batch_ops_cmd(
    state: State<'_, AppState>,
    target_archive: String,
    ops: Vec<ZipBatchOp>,
    password: Option<String>,
) -> Result<ZipMutationReport, String> {
    if state.policy.disable_permanent_delete
        && ops.iter().any(|op| matches!(op, ZipBatchOp::Delete { .. }))
    {
        return Err(
            "企业 IT 策略已禁止永久删除操作，无法从压缩包内移除条目 / Permanent deletion is disabled by enterprise policy; cannot delete entries inside an archive"
                .into(),
        );
    }
    let create_bak = should_create_bak_on_save(&state);
    if let Ok(arch) = resolve_user_path(&target_archive) {
        state.watcher.mark_self_write(&arch);
    }
    let op_count = ops.len();
    let report = tokio::task::spawn_blocking(move || -> cleardiff_core::CoreResult<ZipMutationReport> {
        let arch = resolve_user_path(&target_archive)?;
        let mut sanitized: Vec<ZipBatchOp> = Vec::with_capacity(ops.len());
        for op in ops {
            match op {
                ZipBatchOp::WriteBytes { entry_rel, bytes } => {
                    let clean_rel = validate_zip_inner_path(&entry_rel)?;
                    if bytes.len() as u64 > MAX_ARCHIVE_ENTRY_BYTES {
                        return Err(cleardiff_core::CoreError::FileTooLarge(
                            "写入压缩包的条目体积超出上限 / Archive entry payload exceeds size limit"
                                .into(),
                        ));
                    }
                    sanitized.push(ZipBatchOp::WriteBytes {
                        entry_rel: clean_rel,
                        bytes,
                    });
                }
                ZipBatchOp::CopyFromLocal {
                    src_path,
                    entry_rel,
                } => {
                    let raw_src = src_path.to_string_lossy();
                    if is_remote_uri(&raw_src) || is_readonly_virtual_path(&raw_src) {
                        return Err(cleardiff_core::CoreError::InvalidInput(
                            "CopyFromLocal 仅接受本地文件路径 / CopyFromLocal accepts local file paths only"
                                .into(),
                        ));
                    }
                    let clean_src = resolve_user_path(&raw_src)?;
                    let clean_rel = validate_zip_inner_path(&entry_rel)?;
                    sanitized.push(ZipBatchOp::CopyFromLocal {
                        src_path: clean_src,
                        entry_rel: clean_rel,
                    });
                }
                ZipBatchOp::CopyFromArchive {
                    src_archive_path,
                    src_entry_rel,
                    src_password,
                    dst_entry_rel,
                } => {
                    let raw_src_arch = src_archive_path.to_string_lossy();
                    let clean_src_arch =
                        PathBuf::from(normalize_archive_virtual_input(&raw_src_arch)?);
                    let clean_src_rel = validate_zip_inner_path(&src_entry_rel)?;
                    let clean_dst_rel = validate_zip_inner_path(&dst_entry_rel)?;
                    sanitized.push(ZipBatchOp::CopyFromArchive {
                        src_archive_path: clean_src_arch,
                        src_entry_rel: clean_src_rel,
                        src_password,
                        dst_entry_rel: clean_dst_rel,
                    });
                }
                ZipBatchOp::Delete { entry_rel } => {
                    let clean_rel = validate_zip_inner_path(&entry_rel)?;
                    sanitized.push(ZipBatchOp::Delete {
                        entry_rel: clean_rel,
                    });
                }
                ZipBatchOp::Rename { old_rel, new_rel } => {
                    let clean_old = validate_zip_inner_path(&old_rel)?;
                    let clean_new = validate_zip_inner_path(&new_rel)?;
                    sanitized.push(ZipBatchOp::Rename {
                        old_rel: clean_old,
                        new_rel: clean_new,
                    });
                }
                ZipBatchOp::CreateDir { entry_rel } => {
                    let clean_rel = validate_zip_inner_path(&entry_rel)?;
                    sanitized.push(ZipBatchOp::CreateDir {
                        entry_rel: clean_rel,
                    });
                }
            }
        }
        let pw = password.as_deref().filter(|s| !s.is_empty());
        apply_archive_batch_ops_any(&arch, &sanitized, pw, create_bak)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.watcher.mark_self_write(Path::new(&report.archive_path));
    state.record_audit(
        "archive_batch_ops",
        "ok",
        vec![report.archive_path.clone()],
        format!(
            "ops={}, written={}, updated={}, added={}, deleted={}, renamed={}, bytes={}",
            op_count,
            report.entries_written,
            report.entries_updated,
            report.entries_added,
            report.entries_deleted,
            report.entries_renamed,
            report.archive_size_bytes
        ),
    );
    Ok(report)
}

#[tauri::command]
pub async fn compare_registry_sources_cmd(
    left_source: String,
    right_source: String,
    max_depth: Option<usize>,
) -> Result<RegCompareResult, String> {
    tokio::task::spawn_blocking(move || {
        let depth = max_depth.unwrap_or(4);
        compare_registry_sources(&left_source, &right_source, depth)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn apply_reg_edits_cmd(
    state: State<'_, AppState>,
    target: String,
    ops: Vec<RegEditOp>,
) -> Result<usize, String> {
    let create_bak = should_create_bak_on_save(&state);
    let is_live = is_live_registry_path(&target);
    let target_audit = target.clone();
    if !is_live {
        if is_remote_uri(&target) || is_readonly_virtual_path(&target) {
            return Err(
                "无法直接写入只读虚拟路径或远程 .reg 文件 / Cannot write edits to read-only virtual or remote .reg path"
                    .into(),
            );
        }
        if let Ok(p) = resolve_user_path(&target) {
            state.watcher.mark_self_write(&p);
        }
    }
    let applied = tokio::task::spawn_blocking(move || {
        if is_live {
            apply_reg_edits_to_live_key(&ops)
        } else {
            let resolved = resolve_user_path(&target)?;
            apply_reg_edits_to_file(&resolved, &ops, create_bak)
        }
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    if !is_live {
        if let Ok(p) = resolve_user_path(&target_audit) {
            state.watcher.mark_self_write(&p);
        }
    }
    state.record_audit(
        if is_live {
            "registry_edit_live"
        } else {
            "registry_edit_file"
        },
        "ok",
        vec![target_audit],
        format!("applied={applied}"),
    );
    Ok(applied)
}

#[tauri::command]
pub async fn list_live_registry_hives_cmd() -> Result<Vec<String>, String> {
    tokio::task::spawn_blocking(list_live_registry_hives)
        .await
        .map_err(map_err)
}

#[tauri::command]
pub async fn move_path_cmd(
    state: State<'_, AppState>,
    src: String,
    dst: String,
) -> Result<(), String> {
    if is_remote_uri(&src)
        || is_remote_uri(&dst)
        || is_readonly_virtual_path(&src)
        || is_readonly_virtual_path(&dst)
    {
        return Err(
            "跨目录移动仅支持本地磁盘路径 / Cross-directory move supports local filesystem paths only"
                .into(),
        );
    }
    let watcher = state.watcher.clone();
    let src_audit = src.clone();
    let dst_audit = dst.clone();
    tokio::task::spawn_blocking(move || {
        let s = resolve_user_path(&src)?;
        let d = resolve_user_path(&dst)?;
        watcher.mark_self_write(&s);
        if s.is_dir() {
            watcher.mark_self_write_dir(&s);
        }
        watcher.mark_self_write(&d);
        if d.is_dir() {
            watcher.mark_self_write_dir(&d);
        }
        let res = move_path(&s, &d);
        watcher.mark_self_write(&s);
        watcher.mark_self_write(&d);
        if d.is_dir() {
            watcher.mark_self_write_dir(&d);
        }
        res
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.record_audit(
        "move_path",
        "ok",
        vec![src_audit, dst_audit],
        "moved local path",
    );
    Ok(())
}

#[tauri::command]
pub async fn export_linked_folder_html_report_cmd(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    result: FolderCompareResult,
    locale: Option<String>,
    max_file_reports: Option<usize>,
) -> Result<Option<LinkedHtmlReportResult>, String> {
    let active_locale = locale
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            state
                .store
                .read()
                .map(|g| g.preferences.locale.clone())
                .unwrap_or_else(|_| "auto".to_string())
        });
    let default_name = format!(
        "cleardiff-folder-report-{}.html",
        chrono::Utc::now().format("%Y%m%d-%H%M%S")
    );
    let builder = app
        .dialog()
        .file()
        .set_title(brand_dialog_title(Some(
            "导出联动文件夹 HTML 报告 / Export Linked Folder HTML Report".into(),
        )))
        .set_file_name(default_name)
        .add_filter("HTML Report", &["html", "htm"]);
    let (tx, rx) = tokio::sync::oneshot::channel();
    builder.save_file(move |p| {
        let _ = tx.send(p.and_then(|fp| fp.into_path().ok()));
    });
    let Some(picked) = rx.await.map_err(map_err)? else {
        return Ok(None);
    };
    let picked_display = clean_display_path(&picked);
    let validated = validate_report_output_path(&picked_display).map_err(map_err)?;
    state.watcher.mark_self_write(&validated);
    let ws = state.workspace_dir.clone();
    let max_files = max_file_reports.unwrap_or(200);
    let report = tokio::task::spawn_blocking(move || {
        crate::macos_bookmarks::remember_path(&ws, &picked_display);
        export_linked_folder_html_report(&result, &validated, &active_locale, max_files)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.watcher.mark_self_write(Path::new(&report.index_html_path));
    state.record_audit(
        "export_linked_folder_html",
        "ok",
        vec![report.index_html_path.clone()],
        format!(
            "generated={}, skipped_binary_or_large={}, skipped_over_cap={}",
            report.generated_file_reports,
            report.skipped_binary_or_large,
            report.skipped_over_cap
        ),
    );
    Ok(Some(report))
}

#[tauri::command]
pub async fn export_table_as_xlsx_cmd(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    source_path: String,
    sheet_name: Option<String>,
    edits: Vec<TableStructuralEdit>,
) -> Result<Option<String>, String> {
    let stem = Path::new(&source_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("table");
    let default_name = format!("{stem}.xlsx");
    let builder = app
        .dialog()
        .file()
        .set_title(brand_dialog_title(Some(
            "另存为 Excel 工作簿 (.xlsx) / Save As Excel Workbook (.xlsx)".into(),
        )))
        .set_file_name(default_name)
        .add_filter("Excel Workbook", &["xlsx"]);
    let (tx, rx) = tokio::sync::oneshot::channel();
    builder.save_file(move |p| {
        let _ = tx.send(p.and_then(|fp| fp.into_path().ok()));
    });
    let Some(picked) = rx.await.map_err(map_err)? else {
        return Ok(None);
    };
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    let out_display = clean_display_path(&picked);
    let bookmark_display = out_display.clone();
    let picked_after = picked.clone();
    state.watcher.mark_self_write(&picked);
    let src_audit = source_path.clone();
    let rows_written = tokio::task::spawn_blocking(move || -> Result<usize, String> {
        crate::macos_bookmarks::remember_path(&dir, &bookmark_display);
        let materialized =
            materialize_side_path_to_temp(&source_path, &dir, portable, &policy, None, false)?;
        export_table_as_xlsx(materialized.as_path(), sheet_name.as_deref(), &edits, &picked)
            .map_err(map_err)
    })
    .await
    .map_err(map_err)??;
    state.watcher.mark_self_write(&picked_after);
    state.record_audit(
        "export_table_as_xlsx",
        "ok",
        vec![src_audit, out_display.clone()],
        format!("rows={rows_written}"),
    );
    Ok(Some(out_display))
}

#[tauri::command]
pub async fn find_and_replace_hex_cmd(
    state: State<'_, AppState>,
    path: String,
    find_pattern: String,
    replace_pattern: String,
    mode: HexSearchMode,
    replace_all: bool,
    max_replacements: Option<usize>,
) -> Result<HexReplaceReport, String> {
    if is_remote_uri(&path) || is_readonly_virtual_path(&path) {
        return Err(
            "无法直接查找替换只读虚拟路径或远程二进制文件 / Cannot find-and-replace in read-only virtual or remote binary"
                .into(),
        );
    }
    let create_bak = should_create_bak_on_save(&state);
    if let Ok(p) = resolve_user_path(&path) {
        state.watcher.mark_self_write(&p);
    }
    let p_after = path.clone();
    let report = tokio::task::spawn_blocking(move || {
        let p = resolve_user_path(&path)?;
        find_and_replace_hex(
            &p,
            &find_pattern,
            &replace_pattern,
            mode,
            replace_all,
            max_replacements.unwrap_or(10_000),
            create_bak,
        )
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    if let Ok(p) = resolve_user_path(&p_after) {
        state.watcher.mark_self_write(&p);
    }
    state.record_audit(
        "hex_find_replace",
        "ok",
        vec![p_after],
        format!(
            "replaced={}, old_size={}, new_size={}",
            report.replaced_count, report.old_size, report.new_size
        ),
    );
    Ok(report)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn read_hex_diff_only_page_cmd(
    state: State<'_, AppState>,
    left_path: String,
    right_path: String,
    bytes_per_row: Option<usize>,
    context_rows: Option<usize>,
    page_index: usize,
    max_rows_per_page: Option<usize>,
    archive_password: Option<String>,
) -> Result<HexDiffOnlyPage, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    tokio::task::spawn_blocking(move || -> Result<HexDiffOnlyPage, String> {
        let l = materialize_side_path_to_temp(
            &left_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            true,
        )?;
        let r = materialize_side_path_to_temp(
            &right_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            true,
        )?;
        read_hex_diff_only_page(
            l.as_path(),
            r.as_path(),
            bytes_per_row.unwrap_or(16),
            context_rows.unwrap_or(2),
            page_index,
            max_rows_per_page.unwrap_or(256),
        )
        .map_err(map_err)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn start_cloud_oauth_login_cmd(
    state: State<'_, AppState>,
    req: CloudOAuthStartRequest,
) -> Result<CloudOAuthTokenSet, String> {
    if state.policy.disable_cloud_drives {
        return Err(format!(
            "企业 IT 策略已禁用云盘连接 ({}) / Cloud storage connectors ({}) are disabled by enterprise policy",
            req.provider.label(),
            req.provider.label(),
        ));
    }
    let provider_label = req.provider.label().to_string();
    let tokens = tokio::task::spawn_blocking(move || {
        start_cloud_oauth_loopback_flow(req, |authorize_url| {
            let validated = validate_oauth_authorize_url(authorize_url)?;
            open_url_in_system_browser(&validated)
        })
    })
    .await
    .map_err(map_err)??;
    state.record_audit(
        "cloud_oauth_login",
        "ok",
        vec![provider_label],
        "completed OAuth PKCE loopback login",
    );
    Ok(tokens)
}

#[tauri::command]
pub async fn refresh_cloud_oauth_token_cmd(
    state: State<'_, AppState>,
    provider: RemoteProtocol,
    client_id: String,
    client_secret: Option<String>,
    refresh_token: String,
    token_endpoint_override: Option<String>,
) -> Result<CloudOAuthTokenSet, String> {
    if state.policy.disable_cloud_drives {
        return Err(format!(
            "企业 IT 策略已禁用云盘连接 ({}) / Cloud storage connectors ({}) are disabled by enterprise policy",
            provider.label(),
            provider.label(),
        ));
    }
    tokio::task::spawn_blocking(move || {
        refresh_cloud_oauth_token(
            provider,
            &client_id,
            client_secret.as_deref(),
            &refresh_token,
            token_endpoint_override.as_deref(),
        )
    })
    .await
    .map_err(map_err)?
}

// ============================================================================
// ClearDiff v1.11.0 Commands: Redline Report, Line Dedupe, Folder Insights &
// Structure Copy, Sync Plan HTML, Batch Script Runner, 3-Way Table Merge &
// Export, Image Diff HTML, Hex Checksums / Entropy / Strings Extraction
// ============================================================================

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn export_document_redline_html_cmd(
    state: State<'_, AppState>,
    left_title: String,
    right_title: String,
    left_text: String,
    right_text: String,
    options: Option<TextDiffOptions>,
    locale: Option<String>,
) -> Result<String, String> {
    let active_locale = locale
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            state
                .store
                .read()
                .map(|g| g.preferences.locale.clone())
                .unwrap_or_else(|_| "auto".to_string())
        });
    tokio::task::spawn_blocking(move || {
        let opts = options.unwrap_or_default();
        let diff = diff_texts(&left_text, &right_text, &opts);
        export_document_redline_html_localized(&left_title, &right_title, &diff, &active_locale)
    })
    .await
    .map_err(map_err)
}

#[tauri::command]
pub async fn dedupe_text_lines_cmd(
    text: String,
    case_insensitive: bool,
    preserve_order: bool,
) -> Result<String, String> {
    tokio::task::spawn_blocking(move || dedupe_lines(&text, case_insensitive, preserve_order))
        .await
        .map_err(map_err)
}

#[tauri::command]
pub async fn analyze_folder_insights_cmd(
    left_root: String,
    right_root: String,
    max_files: Option<usize>,
) -> Result<FolderInsightsReport, String> {
    if is_remote_uri(&left_root) || is_remote_uri(&right_root) {
        return Err(
            "文件夹存储洞察与重复分析仅支持本地目录 / Folder insights analysis supports local directories only"
                .into(),
        );
    }
    tokio::task::spawn_blocking(move || {
        analyze_folder_insights(&left_root, &right_root, max_files.unwrap_or(0))
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn copy_folder_structure_cmd(
    state: State<'_, AppState>,
    src_root: String,
    dst_root: String,
    max_depth: Option<usize>,
) -> Result<CopyStructureReport, String> {
    if is_remote_uri(&src_root) || is_remote_uri(&dst_root) {
        return Err(
            "仅复制目录结构不支持远程路径 / Copy folder structure only supports local directories"
                .into(),
        );
    }
    if let Ok(d) = resolve_user_path(&dst_root) {
        state.watcher.mark_self_write_dir(&d);
    }
    let src_audit = src_root.clone();
    let dst_audit = dst_root.clone();
    let report = tokio::task::spawn_blocking(move || {
        copy_folder_structure_only(&src_root, &dst_root, max_depth)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    if let Ok(d) = resolve_user_path(&dst_audit) {
        state.watcher.mark_self_write_dir(&d);
    }
    state.record_audit(
        "copy_folder_structure",
        "ok",
        vec![src_audit, dst_audit],
        format!(
            "created={}, existing={}, skipped_symlinks={}",
            report.created_dirs, report.existing_dirs, report.skipped_symlinks
        ),
    );
    Ok(report)
}

#[tauri::command]
pub async fn export_sync_plan_html_cmd(
    state: State<'_, AppState>,
    plan: SyncPlan,
    report: Option<SyncExecutionReport>,
    locale: Option<String>,
) -> Result<String, String> {
    let active_locale = locale
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            state
                .store
                .read()
                .map(|g| g.preferences.locale.clone())
                .unwrap_or_else(|_| "auto".to_string())
        });
    tokio::task::spawn_blocking(move || {
        export_sync_plan_html_localized(&plan, report.as_ref(), &active_locale)
    })
    .await
    .map_err(map_err)
}

#[tauri::command]
pub async fn run_batch_script_cmd(
    state: State<'_, AppState>,
    script_text: String,
    args: Vec<String>,
    dry_run: bool,
) -> Result<BatchScriptRunResult, String> {
    let res = tokio::task::spawn_blocking(move || {
        execute_batch_script_text(&script_text, &args, dry_run)
    })
    .await
    .map_err(map_err)?;
    state.record_audit(
        "run_batch_script",
        if res.ok { "ok" } else { "error" },
        Vec::new(),
        format!(
            "steps={}, exit_code={}, dry_run={}, errors={}",
            res.executed_steps,
            res.exit_code,
            dry_run,
            res.errors.len()
        ),
    );
    Ok(res)
}

#[tauri::command]
pub async fn merge_tables_three_way_cmd(
    state: State<'_, AppState>,
    base_path: String,
    left_path: String,
    right_path: String,
    options: Option<TableCompareOptions>,
    archive_password: Option<String>,
) -> Result<TableMergeResult, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    tokio::task::spawn_blocking(move || -> Result<TableMergeResult, String> {
        let b = materialize_side_path_to_temp(
            &base_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            false,
        )?;
        let l = materialize_side_path_to_temp(
            &left_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            false,
        )?;
        let r = materialize_side_path_to_temp(
            &right_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            false,
        )?;
        let opts = options.unwrap_or_default();
        merge_tables_three_way(
            &clean_display_path(b.as_path()),
            &clean_display_path(l.as_path()),
            &clean_display_path(r.as_path()),
            &opts,
        )
        .map_err(map_err)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn export_merged_table_cmd(
    state: State<'_, AppState>,
    output_path: String,
    headers: Vec<String>,
    rows: Vec<Vec<String>>,
    sheet_name: Option<String>,
) -> Result<usize, String> {
    if is_remote_uri(&output_path) || is_readonly_virtual_path(&output_path) {
        return Err(
            "无法将合并表格写入只读虚拟路径或远程路径 / Cannot write merged table to read-only virtual or remote path"
                .into(),
        );
    }
    if let Ok(p) = resolve_user_path(&output_path) {
        state.watcher.mark_self_write(&p);
    }
    let out_audit = output_path.clone();
    let written = tokio::task::spawn_blocking(move || {
        let resolved = resolve_user_path(&output_path)?;
        export_merged_table_file(
            &clean_display_path(&resolved),
            &headers,
            &rows,
            sheet_name.as_deref(),
        )
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    if let Ok(p) = resolve_user_path(&out_audit) {
        state.watcher.mark_self_write(&p);
    }
    state.record_audit(
        "export_merged_table",
        "ok",
        vec![out_audit],
        format!("rows={written}"),
    );
    Ok(written)
}

#[tauri::command]
pub async fn export_image_diff_html_cmd(
    state: State<'_, AppState>,
    result: ImageCompareResult,
    metadata: Option<ImageMetadataCompareResult>,
    locale: Option<String>,
) -> Result<String, String> {
    let active_locale = locale
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            state
                .store
                .read()
                .map(|g| g.preferences.locale.clone())
                .unwrap_or_else(|_| "auto".to_string())
        });
    tokio::task::spawn_blocking(move || {
        export_image_diff_html_localized(&result, metadata.as_ref(), &active_locale)
    })
    .await
    .map_err(map_err)
}

#[tauri::command]
pub async fn compute_hex_checksums_cmd(
    state: State<'_, AppState>,
    path: String,
    start_offset: u64,
    length: Option<u64>,
    archive_password: Option<String>,
) -> Result<HexChecksumReport, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    tokio::task::spawn_blocking(move || -> Result<HexChecksumReport, String> {
        let m = materialize_side_path_to_temp(
            &path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            true,
        )?;
        let mut rep =
            compute_hex_checksums(&clean_display_path(m.as_path()), start_offset, length)
                .map_err(map_err)?;
        if is_virtual_or_remote_path(&path) {
            rep.path = path;
        }
        Ok(rep)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn compute_hex_entropy_cmd(
    state: State<'_, AppState>,
    left_path: String,
    right_path: String,
    num_bins: Option<usize>,
    archive_password: Option<String>,
) -> Result<HexEntropyProfile, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    tokio::task::spawn_blocking(move || -> Result<HexEntropyProfile, String> {
        let l = materialize_side_path_to_temp(
            &left_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            true,
        )?;
        let r = materialize_side_path_to_temp(
            &right_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            true,
        )?;
        compute_hex_entropy_profile(
            &clean_display_path(l.as_path()),
            &clean_display_path(r.as_path()),
            num_bins.unwrap_or(0),
        )
        .map_err(map_err)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn extract_hex_strings_cmd(
    state: State<'_, AppState>,
    left_path: String,
    right_path: String,
    min_len: Option<usize>,
    include_utf16le: Option<bool>,
    max_items: Option<usize>,
    archive_password: Option<String>,
) -> Result<HexStringsCompareResult, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    tokio::task::spawn_blocking(move || -> Result<HexStringsCompareResult, String> {
        let l = materialize_side_path_to_temp(
            &left_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            true,
        )?;
        let r = materialize_side_path_to_temp(
            &right_path,
            &dir,
            portable,
            &policy,
            archive_password.as_deref(),
            true,
        )?;
        extract_and_compare_strings(
            &clean_display_path(l.as_path()),
            &clean_display_path(r.as_path()),
            min_len.unwrap_or(4),
            include_utf16le.unwrap_or(true),
            max_items.unwrap_or(0),
        )
        .map_err(map_err)
    })
    .await
    .map_err(map_err)?
}

// ============================================================================
// ClearDiff v1.12.0 Commands: DOCX Redline, Review Comments HTML, Office Visual
// Page Diff, Large-Text Replace & 3-Way Window, Real-Time Auto-Sync Watch,
// Checksum Manifests, Win11 Sparse Context Menu, SQLite Schema DDL Diff, Table
// Filter/Group-By, 3-Way Image Composite, Audio Waveform Diff, 3-Way Hex &
// IPS/BPS Binary Patch & Custom Struct Template & Disassembler, Git Advanced /
// PR Diff URL, SVN Workbench, and Detached Tear-Off Session Windows
// ============================================================================

/// Converts a computed `TextDiffResult` (aligned rows + inline spans) into ordered
/// `DocxRedlineParagraph`s suitable for native WordprocessingML tracked-changes export.
pub(crate) fn diff_result_to_docx_redline_paragraphs(
    diff: &TextDiffResult,
) -> Vec<DocxRedlineParagraph> {
    let mut paragraphs = Vec::with_capacity(diff.rows.len());
    for row in &diff.rows {
        match row.kind {
            DiffRowKind::Equal | DiffRowKind::Unimportant => {
                let text = row
                    .right_text
                    .clone()
                    .or_else(|| row.left_text.clone())
                    .unwrap_or_default();
                paragraphs.push(DocxRedlineParagraph {
                    line_no: row.right_line_no.or(row.left_line_no),
                    runs: vec![DocxRedlineRun {
                        kind: "equal".to_string(),
                        text,
                    }],
                });
            }
            DiffRowKind::LeftOnly => {
                paragraphs.push(DocxRedlineParagraph {
                    line_no: row.left_line_no,
                    runs: vec![DocxRedlineRun {
                        kind: "delete".to_string(),
                        text: row.left_text.clone().unwrap_or_default(),
                    }],
                });
            }
            DiffRowKind::RightOnly => {
                paragraphs.push(DocxRedlineParagraph {
                    line_no: row.right_line_no,
                    runs: vec![DocxRedlineRun {
                        kind: "insert".to_string(),
                        text: row.right_text.clone().unwrap_or_default(),
                    }],
                });
            }
            DiffRowKind::Changed => {
                let mut runs = Vec::new();
                if let (Some(l_spans), Some(r_spans)) =
                    (row.left_spans.as_deref(), row.right_spans.as_deref())
                {
                    let mut li = 0usize;
                    let mut ri = 0usize;
                    while li < l_spans.len() || ri < r_spans.len() {
                        while li < l_spans.len() && l_spans[li].changed {
                            if !l_spans[li].text.is_empty() {
                                runs.push(DocxRedlineRun {
                                    kind: "delete".to_string(),
                                    text: l_spans[li].text.clone(),
                                });
                            }
                            li += 1;
                        }
                        while ri < r_spans.len() && r_spans[ri].changed {
                            if !r_spans[ri].text.is_empty() {
                                runs.push(DocxRedlineRun {
                                    kind: "insert".to_string(),
                                    text: r_spans[ri].text.clone(),
                                });
                            }
                            ri += 1;
                        }
                        if li < l_spans.len()
                            && ri < r_spans.len()
                            && !l_spans[li].changed
                            && !r_spans[ri].changed
                        {
                            if !r_spans[ri].text.is_empty() {
                                runs.push(DocxRedlineRun {
                                    kind: "equal".to_string(),
                                    text: r_spans[ri].text.clone(),
                                });
                            }
                            li += 1;
                            ri += 1;
                        } else if li < l_spans.len() {
                            if !l_spans[li].text.is_empty() {
                                runs.push(DocxRedlineRun {
                                    kind: if l_spans[li].changed {
                                        "delete"
                                    } else {
                                        "equal"
                                    }
                                    .to_string(),
                                    text: l_spans[li].text.clone(),
                                });
                            }
                            li += 1;
                        } else if ri < r_spans.len() {
                            if !r_spans[ri].text.is_empty() {
                                runs.push(DocxRedlineRun {
                                    kind: if r_spans[ri].changed {
                                        "insert"
                                    } else {
                                        "equal"
                                    }
                                    .to_string(),
                                    text: r_spans[ri].text.clone(),
                                });
                            }
                            ri += 1;
                        }
                    }
                } else {
                    if let Some(ref lt) = row.left_text {
                        if !lt.is_empty() {
                            runs.push(DocxRedlineRun {
                                kind: "delete".to_string(),
                                text: lt.clone(),
                            });
                        }
                    }
                    if let Some(ref rt) = row.right_text {
                        if !rt.is_empty() {
                            runs.push(DocxRedlineRun {
                                kind: "insert".to_string(),
                                text: rt.clone(),
                            });
                        }
                    }
                }
                if runs.is_empty() {
                    runs.push(DocxRedlineRun {
                        kind: "equal".to_string(),
                        text: String::new(),
                    });
                }
                paragraphs.push(DocxRedlineParagraph {
                    line_no: row.right_line_no.or(row.left_line_no),
                    runs,
                });
            }
        }
    }
    paragraphs
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn export_docx_redline_cmd(
    state: State<'_, AppState>,
    output_path: String,
    title: String,
    author: String,
    left_text: String,
    right_text: String,
    options: Option<TextDiffOptions>,
    comments: Option<Vec<DiffReviewComment>>,
) -> Result<usize, String> {
    if is_remote_uri(&output_path) || is_readonly_virtual_path(&output_path) {
        return Err(
            "无法将修订文档写入只读虚拟路径或远程路径 / Cannot write DOCX redline to read-only virtual or remote path"
                .into(),
        );
    }
    if let Ok(p) = resolve_user_path(&output_path) {
        state.watcher.mark_self_write(&p);
    }
    let out_audit = output_path.clone();
    let review_comments = comments.unwrap_or_default();
    let comment_count = review_comments.len();
    let written = tokio::task::spawn_blocking(move || {
        let resolved = resolve_user_path(&output_path)?;
        let mut opts = options.unwrap_or_default();
        opts.compute_inline = true;
        let diff = diff_texts(&left_text, &right_text, &opts);
        let paragraphs = diff_result_to_docx_redline_paragraphs(&diff);
        export_docx_redline_file(
            &clean_display_path(&resolved),
            &title,
            &author,
            &paragraphs,
            &review_comments,
        )
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    if let Ok(p) = resolve_user_path(&out_audit) {
        state.watcher.mark_self_write(&p);
    }
    state.record_audit(
        "export_docx_redline",
        "ok",
        vec![out_audit],
        format!("bytes={written}, comments={comment_count}"),
    );
    Ok(written)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn export_text_diff_html_with_comments_cmd(
    state: State<'_, AppState>,
    left_title: String,
    right_title: String,
    left_text: String,
    right_text: String,
    options: Option<TextDiffOptions>,
    comments: Option<Vec<ReportReviewComment>>,
    locale: Option<String>,
) -> Result<String, String> {
    let active_locale = locale
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            state
                .store
                .read()
                .map(|g| g.preferences.locale.clone())
                .unwrap_or_else(|_| "auto".to_string())
        });
    let review_comments = comments.unwrap_or_default();
    tokio::task::spawn_blocking(move || {
        let opts = options.unwrap_or_default();
        let diff = diff_texts(&left_text, &right_text, &opts);
        export_text_diff_html_with_comments(
            &left_title,
            &right_title,
            &diff,
            &review_comments,
            &active_locale,
        )
    })
    .await
    .map_err(map_err)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn export_document_redline_html_with_comments_cmd(
    state: State<'_, AppState>,
    left_title: String,
    right_title: String,
    left_text: String,
    right_text: String,
    options: Option<TextDiffOptions>,
    comments: Option<Vec<ReportReviewComment>>,
    locale: Option<String>,
) -> Result<String, String> {
    let active_locale = locale
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            state
                .store
                .read()
                .map(|g| g.preferences.locale.clone())
                .unwrap_or_else(|_| "auto".to_string())
        });
    let review_comments = comments.unwrap_or_default();
    tokio::task::spawn_blocking(move || {
        let opts = options.unwrap_or_default();
        let diff = diff_texts(&left_text, &right_text, &opts);
        export_document_redline_html_with_comments(
            &left_title,
            &right_title,
            &diff,
            &review_comments,
            &active_locale,
        )
    })
    .await
    .map_err(map_err)
}

#[tauri::command]
pub async fn compare_office_pages_visual_cmd(
    state: State<'_, AppState>,
    left_path: String,
    right_path: String,
    page_index: usize,
) -> Result<OfficeVisualPageCompare, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    tokio::task::spawn_blocking(move || -> Result<OfficeVisualPageCompare, String> {
        let l = materialize_side_path_to_temp(&left_path, &dir, portable, &policy, None, false)?;
        let r = materialize_side_path_to_temp(&right_path, &dir, portable, &policy, None, false)?;
        compare_office_pages_visual(
            &clean_display_path(l.as_path()),
            &clean_display_path(r.as_path()),
            page_index,
        )
        .map_err(map_err)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn replace_in_large_text_cmd(
    state: State<'_, AppState>,
    path: String,
    query: String,
    replacement: String,
    case_sensitive: bool,
    is_regex: bool,
    max_replacements: Option<usize>,
    create_bak: Option<bool>,
) -> Result<LargeTextReplaceReport, String> {
    if is_readonly_virtual_path(&path) || is_remote_uri(&path) {
        return Err(
            "无法直接流式替换只读虚拟路径或远程大文件 / Cannot stream-replace read-only virtual or remote file"
                .into(),
        );
    }
    let do_bak = create_bak.unwrap_or_else(|| should_create_bak_on_save(&state));
    if let Ok(p) = resolve_user_path(&path) {
        state.watcher.mark_self_write(&p);
    }
    let report = tokio::task::spawn_blocking(move || {
        replace_in_large_text_file(
            &path,
            &query,
            &replacement,
            case_sensitive,
            is_regex,
            max_replacements.unwrap_or(0),
            do_bak,
        )
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.watcher.mark_self_write(Path::new(&report.path));
    state.record_audit(
        "large_text_replace",
        "ok",
        vec![report.path.clone()],
        format!(
            "replacements={}, lines_modified={}, lines_scanned={}, truncated={}",
            report.replacements_made,
            report.lines_modified,
            report.lines_scanned,
            report.truncated
        ),
    );
    Ok(report)
}

#[tauri::command]
pub async fn read_large_text_three_way_window_cmd(
    base_path: String,
    left_path: String,
    right_path: String,
    window_index: usize,
    window_lines: Option<usize>,
) -> Result<LargeTextThreeWayWindow, String> {
    tokio::task::spawn_blocking(move || {
        read_large_text_three_way_window(
            &base_path,
            &left_path,
            &right_path,
            window_index,
            window_lines.unwrap_or(DEFAULT_CHUNK_LINES),
        )
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

pub const REALTIME_SYNC_EVENT: &str = "cleardiff://realtime-sync-event";
const MAX_REALTIME_SYNC_WATCHERS: usize = 16;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RealtimeSyncEventPayload {
    pub watch_id: String,
    pub left_root: String,
    pub right_root: String,
    pub status: String,
    pub copied_files: usize,
    pub deleted_items: usize,
    pub skipped_items: usize,
    pub bytes_transferred: u64,
    pub conflict_count: usize,
    pub errors: Vec<String>,
    pub timestamp_ms: u64,
}

fn should_ignore_realtime_sync_path(path: &Path) -> bool {
    if crate::watcher::should_ignore_path(path) {
        return true;
    }
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".cdsyncdb") || lower.starts_with(".cleardiff-tmp-") {
            return true;
        }
    }
    false
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn start_realtime_sync_watch_cmd(
    watch_id: String,
    left_root: String,
    right_root: String,
    preset: SyncPreset,
    debounce_ms: Option<u64>,
    sync_options: Option<SyncOptions>,
    use_stateful_db: Option<bool>,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<bool, String> {
    use notify::{Event, EventKind, RecursiveMode, Watcher};
    use std::sync::mpsc::{self, RecvTimeoutError};
    use std::time::{Duration, Instant};
    use tauri::Emitter as _;

    let clean_id = watch_id.trim().to_string();
    if clean_id.is_empty() || clean_id.len() > 128 {
        return Err("无效的实时同步监听标识 / Invalid realtime sync watchId".into());
    }
    if is_remote_uri(&left_root) || is_remote_uri(&right_root) {
        return Err(
            "实时监控自动同步仅支持本地文件夹 / Real-time auto-sync watch supports local folders only"
                .into(),
        );
    }

    let pref_perm = state
        .store
        .read()
        .map(|g| g.preferences.permanent_delete)
        .unwrap_or(false);
    let mut effective_sync_opts = sync_options.unwrap_or_default();
    effective_sync_opts.permanent_delete =
        !state.policy.disable_permanent_delete && effective_sync_opts.permanent_delete && pref_perm;
    effective_sync_opts.backup_dir = effective_sync_opts
        .backup_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let debounce = Duration::from_millis(debounce_ms.unwrap_or(1500).clamp(300, 60_000));
    let max_coalesce = debounce.saturating_mul(3).min(Duration::from_secs(60));
    let stateful = use_stateful_db == Some(true) && preset == SyncPreset::TwoWayUpdate;
    let state_dir = state.workspace_dir.join("sync-state");
    let watchers = Arc::clone(&state.realtime_watchers);
    let tab_watcher = state.watcher.clone();

    let (left_disp, right_disp) = tokio::task::spawn_blocking(move || -> Result<(String, String), String> {
        let left_path = resolve_user_path(&left_root).map_err(map_err)?;
        let right_path = resolve_user_path(&right_root).map_err(map_err)?;
        if !left_path.is_dir() || !right_path.is_dir() {
            return Err(
                "实时同步需要两个已存在的本地文件夹 / Real-time sync requires two existing local directories"
                    .into(),
            );
        }
        let left_disp = clean_display_path(&left_path);
        let right_disp = clean_display_path(&right_path);

        // Stop existing watch under the same id before registering a replacement.
        {
            let mut map = watchers
                .lock()
                .map_err(|_| "实时同步状态锁异常 / Realtime watch state lock unavailable".to_string())?;
            if let Some(prev) = map.remove(&clean_id) {
                prev.stop();
            }
            if map.len() >= MAX_REALTIME_SYNC_WATCHERS {
                return Err(format!(
                    "实时同步监听任务数量已达上限 ({MAX_REALTIME_SYNC_WATCHERS}) / Maximum realtime sync watchers reached"
                ));
            }
        }

        let stop_flag = Arc::new(AtomicBool::new(false));
        let suppress_until = Arc::new(Mutex::new(Instant::now()));
        let (tx, rx) = mpsc::channel::<()>();

        let cb_stop = Arc::clone(&stop_flag);
        let cb_suppress = Arc::clone(&suppress_until);
        let mut fs_watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            if cb_stop.load(Ordering::Relaxed) {
                return;
            }
            let Ok(event) = res else {
                return;
            };
            if !matches!(
                event.kind,
                EventKind::Modify(_) | EventKind::Create(_) | EventKind::Remove(_) | EventKind::Any
            ) {
                return;
            }
            if let Ok(until) = cb_suppress.lock() {
                if Instant::now() < *until {
                    return;
                }
            }
            if event
                .paths
                .iter()
                .any(|p| !should_ignore_realtime_sync_path(p))
            {
                let _ = tx.send(());
            }
        })
        .map_err(|e| format!("无法初始化实时同步监听器 / Failed to create realtime watcher: {e}"))?;

        fs_watcher
            .watch(&left_path, RecursiveMode::Recursive)
            .map_err(|e| format!("无法监听左侧目录 / Failed watching left folder: {e}"))?;
        fs_watcher
            .watch(&right_path, RecursiveMode::Recursive)
            .map_err(|e| format!("无法监听右侧目录 / Failed watching right folder: {e}"))?;

        let worker_stop = Arc::clone(&stop_flag);
        let worker_suppress = Arc::clone(&suppress_until);
        let worker_id = clean_id.clone();
        let worker_left = left_path.clone();
        let worker_right = right_path.clone();
        let worker_left_disp = left_disp.clone();
        let worker_right_disp = right_disp.clone();
        let worker_app = app.clone();

        std::thread::Builder::new()
            .name(format!(
                "cleardiff-rt-sync-{}",
                worker_id.chars().take(16).collect::<String>()
            ))
            .spawn(move || {
                let cmp_opts = FolderCompareOptions::default();
                while rx.recv().is_ok() {
                    if worker_stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let burst_start = Instant::now();
                    loop {
                        if worker_stop.load(Ordering::Relaxed) {
                            return;
                        }
                        match rx.recv_timeout(debounce) {
                            Ok(()) => {
                                if burst_start.elapsed() >= max_coalesce {
                                    break;
                                }
                            }
                            Err(RecvTimeoutError::Timeout) => break,
                            Err(RecvTimeoutError::Disconnected) => return,
                        }
                    }
                    if worker_stop.load(Ordering::Relaxed) {
                        break;
                    }

                    let ts_ms = now_epoch_ms();
                    let run_res = (|| -> Result<RealtimeSyncEventPayload, String> {
                        let cmp =
                            compare_folders(&worker_left, &worker_right, &cmp_opts).map_err(map_err)?;
                        let plan = if stateful {
                            let db_path = default_sync_state_db_path(
                                &state_dir,
                                &worker_left_disp,
                                &worker_right_disp,
                            );
                            let prev_db = load_sync_state_db(&db_path).map_err(map_err)?;
                            plan_stateful_two_way_sync(&cmp, prev_db.as_ref())
                        } else {
                            plan_folder_sync(&cmp, preset)
                        };

                        let actionable = plan.items.iter().any(|item| item.enabled);
                        if !actionable {
                            return Ok(RealtimeSyncEventPayload {
                                watch_id: worker_id.clone(),
                                left_root: worker_left_disp.clone(),
                                right_root: worker_right_disp.clone(),
                                status: "idle".to_string(),
                                copied_files: 0,
                                deleted_items: 0,
                                skipped_items: 0,
                                bytes_transferred: 0,
                                conflict_count: plan.conflict_count,
                                errors: Vec::new(),
                                timestamp_ms: ts_ms,
                            });
                        }

                        if let Ok(mut until) = worker_suppress.lock() {
                            *until = Instant::now() + Duration::from_secs(30);
                        }
                        tab_watcher.mark_self_write_dir(&worker_left);
                        tab_watcher.mark_self_write_dir(&worker_right);

                        let exec = execute_folder_sync_with_config(
                            &worker_left,
                            &worker_right,
                            &plan.items,
                            &effective_sync_opts,
                        )
                        .map_err(map_err)?;

                        tab_watcher.mark_self_write_dir(&worker_left);
                        tab_watcher.mark_self_write_dir(&worker_right);
                        if let Ok(mut until) = worker_suppress.lock() {
                            *until = Instant::now() + Duration::from_millis(1200);
                        }

                        let mut errors = exec.errors.clone();
                        if exec.verification_failures > 0 {
                            errors.push(format!(
                                "{} file(s) failed post-copy SHA-256 verification",
                                exec.verification_failures
                            ));
                        }
                        if stateful && errors.is_empty() {
                            if let Ok(post_cmp) =
                                compare_folders(&worker_left, &worker_right, &cmp_opts)
                            {
                                let db = build_sync_state_db_from_compare(&post_cmp);
                                let _ = std::fs::create_dir_all(&state_dir);
                                let db_path = default_sync_state_db_path(
                                    &state_dir,
                                    &worker_left_disp,
                                    &worker_right_disp,
                                );
                                if let Err(err) = save_sync_state_db(&db_path, &db) {
                                    errors.push(err.to_string());
                                }
                            }
                        }

                        Ok(RealtimeSyncEventPayload {
                            watch_id: worker_id.clone(),
                            left_root: worker_left_disp.clone(),
                            right_root: worker_right_disp.clone(),
                            status: if errors.is_empty() {
                                "synced".to_string()
                            } else {
                                "error".to_string()
                            },
                            copied_files: exec.copied_files,
                            deleted_items: exec.deleted_items,
                            skipped_items: exec.skipped_items,
                            bytes_transferred: exec.bytes_transferred,
                            conflict_count: plan.conflict_count,
                            errors,
                            timestamp_ms: ts_ms,
                        })
                    })();

                    let payload = match run_res {
                        Ok(p) => p,
                        Err(e) => {
                            if let Ok(mut until) = worker_suppress.lock() {
                                *until = Instant::now() + Duration::from_millis(600);
                            }
                            RealtimeSyncEventPayload {
                                watch_id: worker_id.clone(),
                                left_root: worker_left_disp.clone(),
                                right_root: worker_right_disp.clone(),
                                status: "error".to_string(),
                                copied_files: 0,
                                deleted_items: 0,
                                skipped_items: 0,
                                bytes_transferred: 0,
                                conflict_count: 0,
                                errors: vec![e],
                                timestamp_ms: ts_ms,
                            }
                        }
                    };

                    if !worker_stop.load(Ordering::Relaxed) {
                        let _ = worker_app.emit(REALTIME_SYNC_EVENT, &payload);
                    }
                }
            })
            .map_err(|e| format!("无法启动实时同步工作线程 / Failed to spawn realtime sync worker: {e}"))?;

        let mut map = watchers
            .lock()
            .map_err(|_| "实时同步状态锁异常 / Realtime watch state lock unavailable".to_string())?;
        map.insert(
            clean_id,
            RealtimeSyncWatchHandle {
                _watcher: fs_watcher,
                stop_flag,
            },
        );
        Ok((left_disp, right_disp))
    })
    .await
    .map_err(map_err)??;

    state.record_audit(
        "realtime_sync_start",
        "ok",
        vec![left_disp, right_disp],
        format!("preset={preset:?}, stateful={stateful}"),
    );
    Ok(true)
}

#[tauri::command]
pub async fn stop_realtime_sync_watch_cmd(
    watch_id: String,
    state: State<'_, AppState>,
) -> Result<bool, String> {
    let clean_id = watch_id.trim().to_string();
    let watchers = Arc::clone(&state.realtime_watchers);
    let stopped = tokio::task::spawn_blocking(move || -> Result<bool, String> {
        let mut map = watchers
            .lock()
            .map_err(|_| "实时同步状态锁异常 / Realtime watch state lock unavailable".to_string())?;
        if let Some(handle) = map.remove(&clean_id) {
            handle.stop();
            drop(handle);
            Ok(true)
        } else {
            Ok(false)
        }
    })
    .await
    .map_err(map_err)??;
    Ok(stopped)
}

#[tauri::command]
pub async fn generate_checksum_manifest_cmd(
    root: String,
    algorithm: String,
    max_files: Option<usize>,
) -> Result<ChecksumManifestResult, String> {
    if is_remote_uri(&root) {
        return Err(
            "校验和清单生成仅支持本地目录 / Checksum manifest generation supports local folders only"
                .into(),
        );
    }
    tokio::task::spawn_blocking(move || {
        generate_checksum_manifest(&root, &algorithm, max_files.unwrap_or(0))
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn verify_checksum_manifest_cmd(
    root: String,
    manifest_text: String,
) -> Result<ChecksumVerifyReport, String> {
    if is_remote_uri(&root) {
        return Err(
            "校验和清单验证仅支持本地目录 / Checksum manifest verification supports local folders only"
                .into(),
        );
    }
    tokio::task::spawn_blocking(move || verify_checksum_manifest(&root, &manifest_text))
        .await
        .map_err(map_err)?
        .map_err(map_err)
}

#[tauri::command]
pub async fn export_win11_modern_menu_cmd(
    state: State<'_, AppState>,
    target_dir: String,
) -> Result<Vec<String>, String> {
    if cfg!(feature = "mac-app-store") {
        return Err(
            "Mac App Store 版本不支持导出 Windows 11 右键菜单包 / Windows 11 context menu export is unavailable in the Mac App Store edition"
                .into(),
        );
    }
    let out_audit = target_dir.clone();
    let files = tokio::task::spawn_blocking(move || -> Result<Vec<String>, String> {
        let dir = resolve_user_path(&target_dir).map_err(map_err)?;
        let paths = crate::shell_integration::export_win11_modern_menu_package_files(
            &dir,
            env!("CARGO_PKG_VERSION"),
        )?;
        Ok(paths.into_iter().map(|p| clean_display_path(&p)).collect())
    })
    .await
    .map_err(map_err)??;
    state.record_audit(
        "export_win11_modern_menu",
        "ok",
        vec![out_audit],
        format!("files={}", files.len()),
    );
    Ok(files)
}

#[tauri::command]
pub async fn compare_sqlite_schemas_cmd(
    state: State<'_, AppState>,
    left_path: String,
    right_path: String,
) -> Result<SqliteSchemaDiffResult, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    tokio::task::spawn_blocking(move || -> Result<SqliteSchemaDiffResult, String> {
        let l = materialize_side_path_to_temp(&left_path, &dir, portable, &policy, None, false)?;
        let r = materialize_side_path_to_temp(&right_path, &dir, portable, &policy, None, false)?;
        let mut res = compare_sqlite_schemas(
            &clean_display_path(l.as_path()),
            &clean_display_path(r.as_path()),
        )
        .map_err(map_err)?;
        if is_virtual_or_remote_path(&left_path) {
            res.left_path = left_path;
        }
        if is_virtual_or_remote_path(&right_path) {
            res.right_path = right_path;
        }
        Ok(res)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn evaluate_table_filter_cmd(
    expr: String,
    headers: Vec<String>,
    rows: Vec<Vec<String>>,
) -> Result<Vec<usize>, String> {
    tokio::task::spawn_blocking(move || -> Result<Vec<usize>, String> {
        let compiled = compile_table_filter_expr(&expr)?;
        let mut matched = Vec::new();
        for (idx, row) in rows.iter().enumerate() {
            if compiled.evaluate(&headers, row)? {
                matched.push(idx);
            }
        }
        Ok(matched)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn compute_table_group_by_cmd(
    result: TableCompareResult,
    group_col: usize,
    value_col: Option<usize>,
) -> Result<TableGroupByResult, String> {
    tokio::task::spawn_blocking(move || compute_table_group_by(&result, group_col, value_col))
        .await
        .map_err(map_err)?
        .map_err(map_err)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn compose_three_way_image_merge_cmd(
    state: State<'_, AppState>,
    base_path: String,
    left_path: String,
    right_path: String,
    default_source: String,
    regions: Vec<ImageCompositeRegion>,
    output_path: String,
) -> Result<ImageMetaDto, String> {
    if is_remote_uri(&output_path) || is_readonly_virtual_path(&output_path) {
        return Err(
            "无法将三向合成图片写入只读虚拟路径或远程路径 / Cannot write 3-way composite image to read-only virtual or remote path"
                .into(),
        );
    }
    if let Ok(p) = resolve_user_path(&output_path) {
        state.watcher.mark_self_write(&p);
    }
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    let out_audit = output_path.clone();
    let region_count = regions.len();
    let meta = tokio::task::spawn_blocking(move || -> Result<ImageMetaDto, String> {
        let b = materialize_side_path_to_temp(&base_path, &dir, portable, &policy, None, false)?;
        let l = materialize_side_path_to_temp(&left_path, &dir, portable, &policy, None, false)?;
        let r = materialize_side_path_to_temp(&right_path, &dir, portable, &policy, None, false)?;
        let out_resolved = resolve_user_path(&output_path).map_err(map_err)?;
        compose_three_way_image_merge(
            &clean_display_path(b.as_path()),
            &clean_display_path(l.as_path()),
            &clean_display_path(r.as_path()),
            &default_source,
            &regions,
            &clean_display_path(&out_resolved),
        )
        .map_err(map_err)
    })
    .await
    .map_err(map_err)??;
    if let Ok(p) = resolve_user_path(&out_audit) {
        state.watcher.mark_self_write(&p);
    }
    state.record_audit(
        "compose_three_way_image_merge",
        "ok",
        vec![out_audit],
        format!("width={}, height={}, regions={region_count}", meta.width, meta.height),
    );
    Ok(meta)
}

#[tauri::command]
pub async fn compare_audio_waveforms_cmd(
    state: State<'_, AppState>,
    left_path: String,
    right_path: String,
    num_bins: Option<usize>,
) -> Result<AudioWaveformCompareResult, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    tokio::task::spawn_blocking(move || -> Result<AudioWaveformCompareResult, String> {
        let l = materialize_side_path_to_temp(&left_path, &dir, portable, &policy, None, false)?;
        let r = materialize_side_path_to_temp(&right_path, &dir, portable, &policy, None, false)?;
        let mut res = compare_audio_waveforms(
            &clean_display_path(l.as_path()),
            &clean_display_path(r.as_path()),
            num_bins.unwrap_or(0),
        )
        .map_err(map_err)?;
        if is_virtual_or_remote_path(&left_path) {
            res.left.path = left_path;
        }
        if is_virtual_or_remote_path(&right_path) {
            res.right.path = right_path;
        }
        Ok(res)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn read_hex_three_way_page_cmd(
    state: State<'_, AppState>,
    base_path: String,
    left_path: String,
    right_path: String,
    offset: u64,
    page_size: Option<usize>,
) -> Result<HexThreeWayPage, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    tokio::task::spawn_blocking(move || -> Result<HexThreeWayPage, String> {
        let b = materialize_side_path_to_temp(&base_path, &dir, portable, &policy, None, true)?;
        let l = materialize_side_path_to_temp(&left_path, &dir, portable, &policy, None, true)?;
        let r = materialize_side_path_to_temp(&right_path, &dir, portable, &policy, None, true)?;
        read_hex_three_way_page(
            &clean_display_path(b.as_path()),
            &clean_display_path(l.as_path()),
            &clean_display_path(r.as_path()),
            offset,
            page_size.unwrap_or(DEFAULT_HEX_PAGE_BYTES),
        )
        .map_err(map_err)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn merge_hex_three_way_cmd(
    state: State<'_, AppState>,
    base_path: String,
    left_path: String,
    right_path: String,
    output_path: String,
    conflict_policy: String,
    manual_overrides: Vec<HexBytePatch>,
) -> Result<HexThreeWayMergeReport, String> {
    if is_remote_uri(&output_path) || is_readonly_virtual_path(&output_path) {
        return Err(
            "无法将三向二进制合并结果写入只读虚拟路径或远程路径 / Cannot write 3-way binary merge output to read-only virtual or remote path"
                .into(),
        );
    }
    if let Ok(p) = resolve_user_path(&output_path) {
        state.watcher.mark_self_write(&p);
    }
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    let out_audit = output_path.clone();
    let report = tokio::task::spawn_blocking(move || -> Result<HexThreeWayMergeReport, String> {
        let b = materialize_side_path_to_temp(&base_path, &dir, portable, &policy, None, true)?;
        let l = materialize_side_path_to_temp(&left_path, &dir, portable, &policy, None, true)?;
        let r = materialize_side_path_to_temp(&right_path, &dir, portable, &policy, None, true)?;
        let out_resolved = resolve_user_path(&output_path).map_err(map_err)?;
        merge_hex_three_way_file(
            &clean_display_path(b.as_path()),
            &clean_display_path(l.as_path()),
            &clean_display_path(r.as_path()),
            &clean_display_path(&out_resolved),
            &conflict_policy,
            &manual_overrides,
        )
        .map_err(map_err)
    })
    .await
    .map_err(map_err)??;
    if let Ok(p) = resolve_user_path(&out_audit) {
        state.watcher.mark_self_write(&p);
    }
    state.record_audit(
        "merge_hex_three_way",
        "ok",
        vec![out_audit],
        format!(
            "output_size={}, conflicts={}, sha256={}",
            report.output_size, report.conflict_bytes, report.sha256
        ),
    );
    Ok(report)
}

#[tauri::command]
pub async fn export_binary_patch_cmd(
    state: State<'_, AppState>,
    source_path: String,
    target_path: String,
    patch_path: String,
    format: String,
) -> Result<BinaryPatchReport, String> {
    if is_remote_uri(&patch_path) || is_readonly_virtual_path(&patch_path) {
        return Err(
            "无法将二进制补丁写入只读虚拟路径或远程路径 / Cannot write binary patch to read-only virtual or remote path"
                .into(),
        );
    }
    if let Ok(p) = resolve_user_path(&patch_path) {
        state.watcher.mark_self_write(&p);
    }
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    let out_audit = patch_path.clone();
    let report = tokio::task::spawn_blocking(move || -> Result<BinaryPatchReport, String> {
        let s = materialize_side_path_to_temp(&source_path, &dir, portable, &policy, None, false)?;
        let t = materialize_side_path_to_temp(&target_path, &dir, portable, &policy, None, false)?;
        let patch_resolved = resolve_user_path(&patch_path).map_err(map_err)?;
        export_binary_patch(
            &clean_display_path(s.as_path()),
            &clean_display_path(t.as_path()),
            &clean_display_path(&patch_resolved),
            &format,
        )
        .map_err(map_err)
    })
    .await
    .map_err(map_err)??;
    if let Ok(p) = resolve_user_path(&out_audit) {
        state.watcher.mark_self_write(&p);
    }
    state.record_audit(
        "export_binary_patch",
        "ok",
        vec![out_audit],
        format!(
            "format={}, hunks={}, patch_size={}",
            report.format, report.hunk_count, report.patch_size
        ),
    );
    Ok(report)
}

#[tauri::command]
pub async fn apply_binary_patch_cmd(
    state: State<'_, AppState>,
    source_path: String,
    patch_path: String,
    output_path: String,
) -> Result<BinaryPatchApplyReport, String> {
    if is_remote_uri(&output_path) || is_readonly_virtual_path(&output_path) {
        return Err(
            "无法将补丁结果写入只读虚拟路径或远程路径 / Cannot write patched binary output to read-only virtual or remote path"
                .into(),
        );
    }
    if let Ok(p) = resolve_user_path(&output_path) {
        state.watcher.mark_self_write(&p);
    }
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    let out_audit = output_path.clone();
    let report = tokio::task::spawn_blocking(move || -> Result<BinaryPatchApplyReport, String> {
        let s = materialize_side_path_to_temp(&source_path, &dir, portable, &policy, None, false)?;
        let p = materialize_side_path_to_temp(&patch_path, &dir, portable, &policy, None, false)?;
        let out_resolved = resolve_user_path(&output_path).map_err(map_err)?;
        apply_binary_patch(
            &clean_display_path(s.as_path()),
            &clean_display_path(p.as_path()),
            &clean_display_path(&out_resolved),
        )
        .map_err(map_err)
    })
    .await
    .map_err(map_err)??;
    if let Ok(p) = resolve_user_path(&out_audit) {
        state.watcher.mark_self_write(&p);
    }
    state.record_audit(
        "apply_binary_patch",
        "ok",
        vec![out_audit],
        format!(
            "format={}, output_size={}, crc_verified={}",
            report.format, report.output_size, report.crc_verified
        ),
    );
    Ok(report)
}

#[tauri::command]
pub async fn parse_binary_custom_template_cmd(
    state: State<'_, AppState>,
    path: String,
    template_json: String,
) -> Result<BinaryStructureReport, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    tokio::task::spawn_blocking(move || -> Result<BinaryStructureReport, String> {
        let m = materialize_side_path_to_temp(&path, &dir, portable, &policy, None, false)?;
        parse_binary_with_custom_template(&clean_display_path(m.as_path()), &template_json)
            .map_err(map_err)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn disassemble_hex_slice_cmd(
    bytes: Vec<u8>,
    arch: String,
    base_offset: u64,
    max_insns: Option<usize>,
) -> Result<Vec<DisasmInstruction>, String> {
    const MAX_DISASM_SLICE_BYTES: usize = 256 * 1024;
    if bytes.len() > MAX_DISASM_SLICE_BYTES {
        return Err(format!(
            "反汇编字节切片超过上限 ({MAX_DISASM_SLICE_BYTES} B) / Disassembly slice exceeds 256 KiB limit"
        ));
    }
    let limit = max_insns.unwrap_or(256).min(4096);
    tokio::task::spawn_blocking(move || disassemble_hex_slice(&bytes, &arch, base_offset, limit))
        .await
        .map_err(map_err)
}

#[tauri::command]
pub async fn git_commit_amend_cmd(
    state: State<'_, AppState>,
    repo_path: String,
    message: Option<String>,
    no_edit: bool,
) -> Result<GitActionResult, String> {
    ensure_git_allowed()?;
    let repo_audit = repo_path.clone();
    let res = tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_path)?;
        git_commit_amend(&r, message.as_deref(), no_edit)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.record_audit(
        "git_commit_amend",
        if res.ok { "ok" } else { "error" },
        vec![repo_audit],
        format!("no_edit={no_edit}, summary={}", res.summary),
    );
    Ok(res)
}

#[tauri::command]
pub async fn git_list_reflog_cmd(
    repo_path: String,
    limit: Option<usize>,
) -> Result<Vec<GitReflogEntry>, String> {
    ensure_git_allowed()?;
    tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_path)?;
        git_list_reflog(&r, limit.unwrap_or(50))
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn git_list_worktrees_cmd(repo_path: String) -> Result<Vec<GitWorktreeEntry>, String> {
    ensure_git_allowed()?;
    tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_path)?;
        git_list_worktrees(&r)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn git_rebase_todo_preview_cmd(
    repo_path: String,
    onto_ref: String,
) -> Result<Vec<GitRebaseStep>, String> {
    ensure_git_allowed()?;
    tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_path)?;
        git_rebase_todo_preview(&r, &onto_ref)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn git_run_interactive_rebase_cmd(
    state: State<'_, AppState>,
    repo_path: String,
    onto_ref: String,
    steps: Vec<GitRebaseStep>,
) -> Result<GitActionResult, String> {
    ensure_git_allowed()?;
    let repo_audit = repo_path.clone();
    let step_count = steps.len();
    let res = tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_path)?;
        git_run_interactive_rebase(&r, &onto_ref, &steps)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.record_audit(
        "git_interactive_rebase",
        if res.ok { "ok" } else { "error" },
        vec![repo_audit],
        format!(
            "steps={step_count}, has_conflicts={}, summary={}",
            res.has_conflicts, res.summary
        ),
    );
    Ok(res)
}

#[tauri::command]
pub async fn git_abort_rebase_cmd(
    state: State<'_, AppState>,
    repo_path: String,
) -> Result<GitActionResult, String> {
    ensure_git_allowed()?;
    let repo_audit = repo_path.clone();
    let res = tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_path)?;
        git_abort_rebase(&r)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.record_audit(
        "git_abort_rebase",
        if res.ok { "ok" } else { "error" },
        vec![repo_audit],
        res.summary.clone(),
    );
    Ok(res)
}

#[tauri::command]
pub async fn git_continue_rebase_cmd(
    state: State<'_, AppState>,
    repo_path: String,
) -> Result<GitActionResult, String> {
    ensure_git_allowed()?;
    let repo_audit = repo_path.clone();
    let res = tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_path)?;
        git_continue_rebase(&r)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.record_audit(
        "git_continue_rebase",
        if res.ok { "ok" } else { "error" },
        vec![repo_audit],
        res.summary.clone(),
    );
    Ok(res)
}

#[tauri::command]
pub async fn fetch_pr_diff_patch_cmd(
    state: State<'_, AppState>,
    url: String,
    auth_token: Option<String>,
) -> Result<PrDiffPatchResult, String> {
    let url_audit = url.clone();
    let res = tokio::task::spawn_blocking(move || {
        fetch_pr_diff_patch(&url, auth_token.as_deref())
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.record_audit(
        "fetch_pr_diff_patch",
        "ok",
        vec![url_audit],
        format!(
            "provider={}, files={}, bytes={}",
            res.target.provider, res.file_count, res.byte_len
        ),
    );
    Ok(res)
}

fn ensure_svn_allowed() -> Result<(), String> {
    if cfg!(feature = "mac-app-store") {
        return Err(
            "Mac App Store 沙盒版不支持调用外部 SVN 命令 / External SVN CLI is unavailable in the Mac App Store sandboxed edition"
                .to_string(),
        );
    }
    Ok(())
}

#[tauri::command]
pub async fn svn_log_cmd(
    target: String,
    limit: Option<usize>,
) -> Result<Vec<SvnLogEntry>, String> {
    ensure_svn_allowed()?;
    tokio::task::spawn_blocking(move || svn_log(&target, limit.unwrap_or(50)))
        .await
        .map_err(map_err)?
}

#[tauri::command]
pub async fn svn_diff_cmd(
    target: String,
    rev_from: String,
    rev_to: String,
) -> Result<String, String> {
    ensure_svn_allowed()?;
    tokio::task::spawn_blocking(move || svn_diff(&target, &rev_from, &rev_to))
        .await
        .map_err(map_err)?
}

#[tauri::command]
pub async fn svn_blame_cmd(
    target: String,
    rev: Option<String>,
) -> Result<Vec<SvnBlameLine>, String> {
    ensure_svn_allowed()?;
    tokio::task::spawn_blocking(move || svn_blame(&target, rev.as_deref()))
        .await
        .map_err(map_err)?
}

const MAX_DETACHED_SESSION_JSON_BYTES: usize = 64 * 1024;
const MAX_PENDING_DETACHED_SESSIONS: usize = 32;
const DETACHED_SESSION_TTL_SECS: u64 = 300;

fn validate_detached_session_payload(session_json: &str) -> Result<(), String> {
    let trimmed = session_json.trim();
    if trimmed.is_empty() {
        return Err("分离窗口会话内容不能为空 / Detached session payload cannot be empty".into());
    }
    if session_json.len() > MAX_DETACHED_SESSION_JSON_BYTES {
        return Err(format!(
            "分离窗口会话数据超过 64 KiB 上限 ({} B) / Detached session payload exceeds 64 KiB limit",
            session_json.len()
        ));
    }
    serde_json::from_str::<serde_json::Value>(trimmed).map_err(|e| {
        format!("分离窗口会话 JSON 格式无效 / Invalid detached session JSON: {e}")
    })?;
    Ok(())
}

#[tauri::command]
pub async fn open_detached_session_window_cmd(
    session_json: String,
    title: Option<String>,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<String, String> {
    use tauri::{WebviewUrl, WebviewWindowBuilder};

    validate_detached_session_payload(&session_json)?;

    let token = uuid::Uuid::new_v4().simple().to_string();
    let label = format!("detached-{}", &token[..12]);
    let win_title = match title.as_deref().map(str::trim) {
        Some(t) if !t.is_empty() => {
            let safe: String = t.chars().filter(|c| !c.is_control()).take(120).collect();
            if safe.is_empty() {
                "ClearDiff".to_string()
            } else if safe.contains("ClearDiff") || safe.contains("明镜比对") {
                safe
            } else {
                format!("ClearDiff — {safe}")
            }
        }
        _ => "ClearDiff".to_string(),
    };

    {
        let mut map = state
            .detached_sessions
            .lock()
            .map_err(|_| "分离窗口会话缓存不可用 / Detached session store unavailable".to_string())?;
        let now = std::time::Instant::now();
        map.retain(|_, (_, created)| {
            now.saturating_duration_since(*created).as_secs() < DETACHED_SESSION_TTL_SECS
        });
        while map.len() >= MAX_PENDING_DETACHED_SESSIONS {
            if let Some(oldest_key) = map
                .iter()
                .min_by_key(|(_, (_, created))| *created)
                .map(|(k, _)| k.clone())
            {
                map.remove(&oldest_key);
            } else {
                break;
            }
        }
        map.insert(token.clone(), (session_json, now));
    }

    let url_path = format!("index.html#detached={token}");
    let build_res = WebviewWindowBuilder::new(&app, &label, WebviewUrl::App(url_path.into()))
        .title(&win_title)
        .inner_size(1280.0, 820.0)
        .min_inner_size(900.0, 620.0)
        .resizable(true)
        .decorations(true)
        .center()
        .visible(true)
        .build();

    if let Err(err) = build_res {
        if let Ok(mut map) = state.detached_sessions.lock() {
            map.remove(&token);
        }
        return Err(format!("无法创建独立对比窗口 / Failed to open detached window: {err}"));
    }

    Ok(label)
}

#[tauri::command]
pub async fn consume_detached_session_cmd(
    token: String,
    state: State<'_, AppState>,
) -> Result<Option<String>, String> {
    let clean = token.trim();
    if clean.is_empty()
        || clean.len() > 64
        || !clean.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return Ok(None);
    }
    let mut map = state
        .detached_sessions
        .lock()
        .map_err(|_| "分离窗口会话缓存不可用 / Detached session store unavailable".to_string())?;
    let now = std::time::Instant::now();
    map.retain(|_, (_, created)| {
        now.saturating_duration_since(*created).as_secs() < DETACHED_SESSION_TTL_SECS
    });
    Ok(map.remove(clean).map(|(payload, _)| payload))
}

// ============================================================================
// ClearDiff v1.13.0 Commands: Live Database Wire Comparison, Document Structure
// Diff, Cross-Format Config Compare, Regex Capture-Group Replace, Folder Diff
// Markdown/JSON Summaries, Batch Image Visual Gallery, Hex Wildcard/Regex
// Search + Extended Data Inspector + Code Snippet Export, and Git Bisect /
// Tags / Patch Series Workbench
// ============================================================================

#[tauri::command]
pub async fn test_live_db_connection_cmd(
    config: LiveDbConfig,
) -> Result<LiveDbConnectionStatus, String> {
    tokio::task::spawn_blocking(move || test_live_db_connection(&config))
        .await
        .map_err(map_err)?
        .map_err(map_err)
}

#[tauri::command]
pub async fn list_live_db_tables_cmd(config: LiveDbConfig) -> Result<Vec<LiveDbTableInfo>, String> {
    tokio::task::spawn_blocking(move || list_live_db_tables(&config))
        .await
        .map_err(map_err)?
        .map_err(map_err)
}

#[tauri::command]
pub async fn compare_live_db_schemas_cmd(
    left_config: LiveDbConfig,
    right_config: LiveDbConfig,
) -> Result<LiveDbSchemaDiffResult, String> {
    tokio::task::spawn_blocking(move || compare_live_db_schemas(&left_config, &right_config))
        .await
        .map_err(map_err)?
        .map_err(map_err)
}

#[tauri::command]
pub async fn compare_live_db_tables_cmd(
    left_config: LiveDbConfig,
    right_config: LiveDbConfig,
    left_table: String,
    right_table: String,
    options: Option<TableCompareOptions>,
) -> Result<TableCompareResult, String> {
    tokio::task::spawn_blocking(move || {
        let opts = options.unwrap_or_default();
        compare_live_db_tables(&left_config, &right_config, &left_table, &right_table, &opts)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn compare_document_structures_cmd(
    state: State<'_, AppState>,
    left_path: String,
    right_path: String,
) -> Result<DocumentStructureCompare, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    tokio::task::spawn_blocking(move || -> Result<DocumentStructureCompare, String> {
        let l = materialize_side_path_to_temp(&left_path, &dir, portable, &policy, None, false)?;
        let r = materialize_side_path_to_temp(&right_path, &dir, portable, &policy, None, false)?;
        let mut res = compare_document_structures(
            &clean_display_path(l.as_path()),
            &clean_display_path(r.as_path()),
        )
        .map_err(map_err)?;
        if is_virtual_or_remote_path(&left_path) {
            res.left.path = left_path;
        }
        if is_virtual_or_remote_path(&right_path) {
            res.right.path = right_path;
        }
        Ok(res)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn compare_cross_format_configs_cmd(
    left_text: String,
    right_text: String,
    left_format: Option<String>,
    right_format: Option<String>,
    left_hint: Option<String>,
    right_hint: Option<String>,
) -> Result<CrossFormatCompareResult, String> {
    tokio::task::spawn_blocking(move || {
        compare_cross_format_configs(
            &left_text,
            &right_text,
            left_format.as_deref(),
            right_format.as_deref(),
            left_hint.as_deref(),
            right_hint.as_deref(),
        )
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn replace_text_with_captures_cmd(
    text: String,
    query: String,
    replacement: String,
    case_sensitive: bool,
    is_regex: bool,
    whole_word: bool,
    multiline: bool,
) -> Result<RegexReplaceResult, String> {
    tokio::task::spawn_blocking(move || {
        replace_text_with_captures(
            &text,
            &query,
            &replacement,
            case_sensitive,
            is_regex,
            whole_word,
            multiline,
        )
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn export_folder_diff_markdown_cmd(
    compare: FolderCompareResult,
    max_rows: Option<usize>,
) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        export_folder_diff_markdown(&compare, max_rows.unwrap_or(0))
    })
    .await
    .map_err(map_err)
}

#[tauri::command]
pub async fn export_folder_diff_json_summary_cmd(
    compare: FolderCompareResult,
) -> Result<String, String> {
    tokio::task::spawn_blocking(move || export_folder_diff_json_summary(&compare))
        .await
        .map_err(map_err)
}

#[tauri::command]
pub async fn compare_image_folders_gallery_cmd(
    left_dir: String,
    right_dir: String,
    tolerance: Option<u8>,
    ignore_alpha: Option<bool>,
    max_images: Option<usize>,
    thumb_max_dim: Option<u32>,
) -> Result<ImageGalleryReport, String> {
    if is_remote_uri(&left_dir) || is_remote_uri(&right_dir) {
        return Err(
            "批量图片视觉画廊对比仅支持本地文件夹 / Batch image visual gallery compare supports local folders only"
                .into(),
        );
    }
    tokio::task::spawn_blocking(move || {
        compare_image_folders_gallery(
            &left_dir,
            &right_dir,
            tolerance.unwrap_or(0),
            ignore_alpha.unwrap_or(false),
            max_images.unwrap_or(0),
            thumb_max_dim.unwrap_or(0),
        )
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn export_image_gallery_html_cmd(
    state: State<'_, AppState>,
    report: ImageGalleryReport,
    locale: Option<String>,
) -> Result<String, String> {
    let active_locale = locale
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            state
                .store
                .read()
                .map(|g| g.preferences.locale.clone())
                .unwrap_or_else(|_| "auto".to_string())
        });
    tokio::task::spawn_blocking(move || {
        export_image_gallery_html_localized(&report, &active_locale)
    })
    .await
    .map_err(map_err)
}

#[tauri::command]
pub async fn find_hex_wildcard_pattern_cmd(
    state: State<'_, AppState>,
    path: String,
    pattern: String,
    start_offset: u64,
    max_matches: Option<usize>,
) -> Result<HexPatternSearchResult, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    let limit = max_matches.filter(|&v| v > 0).unwrap_or(500);
    tokio::task::spawn_blocking(move || -> Result<HexPatternSearchResult, String> {
        let m = materialize_side_path_to_temp(&path, &dir, portable, &policy, None, true)?;
        find_hex_wildcard_pattern(&clean_display_path(m.as_path()), &pattern, start_offset, limit)
            .map_err(map_err)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn find_hex_regex_ascii_cmd(
    state: State<'_, AppState>,
    path: String,
    regex_pattern: String,
    case_sensitive: bool,
    start_offset: u64,
    max_matches: Option<usize>,
) -> Result<HexPatternSearchResult, String> {
    let dir = state.workspace_dir.clone();
    let portable = state.portable;
    let policy = state.policy.clone();
    let limit = max_matches.filter(|&v| v > 0).unwrap_or(500);
    tokio::task::spawn_blocking(move || -> Result<HexPatternSearchResult, String> {
        let m = materialize_side_path_to_temp(&path, &dir, portable, &policy, None, true)?;
        find_hex_regex_ascii(
            &clean_display_path(m.as_path()),
            &regex_pattern,
            case_sensitive,
            start_offset,
            limit,
        )
        .map_err(map_err)
    })
    .await
    .map_err(map_err)?
}

#[tauri::command]
pub async fn inspect_hex_extended_types_cmd(
    bytes: Vec<u8>,
    little_endian: bool,
) -> Result<HexExtendedInspector, String> {
    if bytes.len() > MAX_EXPORT_SLICE_BYTES {
        return Err(format!(
            "检查字节切片超过 256 KiB 上限 ({} B) / Byte slice exceeds 256 KiB inspector limit",
            bytes.len()
        ));
    }
    tokio::task::spawn_blocking(move || inspect_hex_extended_types(&bytes, little_endian))
        .await
        .map_err(map_err)
}

#[tauri::command]
pub async fn export_hex_slice_as_code_cmd(
    bytes: Vec<u8>,
    format: String,
    var_name: String,
) -> Result<String, String> {
    tokio::task::spawn_blocking(move || export_hex_slice_as_code(&bytes, &format, &var_name))
        .await
        .map_err(map_err)?
        .map_err(map_err)
}

#[tauri::command]
pub async fn git_bisect_status_cmd(repo_path: String) -> Result<GitBisectStatus, String> {
    ensure_git_allowed()?;
    tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_path)?;
        git_bisect_status(&r)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn git_bisect_start_cmd(
    state: State<'_, AppState>,
    repo_path: String,
    bad_ref: String,
    good_ref: String,
) -> Result<GitBisectStatus, String> {
    ensure_git_allowed()?;
    if let Ok(r) = resolve_user_path(&repo_path) {
        state.watcher.mark_self_write_dir(&r);
    }
    let repo_audit = repo_path.clone();
    let bad_audit = bad_ref.clone();
    let good_audit = good_ref.clone();
    let res = tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_path)?;
        git_bisect_start(&r, &bad_ref, &good_ref)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    if let Ok(r) = resolve_user_path(&repo_audit) {
        state.watcher.mark_self_write_dir(&r);
    }
    state.record_audit(
        "git_bisect_start",
        "ok",
        vec![repo_audit],
        format!("bad={bad_audit}, good={good_audit}, active={}", res.active),
    );
    Ok(res)
}

#[tauri::command]
pub async fn git_bisect_mark_cmd(
    state: State<'_, AppState>,
    repo_path: String,
    action: String,
) -> Result<GitBisectStatus, String> {
    ensure_git_allowed()?;
    if let Ok(r) = resolve_user_path(&repo_path) {
        state.watcher.mark_self_write_dir(&r);
    }
    let repo_audit = repo_path.clone();
    let action_audit = action.clone();
    let res = tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_path)?;
        git_bisect_mark(&r, &action)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    if let Ok(r) = resolve_user_path(&repo_audit) {
        state.watcher.mark_self_write_dir(&r);
    }
    state.record_audit(
        "git_bisect_mark",
        "ok",
        vec![repo_audit],
        format!(
            "action={action_audit}, culprit={}",
            res.culprit_hash.as_deref().unwrap_or("-")
        ),
    );
    Ok(res)
}

#[tauri::command]
pub async fn git_bisect_reset_cmd(
    state: State<'_, AppState>,
    repo_path: String,
) -> Result<GitActionResult, String> {
    ensure_git_allowed()?;
    if let Ok(r) = resolve_user_path(&repo_path) {
        state.watcher.mark_self_write_dir(&r);
    }
    let repo_audit = repo_path.clone();
    let res = tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_path)?;
        git_bisect_reset(&r)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    if let Ok(r) = resolve_user_path(&repo_audit) {
        state.watcher.mark_self_write_dir(&r);
    }
    state.record_audit(
        "git_bisect_reset",
        if res.ok { "ok" } else { "error" },
        vec![repo_audit],
        res.summary.clone(),
    );
    Ok(res)
}

#[tauri::command]
pub async fn git_list_tags_cmd(
    repo_path: String,
    limit: Option<usize>,
) -> Result<Vec<GitTagInfo>, String> {
    ensure_git_allowed()?;
    let cap = limit.filter(|&v| v > 0).unwrap_or(200);
    tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_path)?;
        git_list_tags(&r, cap)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn git_create_tag_cmd(
    state: State<'_, AppState>,
    repo_path: String,
    name: String,
    target_ref: Option<String>,
    message: Option<String>,
) -> Result<GitActionResult, String> {
    ensure_git_allowed()?;
    let repo_audit = repo_path.clone();
    let name_audit = name.clone();
    let annotated = message.as_deref().is_some_and(|m| !m.trim().is_empty());
    let res = tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_path)?;
        git_create_tag(&r, &name, target_ref.as_deref(), message.as_deref())
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.record_audit(
        "git_create_tag",
        if res.ok { "ok" } else { "error" },
        vec![repo_audit],
        format!("tag={name_audit}, annotated={annotated}"),
    );
    Ok(res)
}

#[tauri::command]
pub async fn git_delete_tag_cmd(
    state: State<'_, AppState>,
    repo_path: String,
    name: String,
) -> Result<GitActionResult, String> {
    ensure_git_allowed()?;
    let repo_audit = repo_path.clone();
    let name_audit = name.clone();
    let res = tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_path)?;
        git_delete_tag(&r, &name)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.record_audit(
        "git_delete_tag",
        if res.ok { "ok" } else { "error" },
        vec![repo_audit],
        format!("tag={name_audit}"),
    );
    Ok(res)
}

#[tauri::command]
pub async fn git_push_tag_cmd(
    state: State<'_, AppState>,
    repo_path: String,
    remote: String,
    name: String,
) -> Result<GitActionResult, String> {
    ensure_git_allowed()?;
    let repo_audit = repo_path.clone();
    let remote_audit = remote.clone();
    let name_audit = name.clone();
    let res = tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_path)?;
        git_push_tag(&r, &remote, &name)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    state.record_audit(
        "git_push_tag",
        if res.ok { "ok" } else { "error" },
        vec![repo_audit],
        format!("remote={remote_audit}, tag={name_audit}"),
    );
    Ok(res)
}

#[tauri::command]
pub async fn git_format_patch_cmd(
    state: State<'_, AppState>,
    repo_path: String,
    range_spec: String,
    output_dir: String,
) -> Result<Vec<String>, String> {
    ensure_git_allowed()?;
    if is_remote_uri(&output_dir) || is_readonly_virtual_path(&output_dir) {
        return Err(
            "无法将补丁系列导出到只读虚拟路径或远程路径 / Cannot export patch series to read-only virtual or remote path"
                .into(),
        );
    }
    if let Ok(out) = resolve_user_path(&output_dir) {
        state.watcher.mark_self_write_dir(&out);
    }
    let repo_audit = repo_path.clone();
    let out_audit = output_dir.clone();
    let range_audit = range_spec.clone();
    let files = tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_path)?;
        let out = resolve_user_path(&output_dir)?;
        git_format_patch(&r, &range_spec, &out)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    if let Ok(out) = resolve_user_path(&out_audit) {
        state.watcher.mark_self_write_dir(&out);
    }
    state.record_audit(
        "git_format_patch",
        "ok",
        vec![repo_audit, out_audit],
        format!("range={range_audit}, files={}", files.len()),
    );
    Ok(files)
}

#[tauri::command]
pub async fn git_am_patch_cmd(
    state: State<'_, AppState>,
    repo_path: String,
    patch_path: String,
) -> Result<GitActionResult, String> {
    ensure_git_allowed()?;
    if let Ok(r) = resolve_user_path(&repo_path) {
        state.watcher.mark_self_write_dir(&r);
    }
    let repo_audit = repo_path.clone();
    let patch_audit = patch_path.clone();
    let res = tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_path)?;
        let p = resolve_user_path(&patch_path)?;
        git_am_patch(&r, &p)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    if let Ok(r) = resolve_user_path(&repo_audit) {
        state.watcher.mark_self_write_dir(&r);
    }
    state.record_audit(
        "git_am_patch",
        if res.ok { "ok" } else { "error" },
        vec![repo_audit, patch_audit],
        format!("has_conflicts={}, summary={}", res.has_conflicts, res.summary),
    );
    Ok(res)
}

#[tauri::command]
pub async fn git_am_abort_cmd(
    state: State<'_, AppState>,
    repo_path: String,
) -> Result<GitActionResult, String> {
    ensure_git_allowed()?;
    if let Ok(r) = resolve_user_path(&repo_path) {
        state.watcher.mark_self_write_dir(&r);
    }
    let repo_audit = repo_path.clone();
    let res = tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_path)?;
        git_am_abort(&r)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)?;
    if let Ok(r) = resolve_user_path(&repo_audit) {
        state.watcher.mark_self_write_dir(&r);
    }
    state.record_audit(
        "git_am_abort",
        if res.ok { "ok" } else { "error" },
        vec![repo_audit],
        res.summary.clone(),
    );
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::{
        build_document_extract_options, ensure_remote_protocol_allowed, is_virtual_archive_path,
        parse_remote_sync_direction, split_writable_archive_virtual_path, validate_https_url,
        validate_license_server_url, validate_oauth_authorize_url, validate_report_output_path,
        validate_virtual_rel_path, TextFileDto, TextReadDocumentOptionsDto,
    };
    use cleardiff_core::{EffectivePolicyDto, TextFileDocument};
    use cleardiff_remote::{RemoteProfile, RemoteProtocol, RemoteSyncDirection};

    #[test]
    fn validates_license_server_urls_and_policy_guards() {
        assert_eq!(
            validate_license_server_url("https://license.corp.example:8790/", false).unwrap(),
            "https://license.corp.example:8790"
        );
        assert_eq!(
            validate_license_server_url("http://127.0.0.1:8790/", false).unwrap(),
            "http://127.0.0.1:8790"
        );
        assert!(validate_license_server_url("http://evil.example.com", false).is_err());
        assert!(validate_license_server_url("http://169.254.169.254/latest", true).is_err());
        assert!(validate_license_server_url("https://100.100.100.200/meta", true).is_err());
        assert!(validate_license_server_url("https://good@evil.com", false).is_err());

        assert_eq!(
            parse_remote_sync_direction("leftToRight").unwrap(),
            RemoteSyncDirection::LeftToRight
        );
        assert_eq!(
            parse_remote_sync_direction("mirror-lr").unwrap(),
            RemoteSyncDirection::MirrorLeftToRight
        );
        assert_eq!(
            parse_remote_sync_direction("bidirectional").unwrap(),
            RemoteSyncDirection::Bidirectional
        );
        assert!(parse_remote_sync_direction("unknown-dir").is_err());

        let policy_blocked = EffectivePolicyDto {
            disable_cloud_drives: true,
            disable_ocr: true,
            ..Default::default()
        };
        let cloud_prof = RemoteProfile {
            protocol: RemoteProtocol::OneDrive,
            ..Default::default()
        };
        let sftp_prof = RemoteProfile {
            protocol: RemoteProtocol::Sftp,
            ..Default::default()
        };
        assert!(ensure_remote_protocol_allowed(&cloud_prof, &policy_blocked).is_err());
        assert!(ensure_remote_protocol_allowed(&sftp_prof, &policy_blocked).is_ok());

        let ocr_req = TextReadDocumentOptionsDto {
            enable_ocr_fallback: true,
            ..Default::default()
        };
        assert!(build_document_extract_options(None, Some(&ocr_req), &policy_blocked).is_err());
        let rich_req = TextReadDocumentOptionsDto {
            include_formatting: true,
            include_media_manifest: true,
            ..Default::default()
        };
        let (doc_opts, active) =
            build_document_extract_options(None, Some(&rich_req), &policy_blocked).unwrap();
        assert!(active);
        assert!(doc_opts.include_formatting);
        assert!(doc_opts.include_media_manifest);
        assert!(!doc_opts.enable_ocr_fallback);
    }

    #[test]
    fn validates_https_urls_strictly() {
        assert!(
            validate_https_url("https://fwpt.cn/cleardiff.html#download").is_ok()
        );
        assert!(validate_https_url("  https://fwpt.cn/downloads/cleardiff/latest.json  ").is_ok());
        assert!(validate_https_url("http://fwpt.cn/cleardiff.html").is_err());
        assert!(validate_https_url("file:///etc/passwd").is_err());
        assert!(validate_https_url("javascript:alert(1)").is_err());
        assert!(validate_https_url("https://fwpt.cn/a b").is_err());
        assert!(validate_https_url("https://fwpt.cn/a;calc").is_err());
        assert!(validate_https_url("https://fwpt.cn/a|calc").is_err());
        assert!(validate_https_url("https://good.com@evil.com/x").is_err());
        assert!(validate_https_url("https://localhost/foo").is_err());
        assert!(validate_https_url("https://").is_err());
    }

    #[test]
    fn validates_virtual_rel_paths() {
        assert_eq!(
            validate_virtual_rel_path("src/main.rs").unwrap(),
            "src/main.rs"
        );
        // Preserves leading/trailing spaces in filenames
        assert_eq!(
            validate_virtual_rel_path("dir/ spaced name.txt").unwrap(),
            "dir/ spaced name.txt"
        );
        assert!(validate_virtual_rel_path(".GIT/config").is_err());
        assert!(validate_virtual_rel_path("sub/.git/hooks").is_err());
        assert!(validate_virtual_rel_path("../secret").is_err());
        assert!(validate_virtual_rel_path("/etc/passwd").is_err());
        #[cfg(windows)]
        assert!(validate_virtual_rel_path("D:secret.txt").is_err());
    }

    #[test]
    fn distinguishes_archives_from_plain_bang_dirs() {
        assert!(is_virtual_archive_path("C:/work!/notes.txt").is_none());
        assert_eq!(
            is_virtual_archive_path("C:/tmp/bundle.zip!/src/a.rs"),
            Some(("C:/tmp/bundle.zip", "src/a.rs"))
        );
        assert_eq!(
            is_virtual_archive_path("/tmp/app.tar.gz!/README.md"),
            Some(("/tmp/app.tar.gz", "README.md"))
        );
    }

    #[test]
    fn report_output_rejects_virtual_paths_and_document_formats() {
        assert!(validate_report_output_path("git::/repo::HEAD::report.html").is_err());
        assert!(validate_report_output_path("C:/tmp/bundle.zip!/report.html").is_err());
        assert!(validate_report_output_path("contract.docx").is_err());
        assert!(validate_report_output_path("spec.PDF").is_err());
        assert!(validate_report_output_path("deck.pptx").is_err());
        assert!(validate_report_output_path("memo.rtf").is_err());
        assert!(validate_report_output_path("notes.odt").is_err());
        assert!(validate_report_output_path("report.html").is_ok());
        assert!(validate_report_output_path("diff.patch").is_ok());
        assert!(validate_report_output_path("summary.csv").is_ok());
    }

    #[test]
    fn validates_oauth_authorize_urls_and_writable_zip_paths() {
        assert!(validate_oauth_authorize_url(
            "https://login.microsoftonline.com/common/oauth2/v2.0/authorize?client_id=abc&state=xyz"
        )
        .is_ok());
        assert!(validate_oauth_authorize_url("http://127.0.0.1:43210/authorize?state=1").is_ok());
        assert!(validate_oauth_authorize_url("http://127.0.0.1/authorize").is_ok());
        assert!(validate_oauth_authorize_url("http://127.0.0.1.evil.com/auth").is_err());
        assert!(validate_oauth_authorize_url("http://evil.example.com/auth").is_err());
        assert!(validate_oauth_authorize_url("javascript:alert(1)").is_err());
        assert!(validate_oauth_authorize_url("https://good@evil.com/auth").is_err());
        assert!(validate_oauth_authorize_url("https://accounts.google.com/auth;calc").is_err());

        assert_eq!(
            split_writable_archive_virtual_path("C:/tmp/app.zip!/src/main.ts"),
            Some(("C:/tmp/app.zip", "src/main.ts"))
        );
        assert_eq!(
            split_writable_archive_virtual_path("/opt/service.jar!/META-INF/MANIFEST.MF"),
            Some(("/opt/service.jar", "META-INF/MANIFEST.MF"))
        );
        assert_eq!(
            split_writable_archive_virtual_path("/opt/web.war!/WEB-INF/web.xml"),
            Some(("/opt/web.war", "WEB-INF/web.xml"))
        );
        assert_eq!(
            split_writable_archive_virtual_path("pkg.tar!/a.txt"),
            Some(("pkg.tar", "a.txt"))
        );
        assert_eq!(
            split_writable_archive_virtual_path("pkg.tar.gz!/a.txt"),
            Some(("pkg.tar.gz", "a.txt"))
        );
        assert_eq!(
            split_writable_archive_virtual_path("pkg.tgz!/a.txt"),
            Some(("pkg.tgz", "a.txt"))
        );
        assert_eq!(
            split_writable_archive_virtual_path("bundle.7z!/dir/a.txt"),
            Some(("bundle.7z", "dir/a.txt"))
        );
        // Nested archives and read-only formats remain non-writable via save_text_file_cmd
        assert!(split_writable_archive_virtual_path("outer.zip!/inner.zip!/a.txt").is_none());
        assert!(split_writable_archive_virtual_path("pkg.rar!/a.txt").is_none());
        assert!(split_writable_archive_virtual_path("pkg.tar.xz!/a.txt").is_none());

        // TextFileDto flattens TextFileDocument cleanly with optional camelCase convertedByRule
        let dto = TextFileDto {
            document: TextFileDocument {
                path: "/tmp/nb.ipynb".into(),
                file_name: "nb.ipynb".into(),
                content: "# %% [code]\nprint(1)\n".into(),
                encoding: "UTF-8".into(),
                has_bom: false,
                line_ending: "LF".into(),
                byte_size: 42,
                line_count: 2,
                language: "python".into(),
                is_binary: false,
                read_only: true,
                modified_ms: None,
                source_format: "builtin-ipynb".into(),
                extraction_note: String::new(),
            },
            converted_by_rule: Some("Jupyter Notebook (.ipynb)".into()),
        };
        let json = serde_json::to_value(&dto).unwrap();
        assert_eq!(json["fileName"], "nb.ipynb");
        assert_eq!(json["readOnly"], true);
        assert_eq!(json["convertedByRule"], "Jupyter Notebook (.ipynb)");
        let plain: TextFileDto = TextFileDto::from(dto.document);
        let plain_json = serde_json::to_value(&plain).unwrap();
        assert!(plain_json.get("convertedByRule").is_none());
    }

    #[test]
    fn converts_text_diff_to_docx_redline_paragraphs_and_validates_detached_payload() {
        let opts = cleardiff_diff::TextDiffOptions {
            compute_inline: true,
            ..Default::default()
        };
        let diff = cleardiff_diff::diff_texts(
            "same line\nold value here\nremoved line",
            "same line\nnew value here\nadded line",
            &opts,
        );
        let paras = super::diff_result_to_docx_redline_paragraphs(&diff);
        assert!(paras.len() >= 3);
        assert_eq!(paras[0].runs[0].kind, "equal");
        assert_eq!(paras[0].runs[0].text, "same line");
        let has_del = paras
            .iter()
            .any(|p| p.runs.iter().any(|r| r.kind == "delete" && r.text.contains("old")));
        let has_ins = paras
            .iter()
            .any(|p| p.runs.iter().any(|r| r.kind == "insert" && r.text.contains("new")));
        assert!(has_del && has_ins, "expected inline delete/insert runs: {paras:?}");

        assert!(super::validate_detached_session_payload(r#"{"kind":"textCompare"}"#).is_ok());
        assert!(super::validate_detached_session_payload("").is_err());
        assert!(super::validate_detached_session_payload("{not-json").is_err());
        let oversized = format!(r#"{{"blob":"{}"}}"#, "x".repeat(65 * 1024));
        assert!(super::validate_detached_session_payload(&oversized).is_err());
    }
}
