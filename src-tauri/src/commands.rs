use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::RwLock;

use cleardiff_core::{
    clean_display_path, decode_bytes, detect_language_from_path, detect_session_kind,
    is_probably_binary, read_text_file, resolve_user_path, write_text_file, AppPreferences,
    SavedSession, SessionKind, SessionStoreData, TextFileDocument, TextFileStats,
};
use cleardiff_diff::{
    diff_texts, export_text_diff_html, export_unified_patch, format_structured_text,
    merge_three_way, TextDiffOptions, TextDiffResult, ThreeWayMergeResult,
};
use cleardiff_fs::{
    compare_folders, copy_path, create_dir_path, delete_path, execute_folder_sync,
    export_folder_diff_csv, export_folder_diff_html, find_duplicate_files, plan_folder_sync,
    read_archive_entry_bytes, rename_path, touch_path, DuplicateGroup, FolderCompareOptions,
    FolderCompareResult, SyncActionItem, SyncExecutionReport, SyncPlan, SyncPreset,
};
use cleardiff_git::{
    checkout_git_file, compare_git_commit, compare_git_refs, configure_git_external_tool,
    export_git_diff_html, export_git_diff_patch, get_git_file_blame, get_git_file_history,
    inspect_git_repo, parse_git_virtual_path, read_git_conflict_stages, read_git_file_content,
    GitBlameLine, GitCommitInfo, GitCompareResult, GitConflictStages, GitRepoInfo,
    GIT_EMPTY_TREE_SHA, REF_INDEX, REF_WORKING_TREE,
};
use cleardiff_hex::{
    find_hex_pattern, patch_hex_file, read_hex_page, scan_hex_diff, HexBytePatch, HexPageResult,
    HexScanSummary,
};
use cleardiff_media::{compare_images, ImageCompareResult};
use cleardiff_table::{
    compare_table_files, compare_tables, load_table_from_text, TableCompareOptions,
    TableCompareResult,
};
use serde::{Deserialize, Serialize};
use tauri::State;
use tauri_plugin_dialog::DialogExt;

use crate::demo::{ensure_demo_workspace, DemoPathsDto};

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
}

pub struct AppState {
    pub workspace_dir: PathBuf,
    pub store: RwLock<SessionStoreData>,
    pub cli_launch: RwLock<Option<CliLaunchArgs>>,
}

impl AppState {
    pub fn new(workspace_dir: PathBuf, cli_launch: Option<CliLaunchArgs>) -> Self {
        let store = SessionStoreData::load(&workspace_dir);
        Self {
            workspace_dir,
            store: RwLock::new(store),
            cli_launch: RwLock::new(cli_launch),
        }
    }
}

fn map_err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

static GIT_BLOB_TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct MaterializedPath {
    path: PathBuf,
    temp_file: bool,
}

impl MaterializedPath {
    fn as_path(&self) -> &Path {
        &self.path
    }
}

impl Drop for MaterializedPath {
    fn drop(&mut self) {
        if self.temp_file {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

fn materialize_maybe_git_path(
    raw: &str,
    allow_missing_as_empty: bool,
) -> cleardiff_core::CoreResult<MaterializedPath> {
    if let Some((repo, git_ref, rel)) = parse_git_virtual_path(raw) {
        let repo_root = resolve_user_path(repo)?;
        let ref_trimmed = git_ref.trim();
        let rel_norm = rel.trim().replace('\\', "/");
        if ref_trimmed.is_empty()
            || ref_trimmed.starts_with('-')
            || ref_trimmed
                .chars()
                .any(|c| c.is_control() || c.is_whitespace())
            || rel_norm.is_empty()
            || rel_norm.starts_with('/')
            || rel_norm.contains('\0')
            || rel_norm.split('/').any(|s| s == ".." || s.is_empty())
        {
            return Err(cleardiff_core::CoreError::InvalidInput(format!(
                "无效的 Git 虚拟路径 / Invalid Git virtual path: {raw}"
            )));
        }

        if ref_trimmed == REF_WORKING_TREE {
            let mut disk_path = repo_root.clone();
            for seg in rel_norm.split('/') {
                disk_path.push(seg);
            }
            if disk_path.is_file() {
                return Ok(MaterializedPath {
                    path: disk_path,
                    temp_file: false,
                });
            }
            if !allow_missing_as_empty {
                return Err(cleardiff_core::CoreError::NotFound(format!(
                    "工作区中不存在文件 / File not found in working tree: {rel_norm}"
                )));
            }
        }

        let bytes = if ref_trimmed == GIT_EMPTY_TREE_SHA || ref_trimmed == REF_WORKING_TREE {
            if !allow_missing_as_empty {
                return Err(cleardiff_core::CoreError::NotFound(format!(
                    "Git 版本 '{ref_trimmed}' 中不存在文件 / File absent in Git ref '{ref_trimmed}': {rel_norm}"
                )));
            }
            Vec::new()
        } else {
            let spec = if ref_trimmed == REF_INDEX {
                format!(":{rel_norm}")
            } else {
                format!("{ref_trimmed}:{rel_norm}")
            };
            let mut cmd = std::process::Command::new("git");
            cmd.current_dir(&repo_root)
                .env("GIT_TERMINAL_PROMPT", "0")
                .args(["show", spec.as_str()]);
            #[cfg(target_os = "windows")]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                cmd.creation_flags(CREATE_NO_WINDOW);
            }
            let output = cmd.output()?;
            if output.status.success() {
                output.stdout
            } else if allow_missing_as_empty {
                Vec::new()
            } else {
                return Err(cleardiff_core::CoreError::NotFound(format!(
                    "Git 版本 '{ref_trimmed}' 中不存在文件 / File not found in Git ref '{ref_trimmed}': {rel_norm}"
                )));
            }
        };

        let seq = GIT_BLOB_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let ext = Path::new(&rel_norm)
            .extension()
            .and_then(|e| e.to_str())
            .filter(|e| e.len() <= 12 && e.chars().all(|c| c.is_ascii_alphanumeric()))
            .unwrap_or("bin");
        let tmp_path = std::env::temp_dir().join(format!(
            "cleardiff_git_blob_{}_{}.{ext}",
            std::process::id(),
            seq
        ));
        std::fs::write(&tmp_path, bytes)?;
        return Ok(MaterializedPath {
            path: tmp_path,
            temp_file: true,
        });
    }

    Ok(MaterializedPath {
        path: resolve_user_path(raw)?,
        temp_file: false,
    })
}

#[tauri::command]
pub fn get_app_info_cmd(state: State<'_, AppState>) -> AppInfoDto {
    AppInfoDto {
        version: env!("CARGO_PKG_VERSION").to_string(),
        platform: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        workspace_dir: clean_display_path(&state.workspace_dir),
    }
}

#[tauri::command]
pub fn get_cli_launch_args_cmd(state: State<'_, AppState>) -> Option<CliLaunchArgs> {
    state.cli_launch.write().ok().and_then(|mut g| g.take())
}

#[tauri::command]
pub async fn pick_file_cmd(
    app: tauri::AppHandle,
    title: Option<String>,
    filter_name: Option<String>,
    extensions: Option<Vec<String>>,
) -> Result<Option<String>, String> {
    let mut builder = app.dialog().file();
    if let Some(t) = title {
        builder = builder.set_title(t);
    }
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
    Ok(picked.map(|p| clean_display_path(&p)))
}

#[tauri::command]
pub async fn pick_folder_cmd(
    app: tauri::AppHandle,
    title: Option<String>,
) -> Result<Option<String>, String> {
    let mut builder = app.dialog().file();
    if let Some(t) = title {
        builder = builder.set_title(t);
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    builder.pick_folder(move |p| {
        let _ = tx.send(p.and_then(|fp| fp.into_path().ok()));
    });
    let picked = rx.await.map_err(map_err)?;
    Ok(picked.map(|p| clean_display_path(&p)))
}

#[tauri::command]
pub async fn save_file_dialog_cmd(
    app: tauri::AppHandle,
    title: Option<String>,
    default_name: Option<String>,
    filter_name: Option<String>,
    extensions: Option<Vec<String>>,
) -> Result<Option<String>, String> {
    let mut builder = app.dialog().file();
    if let Some(t) = title {
        builder = builder.set_title(t);
    }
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
    Ok(picked.map(|p| clean_display_path(&p)))
}

#[tauri::command]
pub fn reveal_in_explorer_cmd(path: String) -> Result<(), String> {
    let resolved = resolve_user_path(&path).map_err(map_err)?;
    #[cfg(target_os = "windows")]
    {
        if resolved.is_file() {
            let arg = format!("/select,{}", resolved.display());
            std::process::Command::new("explorer")
                .arg(arg)
                .spawn()
                .map_err(map_err)?;
        } else {
            std::process::Command::new("explorer")
                .arg(&resolved)
                .spawn()
                .map_err(map_err)?;
        }
    }
    #[cfg(target_os = "macos")]
    {
        if resolved.is_file() {
            std::process::Command::new("open")
                .arg("-R")
                .arg(&resolved)
                .spawn()
                .map_err(map_err)?;
        } else {
            std::process::Command::new("open")
                .arg(&resolved)
                .spawn()
                .map_err(map_err)?;
        }
    }
    #[cfg(target_os = "linux")]
    {
        let dir = if resolved.is_file() {
            resolved.parent().unwrap_or(&resolved)
        } else {
            &resolved
        };
        std::process::Command::new("xdg-open")
            .arg(dir)
            .spawn()
            .map_err(map_err)?;
    }
    Ok(())
}

#[tauri::command]
pub fn detect_session_kind_cmd(
    left_path: String,
    right_path: String,
    base_path: Option<String>,
) -> SessionKind {
    detect_session_kind(
        Path::new(&left_path),
        Path::new(&right_path),
        base_path.as_deref().map(Path::new),
    )
}

#[tauri::command]
pub fn load_session_store_cmd(state: State<'_, AppState>) -> Result<SessionStoreData, String> {
    let guard = state.store.read().map_err(map_err)?;
    Ok(guard.clone())
}

#[tauri::command]
pub fn upsert_session_cmd(
    state: State<'_, AppState>,
    session: SavedSession,
) -> Result<SavedSession, String> {
    let mut guard = state.store.write().map_err(map_err)?;
    let saved = guard.upsert_session(session);
    guard.save(&state.workspace_dir).map_err(map_err)?;
    Ok(saved)
}

#[tauri::command]
pub fn delete_session_cmd(state: State<'_, AppState>, id: String) -> Result<bool, String> {
    let mut guard = state.store.write().map_err(map_err)?;
    let removed = guard.delete_session(&id);
    guard.save(&state.workspace_dir).map_err(map_err)?;
    Ok(removed)
}

#[tauri::command]
pub fn record_recent_cmd(
    state: State<'_, AppState>,
    kind: SessionKind,
    left_path: String,
    right_path: String,
    base_path: Option<String>,
) -> Result<SessionStoreData, String> {
    let mut guard = state.store.write().map_err(map_err)?;
    guard.record_recent(kind, left_path, right_path, base_path);
    guard.save(&state.workspace_dir).map_err(map_err)?;
    Ok(guard.clone())
}

#[tauri::command]
pub fn save_preferences_cmd(
    state: State<'_, AppState>,
    preferences: AppPreferences,
) -> Result<AppPreferences, String> {
    let mut guard = state.store.write().map_err(map_err)?;
    guard.preferences = preferences.clone();
    guard.save(&state.workspace_dir).map_err(map_err)?;
    Ok(preferences)
}

#[tauri::command]
pub async fn ensure_demo_workspace_cmd(state: State<'_, AppState>) -> Result<DemoPathsDto, String> {
    let ws = state.workspace_dir.clone();
    tokio::task::spawn_blocking(move || ensure_demo_workspace(&ws))
        .await
        .map_err(map_err)?
        .map_err(map_err)
}

#[tauri::command]
pub async fn read_text_file_cmd(
    path: String,
    encoding_override: Option<String>,
) -> Result<TextFileDocument, String> {
    tokio::task::spawn_blocking(move || {
        // Support virtual Git blob paths formatted as `git::<repo>::<ref>::<rel_path>`
        if let Some((repo, git_ref, rel)) = parse_git_virtual_path(&path) {
            return read_git_file_content(Path::new(repo), git_ref, rel);
        }
        // Support virtual archive paths formatted as `archive.zip!/inner/path.txt`
        if let Some((arch, inner)) = path.split_once("!/") {
            let arch_path = resolve_user_path(arch)?;
            let raw = read_archive_entry_bytes(&arch_path, inner)?;
            let is_binary = is_probably_binary(&raw);
            let (content, encoding, has_bom, line_ending) =
                decode_bytes(&raw, encoding_override.as_deref());
            let line_count = if content.is_empty() {
                0
            } else {
                content.split('\n').count()
            };
            let file_name = inner.rsplit('/').next().unwrap_or(inner).to_string();
            return Ok(TextFileDocument {
                language: detect_language_from_path(inner),
                path,
                file_name,
                content,
                encoding,
                has_bom,
                line_ending: line_ending.as_str().to_string(),
                byte_size: raw.len() as u64,
                line_count,
                is_binary,
                read_only: true,
                modified_ms: None,
            });
        }
        let resolved = resolve_user_path(&path)?;
        read_text_file(&resolved, encoding_override.as_deref())
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn read_archive_text_entry_cmd(
    archive_path: String,
    entry_rel: String,
    encoding_override: Option<String>,
) -> Result<TextFileDocument, String> {
    let combined = format!("{archive_path}!/{entry_rel}");
    read_text_file_cmd(combined, encoding_override).await
}

#[tauri::command]
pub async fn save_text_file_cmd(
    path: String,
    content: String,
    encoding: String,
    line_ending: String,
    with_bom: bool,
) -> Result<TextFileStats, String> {
    tokio::task::spawn_blocking(move || {
        if parse_git_virtual_path(&path).is_some() || path.contains("!/") {
            return Err(cleardiff_core::CoreError::PermissionDenied(
                "无法直接覆盖只读虚拟路径（Git 历史版本或压缩包条目），请使用另存为 / Cannot overwrite read-only virtual path".into(),
            ));
        }
        let resolved = resolve_user_path(&path)?;
        write_text_file(&resolved, &content, &encoding, &line_ending, with_bom)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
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
) -> Result<ThreeWayMergeResult, String> {
    tokio::task::spawn_blocking(move || merge_three_way(&left, &base, &right))
        .await
        .map_err(map_err)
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
pub async fn export_text_diff_html_cmd(
    title: String,
    left_label: String,
    right_label: String,
    left: String,
    right: String,
    options: Option<TextDiffOptions>,
) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        let opts = options.unwrap_or_default();
        let diff = diff_texts(&left, &right, &opts);
        export_text_diff_html(&title, &left_label, &right_label, &diff)
    })
    .await
    .map_err(map_err)
}

#[tauri::command]
pub async fn compare_folders_cmd(
    left_root: String,
    right_root: String,
    options: Option<FolderCompareOptions>,
) -> Result<FolderCompareResult, String> {
    tokio::task::spawn_blocking(move || {
        let l = resolve_user_path(&left_root)?;
        let r = resolve_user_path(&right_root)?;
        let opts = options.unwrap_or_default();
        compare_folders(&l, &r, &opts)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn plan_folder_sync_cmd(
    left_root: String,
    right_root: String,
    preset: SyncPreset,
    options: Option<FolderCompareOptions>,
) -> Result<SyncPlan, String> {
    tokio::task::spawn_blocking(move || {
        let l = resolve_user_path(&left_root)?;
        let r = resolve_user_path(&right_root)?;
        let opts = options.unwrap_or_default();
        let cmp = compare_folders(&l, &r, &opts)?;
        Ok::<SyncPlan, cleardiff_core::CoreError>(plan_folder_sync(&cmp, preset))
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn execute_folder_sync_cmd(
    left_root: String,
    right_root: String,
    items: Vec<SyncActionItem>,
) -> Result<SyncExecutionReport, String> {
    tokio::task::spawn_blocking(move || {
        let l = resolve_user_path(&left_root)?;
        let r = resolve_user_path(&right_root)?;
        execute_folder_sync(&l, &r, &items)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn copy_path_cmd(src: String, dst: String) -> Result<u64, String> {
    tokio::task::spawn_blocking(move || {
        let s = resolve_user_path(&src)?;
        let d = resolve_user_path(&dst)?;
        copy_path(&s, &d)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn delete_path_cmd(target: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        let t = resolve_user_path(&target)?;
        delete_path(&t)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn touch_path_cmd(target: String, timestamp_ms: Option<i64>) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        let t = resolve_user_path(&target)?;
        touch_path(&t, timestamp_ms)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn export_folder_diff_html_cmd(
    title: String,
    result: FolderCompareResult,
) -> Result<String, String> {
    tokio::task::spawn_blocking(move || export_folder_diff_html(&title, &result))
        .await
        .map_err(map_err)
}

#[tauri::command]
pub async fn compare_table_files_cmd(
    left_path: String,
    right_path: String,
    options: Option<TableCompareOptions>,
) -> Result<TableCompareResult, String> {
    tokio::task::spawn_blocking(move || {
        let l = resolve_user_path(&left_path)?;
        let r = resolve_user_path(&right_path)?;
        let opts = options.unwrap_or_default();
        compare_table_files(&l, &r, &opts)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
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
        let l = load_table_from_text(&left_text, is_json, opts.delimiter.as_deref(), opts.has_header)?;
        let r = load_table_from_text(&right_text, is_json, opts.delimiter.as_deref(), opts.has_header)?;
        Ok::<TableCompareResult, cleardiff_core::CoreError>(compare_tables(&l, &r, &opts))
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn scan_hex_diff_cmd(
    left_path: String,
    right_path: String,
) -> Result<HexScanSummary, String> {
    tokio::task::spawn_blocking(move || {
        let l = materialize_maybe_git_path(&left_path, true)?;
        let r = materialize_maybe_git_path(&right_path, true)?;
        scan_hex_diff(l.as_path(), r.as_path())
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn read_hex_page_cmd(
    left_path: String,
    right_path: String,
    offset: u64,
    page_size: usize,
) -> Result<HexPageResult, String> {
    tokio::task::spawn_blocking(move || {
        let l = materialize_maybe_git_path(&left_path, true)?;
        let r = materialize_maybe_git_path(&right_path, true)?;
        read_hex_page(l.as_path(), r.as_path(), offset, page_size)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn find_hex_pattern_cmd(
    path: String,
    pattern: Vec<u8>,
    start_offset: u64,
) -> Result<Option<u64>, String> {
    tokio::task::spawn_blocking(move || {
        let p = materialize_maybe_git_path(&path, true)?;
        find_hex_pattern(p.as_path(), &pattern, start_offset)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn patch_hex_file_cmd(path: String, patches: Vec<HexBytePatch>) -> Result<u64, String> {
    tokio::task::spawn_blocking(move || {
        if parse_git_virtual_path(&path).is_some() {
            return Err(cleardiff_core::CoreError::PermissionDenied(
                "无法直接修改只读 Git 历史版本二进制文件 / Cannot patch read-only Git revision blob"
                    .into(),
            ));
        }
        let p = resolve_user_path(&path)?;
        patch_hex_file(&p, &patches)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn compare_images_cmd(
    left_path: String,
    right_path: String,
    tolerance: u8,
    ignore_alpha: bool,
) -> Result<ImageCompareResult, String> {
    tokio::task::spawn_blocking(move || {
        let l = materialize_maybe_git_path(&left_path, false)?;
        let r = materialize_maybe_git_path(&right_path, false)?;
        let mut res = compare_images(l.as_path(), r.as_path(), tolerance, ignore_alpha)?;
        if parse_git_virtual_path(&left_path).is_some() {
            res.left.path = left_path;
        }
        if parse_git_virtual_path(&right_path).is_some() {
            res.right.path = right_path;
        }
        Ok::<ImageCompareResult, cleardiff_core::CoreError>(res)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn write_report_file_cmd(path: String, content: String) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        let p = resolve_user_path(&path)?;
        if let Some(parent) = p.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        std::fs::write(&p, content.as_bytes())?;
        Ok::<String, cleardiff_core::CoreError>(clean_display_path(&p))
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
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
pub async fn rename_path_cmd(src: String, new_name: String) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        let s = resolve_user_path(&src)?;
        rename_path(&s, &new_name)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn create_dir_path_cmd(parent: String, dir_name: String) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        let p = resolve_user_path(&parent)?;
        create_dir_path(&p, &dir_name)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn export_folder_diff_csv_cmd(result: FolderCompareResult) -> Result<String, String> {
    tokio::task::spawn_blocking(move || export_folder_diff_csv(&result))
        .await
        .map_err(map_err)
}

#[tauri::command]
pub async fn find_duplicate_files_cmd(root: String) -> Result<Vec<DuplicateGroup>, String> {
    tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&root)?;
        find_duplicate_files(&r)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn inspect_git_repo_cmd(path: String) -> Result<GitRepoInfo, String> {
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
    tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        compare_git_commit(&r, &commit_hash)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn read_git_file_content_cmd(
    repo_root: String,
    git_ref: String,
    rel_path: String,
) -> Result<TextFileDocument, String> {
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
    repo_root: String,
    source_ref: String,
    rel_path: String,
) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        checkout_git_file(&r, &source_ref, &rel_path)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn export_git_diff_patch_cmd(
    repo_root: String,
    left_ref: String,
    right_ref: String,
) -> Result<String, String> {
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
    repo_root: String,
    result: GitCompareResult,
) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        let r = resolve_user_path(&repo_root)?;
        Ok::<String, cleardiff_core::CoreError>(export_git_diff_html(&r, &result))
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}

#[tauri::command]
pub async fn configure_git_external_tool_cmd(exe_path: Option<String>) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        let resolved_exe = match exe_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(p) => p.to_string(),
            None => {
                let cur = std::env::current_exe()?;
                clean_display_path(&cur)
            }
        };
        configure_git_external_tool(&resolved_exe)
    })
    .await
    .map_err(map_err)?
    .map_err(map_err)
}
