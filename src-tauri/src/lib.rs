pub mod account;
pub mod cli;
pub mod commands;
pub mod credential_store;
pub mod demo;
pub mod diagnostics;
pub mod ide_vcs_integration;
pub mod macos_bookmarks;
pub mod remote_store;
pub mod shell_integration;
pub mod storekit_macos;
pub mod updater;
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

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedWindowState {
    width: u32,
    height: u32,
    x: i32,
    y: i32,
    maximized: bool,
}

fn window_state_path(workspace_dir: &Path) -> PathBuf {
    workspace_dir.join("window_state.json")
}

fn load_window_state(workspace_dir: &Path) -> Option<PersistedWindowState> {
    let raw = std::fs::read_to_string(window_state_path(workspace_dir)).ok()?;
    let state: PersistedWindowState = serde_json::from_str(&raw).ok()?;
    if state.width < 640 || state.height < 420 || state.width > 16384 || state.height > 16384 {
        return None;
    }
    Some(state)
}

fn write_window_state_json(workspace_dir: &Path, state: &PersistedWindowState) {
    if let Ok(json) = serde_json::to_string_pretty(state) {
        let path = window_state_path(workspace_dir);
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

fn capture_window_state(
    window: &tauri::WebviewWindow,
    cached_normal: &std::sync::Mutex<Option<PersistedWindowState>>,
) -> Option<PersistedWindowState> {
    let maximized = window.is_maximized().unwrap_or(false);
    let (width, height, x, y) = if maximized {
        if let Ok(guard) = cached_normal.lock() {
            if let Some(ref p) = *guard {
                (p.width, p.height, p.x, p.y)
            } else {
                let size = window
                    .outer_size()
                    .unwrap_or(tauri::PhysicalSize::new(1360, 860));
                let pos = window
                    .outer_position()
                    .unwrap_or(tauri::PhysicalPosition::new(80, 60));
                (size.width, size.height, pos.x, pos.y)
            }
        } else {
            return None;
        }
    } else {
        let size = window.outer_size().ok()?;
        let pos = window.outer_position().ok()?;
        // Ignore minimized off-screen coordinates (e.g. -32000 on Windows)
        if size.width < 640 || size.height < 420 || pos.x < -10000 || pos.y < -10000 {
            return None;
        }
        let normal = PersistedWindowState {
            width: size.width,
            height: size.height,
            x: pos.x,
            y: pos.y,
            maximized: false,
        };
        if let Ok(mut guard) = cached_normal.lock() {
            *guard = Some(normal);
        }
        (size.width, size.height, pos.x, pos.y)
    };
    Some(PersistedWindowState {
        width,
        height,
        x,
        y,
        maximized,
    })
}

fn save_window_state(
    workspace_dir: &Path,
    window: &tauri::WebviewWindow,
    cached_normal: &std::sync::Mutex<Option<PersistedWindowState>>,
    sync_flush: bool,
) {
    let Some(state) = capture_window_state(window, cached_normal) else {
        return;
    };
    if sync_flush {
        write_window_state_json(workspace_dir, &state);
    } else {
        let dir = workspace_dir.to_path_buf();
        let _ = std::thread::Builder::new()
            .name("cleardiff-winstate".into())
            .spawn(move || write_window_state_json(&dir, &state));
    }
}

fn restore_main_window_state(app: &tauri::App, saved: Option<&PersistedWindowState>) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let Some(saved) = saved else {
        return;
    };
    let monitors = window.available_monitors().unwrap_or_default();
    let visible_on_any = monitors.is_empty()
        || monitors.iter().any(|m| {
            let mp = m.position();
            let ms = m.size();
            let right = mp.x + ms.width as i32;
            let bottom = mp.y + ms.height as i32;
            let wx2 = saved.x + saved.width as i32;
            let wy2 = saved.y + saved.height as i32;
            wx2 > mp.x + 80 && saved.x < right - 80 && wy2 > mp.y + 80 && saved.y < bottom - 80
        });
    let _ = window.set_size(tauri::Size::Physical(tauri::PhysicalSize::new(
        saved.width,
        saved.height,
    )));
    if visible_on_any {
        let _ = window.set_position(tauri::Position::Physical(tauri::PhysicalPosition::new(
            saved.x, saved.y,
        )));
    }
    if saved.maximized {
        let _ = window.maximize();
    }
}

#[cfg(target_os = "macos")]
fn resolve_macos_menu_locale(pref_locale: &str) -> &'static str {
    cleardiff_core::resolve_report_locale(pref_locale)
}

#[cfg(target_os = "macos")]
struct MacMenuLabels {
    preferences: &'static str,
    file: &'static str,
    new_compare: &'static str,
    compare_clipboard: &'static str,
    close_tab: &'static str,
    edit: &'static str,
    view: &'static str,
    command_palette: &'static str,
    zoom_in: &'static str,
    zoom_out: &'static str,
    zoom_reset: &'static str,
    window: &'static str,
    help: &'static str,
    shortcuts: &'static str,
    about_dialog: &'static str,
}

#[cfg(target_os = "macos")]
fn mac_menu_labels(loc: &str) -> MacMenuLabels {
    match loc {
        "zh-CN" => MacMenuLabels {
            preferences: "偏好设置…",
            file: "文件",
            new_compare: "新建对比",
            compare_clipboard: "剪贴板快速对比",
            close_tab: "关闭当前标签页",
            edit: "编辑",
            view: "视图",
            command_palette: "命令面板…",
            zoom_in: "放大字体",
            zoom_out: "缩小字体",
            zoom_reset: "重置字体大小",
            window: "窗口",
            help: "帮助",
            shortcuts: "快捷键一览",
            about_dialog: "关于明镜比对 ClearDiff",
        },
        "zh-TW" => MacMenuLabels {
            preferences: "偏好設定…",
            file: "檔案",
            new_compare: "新增比對",
            compare_clipboard: "剪貼簿快速比對",
            close_tab: "關閉目前分頁",
            edit: "編輯",
            view: "檢視",
            command_palette: "命令面板…",
            zoom_in: "放大字體",
            zoom_out: "縮小字體",
            zoom_reset: "重設字體大小",
            window: "視窗",
            help: "說明",
            shortcuts: "快捷鍵一覽",
            about_dialog: "關於 ClearDiff",
        },
        "es-ES" => MacMenuLabels {
            preferences: "Ajustes…",
            file: "Archivo",
            new_compare: "Nueva comparación",
            compare_clipboard: "Comparar portapapeles",
            close_tab: "Cerrar pestaña",
            edit: "Edición",
            view: "Visualización",
            command_palette: "Paleta de comandos…",
            zoom_in: "Aumentar tamaño de fuente",
            zoom_out: "Reducir tamaño de fuente",
            zoom_reset: "Restablecer tamaño de fuente",
            window: "Ventana",
            help: "Ayuda",
            shortcuts: "Atajos de teclado",
            about_dialog: "Acerca de ClearDiff",
        },
        "fr-FR" => MacMenuLabels {
            preferences: "Réglages…",
            file: "Fichier",
            new_compare: "Nouvelle comparaison",
            compare_clipboard: "Comparer le presse-papiers",
            close_tab: "Fermer l'onglet",
            edit: "Édition",
            view: "Présentation",
            command_palette: "Palette de commandes…",
            zoom_in: "Agrandir la police",
            zoom_out: "Réduire la police",
            zoom_reset: "Taille réelle",
            window: "Fenêtre",
            help: "Aide",
            shortcuts: "Raccourcis clavier",
            about_dialog: "À propos de ClearDiff",
        },
        "pt-BR" => MacMenuLabels {
            preferences: "Ajustes…",
            file: "Arquivo",
            new_compare: "Nova comparação",
            compare_clipboard: "Comparar área de transferência",
            close_tab: "Fechar aba",
            edit: "Editar",
            view: "Visualizar",
            command_palette: "Paleta de comandos…",
            zoom_in: "Aumentar fonte",
            zoom_out: "Diminuir fonte",
            zoom_reset: "Tamanho padrão",
            window: "Janela",
            help: "Ajuda",
            shortcuts: "Atalhos de teclado",
            about_dialog: "Sobre o ClearDiff",
        },
        "ru-RU" => MacMenuLabels {
            preferences: "Настройки…",
            file: "Файл",
            new_compare: "Новое сравнение",
            compare_clipboard: "Сравнить буфер обмена",
            close_tab: "Закрыть вкладку",
            edit: "Правка",
            view: "Вид",
            command_palette: "Палитра команд…",
            zoom_in: "Увеличить шрифт",
            zoom_out: "Уменьшить шрифт",
            zoom_reset: "Сбросить масштаб",
            window: "Окно",
            help: "Справка",
            shortcuts: "Сочетания клавиш",
            about_dialog: "О ClearDiff",
        },
        "ar-SA" => MacMenuLabels {
            preferences: "الإعدادات…",
            file: "ملف",
            new_compare: "مقارنة جديدة",
            compare_clipboard: "مقارنة الحافظة",
            close_tab: "إغلاق علامة التبويب",
            edit: "تحرير",
            view: "عرض",
            command_palette: "لوحة الأوامر…",
            zoom_in: "تكبير الخط",
            zoom_out: "تصغير الخط",
            zoom_reset: "الحجم الفعلي",
            window: "نافذة",
            help: "مساعدة",
            shortcuts: "اختصارات لوحة المفاتيح",
            about_dialog: "حول ClearDiff",
        },
        "hi-IN" => MacMenuLabels {
            preferences: "सेटिंग्स…",
            file: "फ़ाइल",
            new_compare: "नई तुलना",
            compare_clipboard: "क्लिपबोर्ड तुलना",
            close_tab: "टैब बंद करें",
            edit: "संपादित करें",
            view: "दृश्य",
            command_palette: "कमांड पैलेट…",
            zoom_in: "फ़ॉन्ट बड़ा करें",
            zoom_out: "फ़ॉन्ट छोटा करें",
            zoom_reset: "डिफ़ॉल्ट आकार",
            window: "विंडो",
            help: "सहायता",
            shortcuts: "कीबोर्ड शॉर्टकट",
            about_dialog: "ClearDiff के बारे में",
        },
        "bn-BD" => MacMenuLabels {
            preferences: "সেটিংস…",
            file: "ফাইল",
            new_compare: "নতুন তুলনা",
            compare_clipboard: "ক্লিপবোর্ড তুলনা",
            close_tab: "ট্যাব বন্ধ করুন",
            edit: "সম্পাদনা",
            view: "দৃশ্য",
            command_palette: "কমান্ড প্যালেট…",
            zoom_in: "ফন্ট বড় করুন",
            zoom_out: "ফন্ট ছোট করুন",
            zoom_reset: "আসল আকার",
            window: "উইন্ডো",
            help: "সাহায্য",
            shortcuts: "কীবোর্ড শর্টকাট",
            about_dialog: "ClearDiff সম্পর্কে",
        },
        "id-ID" => MacMenuLabels {
            preferences: "Pengaturan…",
            file: "Berkas",
            new_compare: "Perbandingan Baru",
            compare_clipboard: "Bandingkan Papan Klip",
            close_tab: "Tutup Tab",
            edit: "Sunting",
            view: "Tampilan",
            command_palette: "Palet Perintah…",
            zoom_in: "Perbesar Font",
            zoom_out: "Perkecil Font",
            zoom_reset: "Ukuran Normal",
            window: "Jendela",
            help: "Bantuan",
            shortcuts: "Pintasan Keyboard",
            about_dialog: "Tentang ClearDiff",
        },
        _ => MacMenuLabels {
            preferences: "Settings…",
            file: "File",
            new_compare: "New Comparison",
            compare_clipboard: "Compare Clipboard",
            close_tab: "Close Tab",
            edit: "Edit",
            view: "View",
            command_palette: "Command Palette…",
            zoom_in: "Zoom In",
            zoom_out: "Zoom Out",
            zoom_reset: "Actual Size",
            window: "Window",
            help: "Help",
            shortcuts: "Keyboard Shortcuts",
            about_dialog: "About ClearDiff",
        },
    }
}

#[cfg(target_os = "macos")]
fn build_macos_menu<R: tauri::Runtime>(
    app_handle: &tauri::AppHandle<R>,
    pref_locale: &str,
) -> tauri::Result<tauri::menu::Menu<R>> {
    use tauri::menu::{AboutMetadata, Menu, MenuItem, PredefinedMenuItem, Submenu, WINDOW_SUBMENU_ID};

    let loc = resolve_macos_menu_locale(pref_locale);
    let lbl = mac_menu_labels(loc);

    let pkg_info = app_handle.package_info();
    let config = app_handle.config();
    let about_metadata = AboutMetadata {
        name: Some(pkg_info.name.clone()),
        version: Some(pkg_info.version.to_string()),
        copyright: config.bundle.copyright.clone(),
        authors: config.bundle.publisher.clone().map(|p| vec![p]),
        ..Default::default()
    };

    let prefs_item = MenuItem::with_id(app_handle, "preferences", lbl.preferences, true, Some("CmdOrCtrl+,"))?;
    let app_menu = Submenu::with_items(
        app_handle,
        pkg_info.name.clone(),
        true,
        &[
            &PredefinedMenuItem::about(app_handle, None, Some(about_metadata))?,
            &PredefinedMenuItem::separator(app_handle)?,
            &prefs_item,
            &PredefinedMenuItem::separator(app_handle)?,
            &PredefinedMenuItem::services(app_handle, None)?,
            &PredefinedMenuItem::separator(app_handle)?,
            &PredefinedMenuItem::hide(app_handle, None)?,
            &PredefinedMenuItem::hide_others(app_handle, None)?,
            &PredefinedMenuItem::show_all(app_handle, None)?,
            &PredefinedMenuItem::separator(app_handle)?,
            &PredefinedMenuItem::quit(app_handle, None)?,
        ],
    )?;

    let new_tab_item = MenuItem::with_id(app_handle, "new-tab", lbl.new_compare, true, Some("CmdOrCtrl+N"))?;
    let clip_item = MenuItem::with_id(
        app_handle,
        "clipboard-compare",
        lbl.compare_clipboard,
        true,
        Some("CmdOrCtrl+Shift+V"),
    )?;
    let close_tab_item = MenuItem::with_id(app_handle, "close-tab", lbl.close_tab, true, Some("CmdOrCtrl+W"))?;
    let file_menu = Submenu::with_items(
        app_handle,
        lbl.file,
        true,
        &[
            &new_tab_item,
            &clip_item,
            &PredefinedMenuItem::separator(app_handle)?,
            &close_tab_item,
        ],
    )?;

    let edit_menu = Submenu::with_items(
        app_handle,
        lbl.edit,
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

    let palette_item = MenuItem::with_id(app_handle, "palette", lbl.command_palette, true, Some("CmdOrCtrl+K"))?;
    let zoom_in_item = MenuItem::with_id(app_handle, "zoom-in", lbl.zoom_in, true, Some("CmdOrCtrl+="))?;
    let zoom_out_item = MenuItem::with_id(app_handle, "zoom-out", lbl.zoom_out, true, Some("CmdOrCtrl+-"))?;
    let zoom_reset_item = MenuItem::with_id(app_handle, "zoom-reset", lbl.zoom_reset, true, Some("CmdOrCtrl+0"))?;
    let view_menu = Submenu::with_items(
        app_handle,
        lbl.view,
        true,
        &[
            &palette_item,
            &PredefinedMenuItem::separator(app_handle)?,
            &zoom_in_item,
            &zoom_out_item,
            &zoom_reset_item,
            &PredefinedMenuItem::separator(app_handle)?,
            &PredefinedMenuItem::fullscreen(app_handle, None)?,
        ],
    )?;

    let window_menu = Submenu::with_id_and_items(
        app_handle,
        WINDOW_SUBMENU_ID,
        lbl.window,
        true,
        &[
            &PredefinedMenuItem::minimize(app_handle, None)?,
            &PredefinedMenuItem::maximize(app_handle, None)?,
        ],
    )?;

    let shortcuts_item = MenuItem::with_id(app_handle, "shortcuts", lbl.shortcuts, true, None::<&str>)?;
    let about_dialog_item = MenuItem::with_id(app_handle, "about", lbl.about_dialog, true, None::<&str>)?;
    let help_menu = Submenu::with_items(
        app_handle,
        lbl.help,
        true,
        &[&shortcuts_item, &PredefinedMenuItem::separator(app_handle)?, &about_dialog_item],
    )?;

    Menu::with_items(
        app_handle,
        &[&app_menu, &file_menu, &edit_menu, &view_menu, &window_menu, &help_menu],
    )
}

#[cfg(target_os = "macos")]
pub fn refresh_macos_menu(app_handle: &tauri::AppHandle, pref_locale: &str) {
    if let Ok(menu) = build_macos_menu(app_handle, pref_locale) {
        let _ = app_handle.set_menu(menu);
    }
}

fn is_portable_exe_name(exe_path: &Path) -> bool {
    exe_path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.to_ascii_lowercase().contains("portable"))
}

fn resolve_workspace_dir_for_exe(
    exe_path: Option<&Path>,
    fallback_app_data: &Path,
    is_macos: bool,
) -> (PathBuf, bool) {
    if let Some(exe) = exe_path {
        if let Some(exe_dir) = exe.parent() {
            if is_macos {
                // On macOS, ALWAYS default to ~/Library/Application Support so moving ClearDiff.app
                // (e.g. from ~/Downloads to /Applications) never causes settings/sessions to drift.
                // Portable mode on macOS requires an explicit `.cleardiff-portable` opt-in marker.
                let anchor =
                    resolve_macos_bundle_parent(exe_dir).unwrap_or_else(|| exe_dir.to_path_buf());
                if !is_restricted_macos_bundle_parent(&anchor)
                    && anchor.join(".cleardiff-portable").is_file()
                {
                    let portable = anchor.join("cleardiff-workspace");
                    if is_dir_writable(&portable) {
                        return (portable, true);
                    }
                }
                let _ = std::fs::create_dir_all(fallback_app_data);
                return (fallback_app_data.to_path_buf(), false);
            }

            // On Windows / Linux, activate portable mode automatically for `*-portable.exe`
            // binaries OR when an explicit `.cleardiff-portable` marker sits next to the executable.
            let portable = exe_dir.join("cleardiff-workspace");
            if (exe_dir.join(".cleardiff-portable").is_file() || is_portable_exe_name(exe))
                && is_dir_writable(&portable)
            {
                return (portable, true);
            }
        }
    }
    let _ = std::fs::create_dir_all(fallback_app_data);
    (fallback_app_data.to_path_buf(), false)
}

fn resolve_workspace_dir(fallback_app_data: &Path) -> (PathBuf, bool) {
    if cfg!(feature = "mac-app-store") {
        let _ = std::fs::create_dir_all(fallback_app_data);
        return (fallback_app_data.to_path_buf(), false);
    }
    let exe = std::env::current_exe().ok();
    resolve_workspace_dir_for_exe(exe.as_deref(), fallback_app_data, cfg!(target_os = "macos"))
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
                    let next_path = cwd
                        .map(|c| c.join(next))
                        .unwrap_or_else(|| PathBuf::from(next));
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

fn parse_cli_args_from(raw: &[String], cwd: Option<&Path>) -> Option<CliLaunchArgs> {
    let raw_args = collect_gui_positional_args(raw, cwd);
    shell_integration::build_launch_args_from_paths(&raw_args)
}

fn detect_single_license_launch_arg(raw: &[String], cwd: Option<&Path>) -> Option<String> {
    let raw_args = collect_gui_positional_args(raw, cwd);
    if raw_args.len() == 1 && shell_integration::is_license_file_path(&raw_args[0]) {
        Some(raw_args[0].clone())
    } else {
        None
    }
}

fn parse_cli_launch() -> (Option<CliLaunchArgs>, Option<String>) {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let cwd = std::env::current_dir().ok();
    if let Some(lic) = detect_single_license_launch_arg(&raw, cwd.as_deref()) {
        return (None, Some(lic));
    }
    (parse_cli_args_from(&raw, cwd.as_deref()), None)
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
    let (cli_launch, initial_license_import) = match shell_integration::handle_shell_cli_early() {
        shell_integration::ShellEarlyAction::Exit(code) => std::process::exit(code),
        shell_integration::ShellEarlyAction::LaunchGui(args) => (Some(args), None),
        shell_integration::ShellEarlyAction::ImportLicense(path) => (None, Some(path)),
        shell_integration::ShellEarlyAction::Normal => {
            if let Some(exit_code) = cli::try_run_headless() {
                std::process::exit(exit_code);
            }
            let (parsed, lic_path) = parse_cli_launch();
            if let Some(ref lp) = lic_path {
                if shell_integration::try_forward_license_to_running_instance(lp) {
                    std::process::exit(0);
                }
            } else if let Some(ref args) = parsed {
                if shell_integration::try_forward_compare_to_running_instance(args) {
                    std::process::exit(0);
                }
            }
            (parsed, lic_path)
        }
    };

    let builder = tauri::Builder::default()
        .enable_macos_default_menu(false)
        .plugin(tauri_plugin_dialog::init());
    #[cfg(all(feature = "updater", not(feature = "mac-app-store")))]
    let builder = builder.plugin(
        tauri_plugin_updater::Builder::new()
            .header("X-FWPT-Client-App", "cleardiff")
            .and_then(|b| b.header("X-FWPT-Client-Version", env!("CARGO_PKG_VERSION")))
            .and_then(|b| b.header("X-FWPT-Client-Platform", std::env::consts::OS))
            .and_then(|b| b.header("X-FWPT-Client-Arch", std::env::consts::ARCH))
            .and_then(|b| b.header("X-FWPT-Client-Intent", "self-update"))
            .unwrap_or_else(|_| tauri_plugin_updater::Builder::new())
            .build(),
    );
    #[cfg(target_os = "macos")]
    let builder = builder.on_menu_event(|app_handle, event| {
        use tauri::Emitter as _;
        let id = event.id().as_ref();
        if matches!(
            id,
            "preferences"
                | "new-tab"
                | "clipboard-compare"
                | "close-tab"
                | "palette"
                | "zoom-in"
                | "zoom-out"
                | "zoom-reset"
                | "shortcuts"
                | "about"
        ) {
            if let Some(win) = app_handle.get_webview_window("main") {
                let _ = win.unminimize();
                let _ = win.show();
                let _ = win.set_focus();
            }
            let _ = app_handle.emit("cleardiff://menu-action", id);
        }
    });

    let app = builder
        .setup(move |app| {
            #[cfg(all(feature = "updater", not(feature = "mac-app-store")))]
            let _ = app.add_capability(
                tauri::ipc::CapabilityBuilder::new("updater")
                    .window("main")
                    .permission("updater:default"),
            );

            #[cfg(target_os = "windows")]
            install_webview2_permission_guard(app);

            let fallback_app_data = app
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| std::env::temp_dir().join("cleardiff"));
            let (workspace_dir, portable) = resolve_workspace_dir(&fallback_app_data);
            let _ = std::fs::create_dir_all(workspace_dir.join("reports"));
            // Restore persisted macOS App Sandbox security-scoped bookmarks asynchronously so
            // offline network volumes never block main window creation at startup.
            {
                let ws_bookmarks = workspace_dir.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    let _ = macos_bookmarks::restore_all_bookmarks(&ws_bookmarks);
                });
            }
            diagnostics::init(&workspace_dir, portable);
            let initial_win_state = load_window_state(&workspace_dir);
            restore_main_window_state(app, initial_win_state.as_ref());
            if let Some(main_win) = app.get_webview_window("main") {
                let reveal_win = main_win.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(2200)).await;
                    if !reveal_win.is_visible().unwrap_or(true) {
                        let _ = reveal_win.show();
                    }
                });
                let ws_for_win = workspace_dir.clone();
                let win_clone = main_win.clone();
                let cached_normal = std::sync::Arc::new(std::sync::Mutex::new(initial_win_state));
                let last_save = std::sync::Arc::new(std::sync::Mutex::new(
                    std::time::Instant::now() - std::time::Duration::from_secs(5),
                ));
                main_win.on_window_event(move |event| match event {
                    tauri::WindowEvent::Resized(_) | tauri::WindowEvent::Moved(_) => {
                        if let Ok(mut guard) = last_save.lock() {
                            if guard.elapsed() >= std::time::Duration::from_millis(750) {
                                *guard = std::time::Instant::now();
                                save_window_state(&ws_for_win, &win_clone, &cached_normal, false);
                            }
                        }
                    }
                    tauri::WindowEvent::CloseRequested { .. } | tauri::WindowEvent::Destroyed => {
                        save_window_state(&ws_for_win, &win_clone, &cached_normal, true);
                    }
                    _ => {}
                });
            }
            let app_state = AppState::new(workspace_dir, portable, cli_launch);
            if let Some(lic_path) = initial_license_import {
                app_state.enqueue_initial_license_import(lic_path);
            }

            #[cfg(target_os = "macos")]
            {
                let pref_locale = app_state
                    .store
                    .read()
                    .map(|g| g.preferences.locale.clone())
                    .unwrap_or_else(|_| "auto".to_string());
                if let Ok(menu) = build_macos_menu(app.handle(), &pref_locale) {
                    let _ = app.set_menu(menu);
                }
            }

            app.manage(app_state);
            // Start IPC listener after AppState is managed so incoming early OpenCompare
            // launches can always buffer into `AppState::pending_open_compares`.
            // Disabled in Mac App Store sandbox builds (which receive file opens via Apple Events).
            if !cfg!(feature = "mac-app-store") {
                shell_integration::start_instance_ipc_server(app.handle().clone());
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_app_info_cmd,
            commands::check_for_update_cmd,
            commands::get_initial_locale_cmd,
            commands::get_fwpt_account_cmd,
            commands::login_fwpt_account_cmd,
            commands::register_fwpt_account_cmd,
            commands::logout_fwpt_account_cmd,
            commands::delete_fwpt_account_cmd,
            commands::submit_app_feedback_cmd,
            commands::list_my_feedbacks_cmd,
            commands::mark_feedback_read_cmd,
            commands::export_diagnostics_cmd,
            commands::get_cli_launch_args_cmd,
            commands::drain_pending_open_compares_cmd,
            commands::drain_pending_license_imports_cmd,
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
            commands::read_large_text_window_cmd,
            commands::find_next_large_text_diff_window_cmd,
            commands::search_large_text_file_cmd,
            commands::apply_large_text_window_edits_cmd,
            commands::export_large_text_patch_cmd,
            commands::save_text_file_cmd,
            commands::diff_texts_cmd,
            commands::merge_three_way_cmd,
            commands::merge_three_way_structured_cmd,
            commands::parse_unified_patch_cmd,
            commands::apply_unified_patch_cmd,
            commands::apply_patch_to_directory_cmd,
            commands::export_unified_patch_cmd,
            commands::export_text_diff_html_cmd,
            commands::compare_folders_cmd,
            commands::cancel_scan_job_cmd,
            commands::plan_folder_sync_cmd,
            commands::execute_folder_sync_cmd,
            commands::compare_folders_three_way_cmd,
            commands::execute_folder_merge_cmd,
            commands::copy_path_cmd,
            commands::delete_path_cmd,
            commands::touch_path_cmd,
            commands::export_folder_diff_html_cmd,
            commands::save_folder_snapshot_cmd,
            commands::compare_table_files_cmd,
            commands::compare_workbook_sheets_cmd,
            commands::compare_table_texts_cmd,
            commands::save_table_cell_edits_cmd,
            commands::apply_table_structural_edits_cmd,
            commands::export_table_diff_html_cmd,
            commands::scan_hex_diff_cmd,
            commands::read_hex_page_cmd,
            commands::read_remote_file_range_cmd,
            commands::find_hex_pattern_cmd,
            commands::patch_hex_file_cmd,
            commands::apply_hex_edits_cmd,
            commands::inspect_binary_structure_cmd,
            commands::find_next_hex_diff_cmd,
            commands::scan_hex_aligned_cmd,
            commands::read_hex_dual_slice_cmd,
            commands::compare_images_cmd,
            commands::compare_image_metadata_cmd,
            commands::write_report_file_cmd,
            commands::write_binary_file_cmd,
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
            commands::list_path_completions_cmd,
            commands::configure_git_external_tool_cmd,
            commands::find_git_merge_base_cmd,
            commands::compare_git_refs_merge_base_cmd,
            commands::search_git_commits_cmd,
            commands::get_git_status_entries_cmd,
            commands::stage_git_file_cmd,
            commands::unstage_git_file_cmd,
            commands::git_commit_staged_cmd,
            commands::git_stage_hunk_cmd,
            commands::git_stash_push_cmd,
            commands::git_stash_apply_cmd,
            commands::git_stash_pop_cmd,
            commands::git_stash_drop_cmd,
            commands::git_list_submodules_cmd,
            commands::git_create_branch_cmd,
            commands::git_switch_branch_cmd,
            commands::git_delete_branch_cmd,
            commands::git_fetch_remote_cmd,
            commands::git_pull_remote_cmd,
            commands::git_push_remote_cmd,
            commands::git_merge_branch_cmd,
            commands::git_abort_merge_cmd,
            commands::git_cherry_pick_cmd,
            commands::git_mark_conflict_resolved_cmd,
            commands::get_license_status_cmd,
            commands::activate_license_cmd,
            commands::remove_license_cmd,
            commands::verify_license_online_cmd,
            commands::get_enterprise_policy_cmd,
            commands::get_audit_log_cmd,
            commands::verify_audit_log_cmd,
            commands::import_external_config_cmd,
            commands::get_ide_integration_snippets_cmd,
            commands::list_remote_profiles_cmd,
            commands::save_remote_profile_cmd,
            commands::delete_remote_profile_cmd,
            commands::test_remote_profile_cmd,
            commands::compute_file_checksums_cmd,
            commands::upsert_workspace_cmd,
            commands::delete_workspace_cmd,
            commands::compare_file_info_cmd,
            commands::compare_images_ex_cmd,
            commands::auto_align_images_cmd,
            commands::copy_entries_to_folder_cmd,
            commands::batch_rename_entries_cmd,
            commands::export_folder_diff_patch_cmd,
            commands::export_hex_diff_html_cmd,
            commands::merge_three_way_ex_cmd,
            commands::export_three_way_merge_html_cmd,
            commands::detect_ocr_engine_cmd,
            commands::run_ocr_on_file_cmd,
            commands::inspect_pdf_document_cmd,
            commands::render_pdf_page_cmd,
            commands::compare_pdf_visual_page_cmd,
            commands::write_archive_entry_cmd,
            commands::copy_file_into_archive_cmd,
            commands::delete_archive_entry_cmd,
            commands::rename_archive_entry_cmd,
            commands::list_nested_archive_entries_cmd,
            commands::list_portable_devices_cmd,
            commands::list_remote_dir_cmd,
            commands::rename_remote_entry_cmd,
            commands::import_ssh_known_hosts_cmd,
            commands::parse_ssh_config_cmd,
            commands::load_aws_profile_cmd,
            commands::sync_remote_to_remote_cmd,
            commands::compare_semantic_code_cmd,
            commands::checkout_floating_seat_cmd,
            commands::heartbeat_floating_seat_cmd,
            commands::release_floating_seat_cmd,
            commands::get_seat_lease_status_cmd,
            commands::sync_signed_crl_cmd,
            commands::storekit_query_products_cmd,
            commands::storekit_purchase_product_cmd,
            commands::storekit_restore_purchases_cmd,
            commands::storekit_entitlement_status_cmd,
            commands::detect_ide_vcs_integrations_cmd,
            commands::configure_ide_vcs_tool_cmd,
            commands::apply_archive_batch_ops_cmd,
            commands::preview_external_conversion_cmd,
            commands::compare_registry_sources_cmd,
            commands::apply_reg_edits_cmd,
            commands::list_live_registry_hives_cmd,
            commands::compute_line_detail_alignment_cmd,
            commands::merge_two_way_lines_cmd,
            commands::build_patch_side_by_side_preview_cmd,
            commands::move_path_cmd,
            commands::export_linked_folder_html_report_cmd,
            commands::export_table_as_xlsx_cmd,
            commands::find_and_replace_hex_cmd,
            commands::read_hex_diff_only_page_cmd,
            commands::start_cloud_oauth_login_cmd,
            commands::refresh_cloud_oauth_token_cmd,
            commands::export_document_redline_html_cmd,
            commands::dedupe_text_lines_cmd,
            commands::analyze_folder_insights_cmd,
            commands::copy_folder_structure_cmd,
            commands::export_sync_plan_html_cmd,
            commands::run_batch_script_cmd,
            commands::merge_tables_three_way_cmd,
            commands::export_merged_table_cmd,
            commands::export_image_diff_html_cmd,
            commands::compute_hex_checksums_cmd,
            commands::compute_hex_entropy_cmd,
            commands::extract_hex_strings_cmd,
            commands::export_docx_redline_cmd,
            commands::export_text_diff_html_with_comments_cmd,
            commands::export_document_redline_html_with_comments_cmd,
            commands::compare_office_pages_visual_cmd,
            commands::replace_in_large_text_cmd,
            commands::read_large_text_three_way_window_cmd,
            commands::start_realtime_sync_watch_cmd,
            commands::stop_realtime_sync_watch_cmd,
            commands::generate_checksum_manifest_cmd,
            commands::verify_checksum_manifest_cmd,
            commands::export_win11_modern_menu_cmd,
            commands::compare_sqlite_schemas_cmd,
            commands::evaluate_table_filter_cmd,
            commands::compute_table_group_by_cmd,
            commands::compose_three_way_image_merge_cmd,
            commands::compare_audio_waveforms_cmd,
            commands::read_hex_three_way_page_cmd,
            commands::merge_hex_three_way_cmd,
            commands::export_binary_patch_cmd,
            commands::apply_binary_patch_cmd,
            commands::parse_binary_custom_template_cmd,
            commands::disassemble_hex_slice_cmd,
            commands::git_commit_amend_cmd,
            commands::git_list_reflog_cmd,
            commands::git_list_worktrees_cmd,
            commands::git_rebase_todo_preview_cmd,
            commands::git_run_interactive_rebase_cmd,
            commands::git_abort_rebase_cmd,
            commands::git_continue_rebase_cmd,
            commands::fetch_pr_diff_patch_cmd,
            commands::svn_log_cmd,
            commands::svn_diff_cmd,
            commands::svn_blame_cmd,
            commands::open_detached_session_window_cmd,
            commands::consume_detached_session_cmd,
            commands::test_live_db_connection_cmd,
            commands::list_live_db_tables_cmd,
            commands::compare_live_db_schemas_cmd,
            commands::compare_live_db_tables_cmd,
            commands::compare_document_structures_cmd,
            commands::compare_cross_format_configs_cmd,
            commands::replace_text_with_captures_cmd,
            commands::export_folder_diff_markdown_cmd,
            commands::export_folder_diff_json_summary_cmd,
            commands::compare_image_folders_gallery_cmd,
            commands::export_image_gallery_html_cmd,
            commands::find_hex_wildcard_pattern_cmd,
            commands::find_hex_regex_ascii_cmd,
            commands::inspect_hex_extended_types_cmd,
            commands::export_hex_slice_as_code_cmd,
            commands::git_bisect_status_cmd,
            commands::git_bisect_start_cmd,
            commands::git_bisect_mark_cmd,
            commands::git_bisect_reset_cmd,
            commands::git_list_tags_cmd,
            commands::git_create_tag_cmd,
            commands::git_delete_tag_cmd,
            commands::git_push_tag_cmd,
            commands::git_format_patch_cmd,
            commands::git_am_patch_cmd,
            commands::git_am_abort_cmd,
        ])
        .build(tauri::generate_context!())
        .expect("error while building ClearDiff application");

    app.run(|app_handle, event| {
        match event {
            tauri::RunEvent::Exit => {
                if let Some(state) = app_handle.try_state::<AppState>() {
                    state.stop_all_realtime_watchers();
                }
                if !cfg!(feature = "mac-app-store") {
                    shell_integration::cleanup_instance_ipc_file();
                }
                macos_bookmarks::stop_all_bookmarks();
                commands::cleanup_virtual_blob_cache();
            }
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen {
                has_visible_windows,
                ..
            } => {
                if !has_visible_windows {
                    if let Some(win) = app_handle.get_webview_window("main") {
                        let _ = win.unminimize();
                        let _ = win.show();
                        let _ = win.set_focus();
                    }
                }
            }
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            tauri::RunEvent::Opened { urls } => {
                let paths: Vec<String> = urls
                    .into_iter()
                    .filter_map(|url| url.to_file_path().ok())
                    .map(|p| cleardiff_core::clean_display_path(&p))
                    .collect();
                if let Some(state) = app_handle.try_state::<AppState>() {
                    for p in &paths {
                        macos_bookmarks::remember_path(&state.workspace_dir, p);
                    }
                }
                if paths.len() == 1 && shell_integration::is_license_file_path(&paths[0]) {
                    shell_integration::dispatch_license_import(app_handle, paths[0].clone());
                } else if let Some(args) = shell_integration::build_launch_args_from_paths(&paths) {
                    shell_integration::dispatch_open_compare(app_handle, args);
                }
            }
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_defaults_to_app_data_without_portable_marker() {
        let base = std::env::temp_dir().join(format!("cd-ws-mac-{}", uuid::Uuid::new_v4()));
        let exe_dir = base
            .join("Downloads")
            .join("ClearDiff.app")
            .join("Contents")
            .join("MacOS");
        let fallback = base.join("AppSupport");
        std::fs::create_dir_all(&exe_dir).unwrap();
        let exe = exe_dir.join("ClearDiff");

        let (ws, portable) = resolve_workspace_dir_for_exe(Some(&exe), &fallback, true);
        assert!(!portable);
        assert_eq!(ws, fallback);

        // Explicit `.cleardiff-portable` beside `.app` opts into portable mode
        let bundle_parent = base.join("Downloads");
        std::fs::write(bundle_parent.join(".cleardiff-portable"), b"").unwrap();
        let (ws_opt_in, portable_opt_in) =
            resolve_workspace_dir_for_exe(Some(&exe), &fallback, true);
        assert!(portable_opt_in);
        assert_eq!(ws_opt_in, bundle_parent.join("cleardiff-workspace"));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn windows_portable_filename_activates_portable_workspace_automatically() {
        let base = std::env::temp_dir().join(format!("cd-ws-win-{}", uuid::Uuid::new_v4()));
        let bin_dir = base.join("usb-drive");
        let fallback = base.join("AppData");
        std::fs::create_dir_all(&bin_dir).unwrap();

        let normal_exe = bin_dir.join("ClearDiff.exe");
        let (ws_normal, is_port_normal) =
            resolve_workspace_dir_for_exe(Some(&normal_exe), &fallback, false);
        assert!(!is_port_normal);
        assert_eq!(ws_normal, fallback);

        let portable_exe = bin_dir.join("ClearDiff-1.0.16-windows-x64-portable.exe");
        let (ws_portable, is_port) =
            resolve_workspace_dir_for_exe(Some(&portable_exe), &fallback, false);
        assert!(is_port);
        assert_eq!(ws_portable, bin_dir.join("cleardiff-workspace"));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn single_arg_launches_patch_or_prefills_left_side() {
        let cwd = std::env::temp_dir();
        let res = parse_cli_args_from(&["fix-bug.patch".to_string()], Some(&cwd))
            .expect("single .patch arg should open PatchApply");
        assert_eq!(res.kind, cleardiff_core::SessionKind::PatchApply);
        assert!(res.left_path.is_empty());
        assert!(res.right_path.ends_with("fix-bug.patch"));

        let diff_res = parse_cli_args_from(&["changes.DIFF".to_string()], Some(&cwd))
            .expect("single .DIFF arg should open PatchApply");
        assert_eq!(diff_res.kind, cleardiff_core::SessionKind::PatchApply);

        let doc_res = parse_cli_args_from(&["contract.docx".to_string()], Some(&cwd))
            .expect("single .docx arg should pre-fill left side");
        assert_eq!(doc_res.kind, cleardiff_core::SessionKind::TextCompare);
        assert!(doc_res.left_path.ends_with("contract.docx"));
        assert!(doc_res.right_path.is_empty());

        let pdf_res = parse_cli_args_from(&["spec.pdf".to_string()], Some(&cwd))
            .expect("single .pdf arg should pre-fill left side");
        assert_eq!(pdf_res.kind, cleardiff_core::SessionKind::TextCompare);
        assert!(pdf_res.left_path.ends_with("spec.pdf"));

        let table_res = parse_cli_args_from(&["metrics.csv".to_string()], Some(&cwd))
            .expect("single .csv arg should open TableCompare");
        assert_eq!(table_res.kind, cleardiff_core::SessionKind::TableCompare);
        assert!(table_res.left_path.ends_with("metrics.csv"));
        assert!(table_res.right_path.is_empty());

        let dir_res = parse_cli_args_from(&[cleardiff_core::clean_display_path(&cwd)], Some(&cwd))
            .expect("single folder arg should open FolderCompare");
        assert_eq!(dir_res.kind, cleardiff_core::SessionKind::FolderCompare);
        assert!(dir_res.right_path.is_empty());

        let snap_res = parse_cli_args_from(&["baseline.cdsnap".to_string()], Some(&cwd))
            .expect("single .cdsnap arg should open FolderCompare");
        assert_eq!(snap_res.kind, cleardiff_core::SessionKind::FolderCompare);
        assert!(snap_res.left_path.ends_with("baseline.cdsnap"));

        assert!(parse_cli_args_from(&["corp.cdlic".to_string()], Some(&cwd)).is_none());
        let lic = detect_single_license_launch_arg(&["corp.cdlic".to_string()], Some(&cwd))
            .expect("single .cdlic should produce license import launch path");
        assert!(lic.ends_with("corp.cdlic"));

        assert!(parse_cli_args_from(&[], Some(&cwd)).is_none());
    }
}
