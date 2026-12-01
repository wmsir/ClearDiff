pub mod commands;
pub mod demo;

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

fn parse_cli_args() -> Option<CliLaunchArgs> {
    let raw_args: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with('-'))
        .collect();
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

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let cli_launch = parse_cli_args();

    tauri::Builder::default()
        .enable_macos_default_menu(false)
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            {
                if let Ok(menu) = build_macos_menu(app.handle()) {
                    let _ = app.set_menu(menu);
                }
            }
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
            commands::pick_file_cmd,
            commands::pick_folder_cmd,
            commands::save_file_dialog_cmd,
            commands::reveal_in_explorer_cmd,
            commands::detect_session_kind_cmd,
            commands::load_session_store_cmd,
            commands::upsert_session_cmd,
            commands::delete_session_cmd,
            commands::record_recent_cmd,
            commands::save_preferences_cmd,
            commands::ensure_demo_workspace_cmd,
            commands::read_text_file_cmd,
            commands::read_archive_text_entry_cmd,
            commands::save_text_file_cmd,
            commands::diff_texts_cmd,
            commands::merge_three_way_cmd,
            commands::export_unified_patch_cmd,
            commands::export_text_diff_html_cmd,
            commands::compare_folders_cmd,
            commands::plan_folder_sync_cmd,
            commands::execute_folder_sync_cmd,
            commands::copy_path_cmd,
            commands::delete_path_cmd,
            commands::touch_path_cmd,
            commands::export_folder_diff_html_cmd,
            commands::compare_table_files_cmd,
            commands::compare_table_texts_cmd,
            commands::scan_hex_diff_cmd,
            commands::read_hex_page_cmd,
            commands::find_hex_pattern_cmd,
            commands::patch_hex_file_cmd,
            commands::compare_images_cmd,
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
        ])
        .run(tauri::generate_context!())
        .expect("error while running ClearDiff application");
}
