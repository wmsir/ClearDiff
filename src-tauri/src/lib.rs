pub mod cli;
pub mod commands;
pub mod demo;
pub mod shell_integration;
pub mod watcher;

use std::path::{Path, PathBuf};
use tauri::Manager;

use commands::{AppState, CliLaunchArgs};

fn is_dir_writable(dir: &Path) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(".cleardiff_write_probe");
    if std::fs::write(&probe, b"ok").is_ok() {
        let _ = std::fs::remove_file(&probe);
        true
    } else {
        false
    }
}

#[cfg(target_os = "macos")]
fn is_restricted_macos_bundle_parent(bundle_parent: &Path) -> bool {
    let norm = bundle_parent.to_string_lossy().replace('\\', "/");
    norm == "/Applications"
        || norm.starts_with("/Applications/")
        || norm == "/System"
        || norm.starts_with("/System/")
        || norm == "/Library"
        || norm.starts_with("/Library/")
        || norm == "/usr"
        || norm.starts_with("/usr/")
        || norm == "/Volumes"
        || norm.starts_with("/Volumes/")
        || norm.contains("/AppTranslocation/")
}

#[cfg(target_os = "macos")]
fn resolve_macos_bundle_parent(exe_dir: &Path) -> Option<PathBuf> {
    let is_macos_dir = exe_dir
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("MacOS"));
    if !is_macos_dir {
        return None;
    }
    let contents_dir = exe_dir.parent()?;
    let is_contents_dir = contents_dir
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("Contents"));
    if !is_contents_dir {
        return None;
    }
    let app_bundle = contents_dir.parent()?;
    let is_app_bundle = app_bundle
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.to_ascii_lowercase().ends_with(".app"));
    if !is_app_bundle {
        return None;
    }
    app_bundle.parent().map(Path::to_path_buf)
}

#[cfg(target_os = "macos")]
fn build_macos_menu<R: tauri::Runtime>(
    app_handle: &tauri::AppHandle<R>,
) -> tauri::Result<tauri::menu::Menu<R>> {
    use tauri::menu::{AboutMetadata, Menu, PredefinedMenuItem, Submenu, WINDOW_SUBMENU_ID};

    let pkg_info = app_handle.package_info();
    let config = app_handle.config();
    let about_metadata = AboutMetadata {
        name: Some(pkg_info.name.clone()),
        version: Some(pkg_info.version.to_string()),
        copyright: config.bundle.copyright.clone(),
        authors: config.bundle.publisher.clone().map(|p| vec![p]),
        ..Default::default()
    };

    let app_menu = Submenu::with_items(
        app_handle,
        pkg_info.name.clone(),
        true,
        &[
            &PredefinedMenuItem::about(app_handle, None, Some(about_metadata))?,
            &PredefinedMenuItem::separator(app_handle)?,
            &PredefinedMenuItem::services(app_handle, None)?,
            &PredefinedMenuItem::separator(app_handle)?,
            &PredefinedMenuItem::hide(app_handle, None)?,
            &PredefinedMenuItem::hide_others(app_handle, None)?,
            &PredefinedMenuItem::separator(app_handle)?,
            &PredefinedMenuItem::quit(app_handle, None)?,
        ],
    )?;

    let edit_menu = Submenu::with_items(
        app_handle,
        "Edit",
        true,
        &[
            &PredefinedMenuItem::undo(app_handle, None)?,
            &PredefinedMenuItem::redo(app_handle, None)?,
            &PredefinedMenuItem::separator(app_handle)?,
            &PredefinedMenuItem::cut(app_handle, None)?,
            &PredefinedMenuItem::copy(app_handle, None)?,
            &PredefinedMenuItem::paste(app_handle, None)?,
            &PredefinedMenuItem::select_all(app_handle, None)?,
        ],
    )?;

    let view_menu = Submenu::with_items(
        app_handle,
        "View",
        true,
        &[&PredefinedMenuItem::fullscreen(app_handle, None)?],
    )?;

    // Omit close_window so Cmd+W closes the active diff tab instead of the entire app window.
    let window_menu = Submenu::with_id_and_items(
        app_handle,
        WINDOW_SUBMENU_ID,
        "Window",
        true,
        &[
            &PredefinedMenuItem::minimize(app_handle, None)?,
            &PredefinedMenuItem::maximize(app_handle, None)?,
        ],
    )?;

    Menu::with_items(app_handle, &[&app_menu, &edit_menu, &view_menu, &window_menu])
}

fn resolve_workspace_dir(fallback_app_data: &Path) -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            #[cfg(target_os = "macos")]
            {
                if let Some(bundle_parent) = resolve_macos_bundle_parent(exe_dir) {
                    if !is_restricted_macos_bundle_parent(&bundle_parent) {
                        let portable = bundle_parent.join("cleardiff-workspace");
                        if is_dir_writable(&portable) {
                            return portable;
                        }
                    }
                    let _ = std::fs::create_dir_all(fallback_app_data);
                    return fallback_app_data.to_path_buf();
                }
            }
            let portable = exe_dir.join("cleardiff-workspace");
            if exe_dir.join(".cleardiff-portable").is_file() && is_dir_writable(&portable) {
                return portable;
            }
        }
    }
    let _ = std::fs::create_dir_all(fallback_app_data);
    fallback_app_data.to_path_buf()
}

/// Lexically normalizes `.` and `..` segments against `cwd` so relative CLI paths
/// such as `../old/a.ts` pass `validate_path` without requiring the target to exist yet.
fn normalize_cli_path(raw: &str, cwd: Option<&Path>) -> String {
    use std::path::Component;
    let p = Path::new(raw);
    let joined = if p.is_absolute() {
        p.to_path_buf()
    } else if let Some(base) = cwd {
        base.join(p)
    } else {
        p.to_path_buf()
    };
    let mut out = PathBuf::new();
    for comp in joined.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(comp.as_os_str());
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    cleardiff_core::clean_display_path(&out)
}

fn collect_gui_positional_args(args: &[String], cwd: Option<&Path>) -> Vec<String> {
    let mut positional = Vec::new();
    let mut after_double_dash = false;
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if after_double_dash {
            positional.push(normalize_cli_path(a, cwd));
            i += 1;
            continue;
        }
        if a == "--" {
            after_double_dash = true;
            i += 1;
            continue;
        }
        if a.starts_with("-psn_") {
            i += 1;
            continue;
        }
        if a.starts_with("--") {
            // Skip unknown `--flag value` pair if the next arg isn't a flag and isn't an existing path
            if !a.contains('=') {
                if let Some(next) = args.get(i + 1) {
                    let next_path = cwd.map(|c| c.join(next)).unwrap_or_else(|| PathBuf::from(next));
                    if !next.starts_with('-') && !next_path.exists() {
                        i += 2;
                        continue;
                    }
                }
            }
            i += 1;
            continue;
        }
        if a.starts_with('-') {
            // Treat as a filename if it exists on disk (e.g. `-old.txt`), else skip as unknown short flag.
            let cand = cwd.map(|c| c.join(a)).unwrap_or_else(|| PathBuf::from(a));
            if cand.exists() {
                positional.push(normalize_cli_path(a, cwd));
            }
            i += 1;
            continue;
        }
        positional.push(normalize_cli_path(a, cwd));
        i += 1;
    }
    positional
}

fn parse_cli_args() -> Option<CliLaunchArgs> {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let cwd = std::env::current_dir().ok();
    let raw_args = collect_gui_positional_args(&raw, cwd.as_deref());
    if raw_args.len() < 2 {
        return None;
    }
    let left_path = raw_args[0].clone();
    let right_path = raw_args[1].clone();
    let base_path = raw_args.get(2).cloned();
    let output_path = raw_args.get(3).cloned();
    let detected_kind = cleardiff_core::detect_session_kind(
        Path::new(&left_path),
        Path::new(&right_path),
        base_path.as_deref().map(Path::new),
    );
    Some(CliLaunchArgs {
        kind: detected_kind,
        left_path,
        right_path,
        base_path,
        output_path,
    })
}

#[cfg(target_os = "windows")]
fn install_webview2_permission_guard(app: &tauri::App) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_PERMISSION_KIND, COREWEBVIEW2_PERMISSION_KIND_CLIPBOARD_READ,
        COREWEBVIEW2_PERMISSION_STATE_ALLOW, COREWEBVIEW2_PERMISSION_STATE_DENY,
    };
    use webview2_com::{take_pwstr, PermissionRequestedEventHandler};
    use windows_core::PWSTR;

    if let Some(window) = app.get_webview_window("main") {
        let _ = window.with_webview(|webview| unsafe {
            if let Ok(core) = webview.controller().CoreWebView2() {
                let handler = PermissionRequestedEventHandler::create(Box::new(|_sender, args| {
                    if let Some(args) = args {
                        let mut kind = COREWEBVIEW2_PERMISSION_KIND(0);
                        let mut uri_ptr = PWSTR::null();
                        let kind_ok = args.PermissionKind(&mut kind).is_ok();
                        let uri = if args.Uri(&mut uri_ptr).is_ok() {
                            take_pwstr(uri_ptr)
                        } else {
                            String::new()
                        };
                        let lower = uri.to_ascii_lowercase();
                        let matches_origin = |origin: &str| -> bool {
                            lower == origin || lower.starts_with(&format!("{origin}/"))
                        };
                        let is_local_app = matches_origin("http://tauri.localhost")
                            || matches_origin("https://tauri.localhost")
                            || (cfg!(debug_assertions) && matches_origin("http://localhost:1425"));
                        if kind_ok
                            && kind == COREWEBVIEW2_PERMISSION_KIND_CLIPBOARD_READ
                            && is_local_app
                        {
                            let _ = args.SetState(COREWEBVIEW2_PERMISSION_STATE_ALLOW);
                        } else {
                            let _ = args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY);
                        }
                    }
                    Ok(())
                }));
                let mut token = 0i64;
                let _ = core.add_PermissionRequested(&handler, &mut token);
            }
        });
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Dispatch OS context-menu verbs before headless CLI parsing so paths named `-o` or `--report=...`
    // passed via right-click `--shell-compare` never trigger headless mode.
    let cli_launch = match shell_integration::handle_shell_cli_early() {
        shell_integration::ShellEarlyAction::Exit(code) => std::process::exit(code),
        shell_integration::ShellEarlyAction::LaunchGui(args) => Some(args),
        shell_integration::ShellEarlyAction::Normal => {
            if let Some(exit_code) = cli::try_run_headless() {
                std::process::exit(exit_code);
            }
            let parsed = parse_cli_args();
            if let Some(ref args) = parsed {
                if shell_integration::try_forward_compare_to_running_instance(args) {
                    std::process::exit(0);
                }
            }
            parsed
        }
    };

    let app = tauri::Builder::default()
        .enable_macos_default_menu(false)
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            {
                if let Ok(menu) = build_macos_menu(app.handle()) {
                    let _ = app.set_menu(menu);
                }
            }
            #[cfg(target_os = "windows")]
            install_webview2_permission_guard(app);

            shell_integration::start_instance_ipc_server(app.handle().clone());

            let fallback_app_data = app
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| std::env::temp_dir().join("cleardiff"));
            let workspace_dir = resolve_workspace_dir(&fallback_app_data);
            let _ = std::fs::create_dir_all(workspace_dir.join("reports"));
            app.manage(AppState::new(workspace_dir, cli_launch));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_app_info_cmd,
            commands::get_cli_launch_args_cmd,
            commands::read_clipboard_text_cmd,
            commands::write_clipboard_text_cmd,
            commands::get_shell_integration_status_cmd,
            commands::register_shell_integration_cmd,
            commands::unregister_shell_integration_cmd,
            commands::pick_file_cmd,
            commands::pick_folder_cmd,
            commands::save_file_dialog_cmd,
            commands::reveal_in_explorer_cmd,
            commands::open_external_url_cmd,
            commands::watch_active_paths_cmd,
            commands::detect_session_kind_cmd,
            commands::load_session_store_cmd,
            commands::upsert_session_cmd,
            commands::delete_session_cmd,
            commands::record_recent_cmd,
            commands::delete_recent_cmd,
            commands::clear_recents_cmd,
            commands::save_preferences_cmd,
            commands::upsert_filter_preset_cmd,
            commands::delete_filter_preset_cmd,
            commands::ensure_demo_workspace_cmd,
            commands::read_text_file_cmd,
            commands::read_archive_text_entry_cmd,
            commands::save_text_file_cmd,
            commands::diff_texts_cmd,
            commands::merge_three_way_cmd,
            commands::parse_unified_patch_cmd,
            commands::apply_unified_patch_cmd,
            commands::export_unified_patch_cmd,
            commands::export_text_diff_html_cmd,
            commands::compare_folders_cmd,
            commands::plan_folder_sync_cmd,
            commands::execute_folder_sync_cmd,
            commands::compare_folders_three_way_cmd,
            commands::execute_folder_merge_cmd,
            commands::copy_path_cmd,
            commands::delete_path_cmd,
            commands::touch_path_cmd,
            commands::export_folder_diff_html_cmd,
            commands::compare_table_files_cmd,
            commands::compare_table_texts_cmd,
            commands::save_table_cell_edits_cmd,
            commands::export_table_diff_html_cmd,
            commands::scan_hex_diff_cmd,
            commands::read_hex_page_cmd,
            commands::find_hex_pattern_cmd,
            commands::patch_hex_file_cmd,
            commands::find_next_hex_diff_cmd,
            commands::scan_hex_aligned_cmd,
            commands::read_hex_dual_slice_cmd,
            commands::compare_images_cmd,
            commands::compare_image_metadata_cmd,
            commands::write_report_file_cmd,
            commands::format_structured_text_cmd,
            commands::rename_path_cmd,
            commands::create_dir_path_cmd,
            commands::export_folder_diff_csv_cmd,
            commands::find_duplicate_files_cmd,
            commands::inspect_git_repo_cmd,
            commands::compare_git_refs_cmd,
            commands::compare_git_commit_cmd,
            commands::read_git_file_content_cmd,
            commands::get_git_file_history_cmd,
            commands::get_git_file_blame_cmd,
            commands::read_git_conflict_stages_cmd,
            commands::checkout_git_file_cmd,
            commands::export_git_diff_patch_cmd,
            commands::export_git_diff_html_cmd,
            commands::configure_git_external_tool_cmd,
            commands::find_git_merge_base_cmd,
            commands::compare_git_refs_merge_base_cmd,
            commands::search_git_commits_cmd,
            commands::get_git_status_entries_cmd,
            commands::stage_git_file_cmd,
            commands::unstage_git_file_cmd,
        ])
        .build(tauri::generate_context!())
        .expect("error while building ClearDiff application");

    app.run(|_app_handle, event| {
        if matches!(event, tauri::RunEvent::Exit) {
            shell_integration::cleanup_instance_ipc_file();
            commands::cleanup_virtual_blob_cache();
        }
    });
}
