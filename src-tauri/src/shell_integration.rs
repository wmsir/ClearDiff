use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use cleardiff_core::{
    clean_display_path, detect_session_kind, is_archive_path, is_snapshot_path,
    resolve_report_locale, validate_path, verify_license_content, LicenseEdition, LicenseState,
    SessionKind,
};
use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager};

use crate::commands::CliLaunchArgs;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellMenuStatus {
    pub supported: bool,
    pub registered: bool,
    pub platform: String,
    pub detail: String,
    pub saved_left_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LicenseImportIntent {
    pub path: String,
    pub valid: bool,
    pub state: String,
    pub edition: Option<String>,
    pub licensee: Option<String>,
    pub seats: u32,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub enum ShellEarlyAction {
    /// Proceed with normal GUI startup (no special shell-integration flag).
    Normal,
    /// Proceed with GUI startup pre-populated with resolved comparison paths.
    LaunchGui(CliLaunchArgs),
    /// Proceed with GUI startup and dispatch a verified `.cdlic` license import intent.
    ImportLicense(String),
    /// Handled silently (e.g. merged into peer process, forwarded to running instance, or reg op).
    Exit(i32),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InstanceInfo {
    port: u16,
    token: String,
    pid: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum InstanceMessage {
    Ping,
    OpenCompare { token: String, args: CliLaunchArgs },
    ImportLicense { token: String, path: String },
    ShellNotice { token: String, message: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShellBatchFile {
    started_ms: u128,
    paths: Vec<String>,
}

fn now_epoch_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

pub fn shell_ipc_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("cn.fwpt.cleardiff")
        .join("shell-ipc");

    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|h| {
            h.join("Library")
                .join("Application Support")
                .join("cn.fwpt.cleardiff")
                .join("shell-ipc")
        })
        .unwrap_or_else(|| {
            std::env::temp_dir()
                .join(format!("cn.fwpt.cleardiff-{}", std::process::id()))
                .join("shell-ipc")
        });

    #[cfg(all(unix, not(target_os = "macos")))]
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share")))
        .map(|d| d.join("cn.fwpt.cleardiff").join("shell-ipc"))
        .unwrap_or_else(|| {
            std::env::temp_dir()
                .join(format!("cn.fwpt.cleardiff-{}", std::process::id()))
                .join("shell-ipc")
        });

    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true).mode(0o700);
        let _ = builder.create(&base);
        let _ = std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    {
        let _ = std::fs::create_dir_all(&base);
    }
    base
}

fn write_private_file_atomic(path: &Path, content: &[u8]) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let tmp_name = format!(".tmp-{}-{}", std::process::id(), uuid::Uuid::new_v4());
    let tmp_path = parent.join(tmp_name);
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
    if let Err(e) = file.write_all(content).and_then(|_| file.flush()) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    drop(file);
    if let Err(e) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    Ok(())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn read_ipc_line_bounded(
    stream: &mut TcpStream,
    max_bytes: usize,
    deadline: Instant,
) -> Option<String> {
    let mut buf = Vec::with_capacity(512);
    let mut chunk = [0u8; 1024];
    while Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return None;
        }
        let _ = stream.set_read_timeout(Some(remaining.min(Duration::from_millis(250))));
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if buf.len().saturating_add(n) > max_bytes {
                    return None;
                }
                if let Some(pos) = chunk[..n].iter().position(|&b| b == b'\n') {
                    buf.extend_from_slice(&chunk[..pos]);
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(_) => return None,
        }
    }
    if buf.is_empty() {
        return None;
    }
    String::from_utf8(buf).ok()
}

/// Resolves the stable user-facing executable path.
/// On Linux AppImage launches, `std::env::current_exe()` points inside a transient `/tmp/.mount_*`
/// FUSE directory; prefer the `APPIMAGE` environment variable when it points to an existing file.
pub fn current_app_exe_path() -> std::io::Result<PathBuf> {
    #[cfg(target_os = "linux")]
    if let Some(appimage) = std::env::var_os("APPIMAGE") {
        if !appimage.is_empty() {
            let p = PathBuf::from(appimage);
            if p.is_file() {
                return Ok(p);
            }
        }
    }
    std::env::current_exe()
}

fn instance_info_path() -> PathBuf {
    shell_ipc_dir().join("instance.json")
}

fn menu_locale_file() -> PathBuf {
    shell_ipc_dir().join("menu-locale.txt")
}

fn saved_left_path_file() -> PathBuf {
    shell_ipc_dir().join("shell_left.txt")
}

fn batch_file_path() -> PathBuf {
    shell_ipc_dir().join("shell_batch.json")
}

fn batch_lock_path() -> PathBuf {
    shell_ipc_dir().join("shell_batch.lock")
}

#[derive(Debug, Clone, Copy)]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
struct ShellMenuLabels {
    compare: &'static str,
    select_left: &'static str,
    compare_with_tpl: &'static str,
    selected_left_notice_tpl: &'static str,
}

fn shell_menu_labels(locale: &str) -> ShellMenuLabels {
    match resolve_report_locale(locale) {
        "zh-CN" => ShellMenuLabels {
            compare: "使用 ClearDiff 对比",
            select_left: "ClearDiff: 设为左侧对比项",
            compare_with_tpl: "ClearDiff: 与「{name}」对比",
            selected_left_notice_tpl: "已设为左侧对比项：{name}（右键另一个文件或文件夹选择「与「{name}」对比」）",
        },
        "zh-TW" => ShellMenuLabels {
            compare: "使用 ClearDiff 比較",
            select_left: "ClearDiff: 設為左側比對項目",
            compare_with_tpl: "ClearDiff: 與「{name}」比對",
            selected_left_notice_tpl: "已設為左側比對項目：{name}（在另一個檔案或資料夾按右鍵選擇「與「{name}」比對」）",
        },
        "es-ES" => ShellMenuLabels {
            compare: "Comparar con ClearDiff",
            select_left: "ClearDiff: Seleccionar lado izquierdo",
            compare_with_tpl: "ClearDiff: Comparar con \"{name}\"",
            selected_left_notice_tpl: "Lado izquierdo seleccionado: {name} (haz clic derecho en otro archivo o carpeta y elige \"Comparar con {name}\")",
        },
        "fr-FR" => ShellMenuLabels {
            compare: "Comparer avec ClearDiff",
            select_left: "ClearDiff : Sélectionner le côté gauche",
            compare_with_tpl: "ClearDiff : Comparer avec « {name} »",
            selected_left_notice_tpl: "Côté gauche sélectionné : {name} (clic droit sur un autre élément pour « Comparer avec {name} »)",
        },
        "pt-BR" => ShellMenuLabels {
            compare: "Comparar com ClearDiff",
            select_left: "ClearDiff: Selecionar lado esquerdo",
            compare_with_tpl: "ClearDiff: Comparar com \"{name}\"",
            selected_left_notice_tpl: "Lado esquerdo selecionado: {name} (clique com o botão direito em outro item e escolha \"Comparar com {name}\")",
        },
        "ru-RU" => ShellMenuLabels {
            compare: "Сравнить в ClearDiff",
            select_left: "ClearDiff: Выбрать как левую сторону",
            compare_with_tpl: "ClearDiff: Сравнить с «{name}»",
            selected_left_notice_tpl: "Выбрана левая сторона: {name} (нажмите ПКМ по другому файлу или папке и выберите «Сравнить с {name}»)",
        },
        "ar-SA" => ShellMenuLabels {
            compare: "المقارنة باستخدام ClearDiff",
            select_left: "ClearDiff: تحديد الجانب الأيسر",
            compare_with_tpl: "ClearDiff: المقارنة مع \"{name}\"",
            selected_left_notice_tpl: "تم تحديد الجانب الأيسر: {name} (انقر بزر الفأرة الأيمن على عنصر آخر واختر المقارنة مع {name})",
        },
        "hi-IN" => ShellMenuLabels {
            compare: "ClearDiff से तुलना करें",
            select_left: "ClearDiff: बायाँ पक्ष चुनें",
            compare_with_tpl: "ClearDiff: \"{name}\" से तुलना करें",
            selected_left_notice_tpl: "बायाँ पक्ष चुना गया: {name} (अन्य फ़ाइल/फ़ोल्डर पर राइट-क्लिक करके \"{name}\" से तुलना करें)",
        },
        "bn-BD" => ShellMenuLabels {
            compare: "ClearDiff দিয়ে তুলনা করুন",
            select_left: "ClearDiff: বাম দিক নির্বাচন করুন",
            compare_with_tpl: "ClearDiff: \"{name}\"-এর সাথে তুলনা করুন",
            selected_left_notice_tpl: "বাম দিক নির্বাচিত: {name} (অন্য ফাইল/ফোল্ডারে রাইট-ক্লিক করে \"{name}\"-এর সাথে তুলনা করুন)",
        },
        "id-ID" => ShellMenuLabels {
            compare: "Bandingkan dengan ClearDiff",
            select_left: "ClearDiff: Pilih Sisi Kiri",
            compare_with_tpl: "ClearDiff: Bandingkan dengan \"{name}\"",
            selected_left_notice_tpl: "Sisi kiri dipilih: {name} (klik kanan file/folder lain lalu pilih \"Bandingkan dengan {name}\")",
        },
        _ => ShellMenuLabels {
            compare: "Compare with ClearDiff",
            select_left: "ClearDiff: Select Left Side",
            compare_with_tpl: "ClearDiff: Compare to \"{name}\"",
            selected_left_notice_tpl: "Selected left side for compare: {name} (right-click another file or folder and choose \"Compare to {name}\")",
        },
    }
}

fn read_saved_menu_locale() -> String {
    std::fs::read_to_string(menu_locale_file())
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| resolve_report_locale("auto").to_string())
}

fn write_saved_menu_locale(locale: &str) {
    let norm = resolve_report_locale(locale);
    let _ = write_private_file_atomic(&menu_locale_file(), norm.as_bytes());
}

fn read_saved_left_path() -> Option<String> {
    let raw = std::fs::read_to_string(saved_left_path_file()).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn write_saved_left_path(path: &str) {
    let _ = write_private_file_atomic(&saved_left_path_file(), path.as_bytes());
}

/// Handles Windows Explorer `"%1"` expansion on drive roots (`D:\`), where `"D:\""` is parsed by
/// Win32 argv rules into `D:"` (with trailing quote instead of backslash).
fn strip_shell_quotes_and_drive_root(raw: &str) -> String {
    let s = raw.trim();
    let had_trailing_quote = s.ends_with('"');
    let unquoted = s.trim_matches('"');
    let b = unquoted.as_bytes();
    if b.len() == 2
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && (had_trailing_quote || cfg!(windows))
    {
        format!("{unquoted}\\")
    } else {
        unquoted.to_string()
    }
}

fn normalize_shell_path(raw: &str) -> String {
    let trimmed = strip_shell_quotes_and_drive_root(raw);
    let p = Path::new(&trimmed);
    let joined = if p.is_absolute() {
        p.to_path_buf()
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(p)
    } else {
        p.to_path_buf()
    };
    let resolved = std::fs::canonicalize(&joined).unwrap_or(joined);
    clean_display_path(&resolved)
}

fn basename_for_menu(path: &str) -> String {
    let trimmed = path.trim_end_matches(['/', '\\']);
    let name = trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(path);
    let chars: Vec<char> = name.chars().collect();
    if chars.len() > 36 {
        let head: String = chars[..33].iter().collect();
        format!("{head}...")
    } else {
        name.to_string()
    }
}

fn is_patch_file_path(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("patch") || e.eq_ignore_ascii_case("diff"))
}

pub fn is_snapshot_file_path(path: &str) -> bool {
    is_snapshot_path(Path::new(path))
}

pub fn is_license_file_path(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("cdlic"))
}

pub fn is_reg_file_path(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("reg"))
}

fn is_registry_launch_target(path: &str) -> bool {
    is_reg_file_path(path) || cleardiff_core::is_live_registry_path(path)
}

fn license_state_label(state: LicenseState) -> &'static str {
    match state {
        LicenseState::Noncommercial => "noncommercial",
        LicenseState::Active => "active",
        LicenseState::Expired => "expired",
        LicenseState::Revoked => "revoked",
        LicenseState::Invalid => "invalid",
    }
}

fn license_edition_label(edition: LicenseEdition) -> &'static str {
    match edition {
        LicenseEdition::Noncommercial => "noncommercial",
        LicenseEdition::ProYearly => "proYearly",
        LicenseEdition::ProLifetime => "proLifetime",
        LicenseEdition::Team => "team",
        LicenseEdition::Enterprise => "enterprise",
    }
}

/// Reads and cryptographically verifies a double-clicked `.cdlic` file without mutating
/// workspace state, producing a structured intent for the frontend activation dialog.
pub fn inspect_license_file_intent(path: &str) -> LicenseImportIntent {
    let trimmed = path.trim().to_string();
    if cfg!(feature = "mac-app-store") {
        return LicenseImportIntent {
            path: trimmed,
            valid: false,
            state: "invalid".into(),
            edition: None,
            licensee: None,
            seats: 0,
            error: Some(
                "Mac App Store 版本不适用外部授权证书 / External license certificates are not used in the Mac App Store edition"
                    .into(),
            ),
        };
    }
    let p = Path::new(&trimmed);
    if let Err(e) = validate_path(p) {
        return LicenseImportIntent {
            path: trimmed,
            valid: false,
            state: "invalid".into(),
            edition: None,
            licensee: None,
            seats: 0,
            error: Some(e.to_string()),
        };
    }
    const MAX_LIC_BYTES: u64 = 64 * 1024;
    let raw = match std::fs::File::open(p).and_then(|f| {
        let mut buf = Vec::new();
        f.take(MAX_LIC_BYTES + 1).read_to_end(&mut buf)?;
        Ok(buf)
    }) {
        Ok(buf) if (buf.len() as u64) <= MAX_LIC_BYTES => match String::from_utf8(buf) {
            Ok(s) => s,
            Err(e) => {
                return LicenseImportIntent {
                    path: trimmed,
                    valid: false,
                    state: "invalid".into(),
                    edition: None,
                    licensee: None,
                    seats: 0,
                    error: Some(format!("授权证书编码无效 / Invalid UTF-8 license file: {e}")),
                };
            }
        },
        Ok(_) => {
            return LicenseImportIntent {
                path: trimmed,
                valid: false,
                state: "invalid".into(),
                edition: None,
                licensee: None,
                seats: 0,
                error: Some("授权证书体积超出 64 KB 上限 / License file exceeds 64 KB limit".into()),
            };
        }
        Err(e) => {
            return LicenseImportIntent {
                path: trimmed,
                valid: false,
                state: "invalid".into(),
                edition: None,
                licensee: None,
                seats: 0,
                error: Some(format!("无法读取授权证书 / Failed to read license file: {e}")),
            };
        }
    };

    match verify_license_content(&raw) {
        Ok((payload, st)) => LicenseImportIntent {
            path: trimmed,
            valid: st == LicenseState::Active,
            state: license_state_label(st).into(),
            edition: Some(license_edition_label(payload.edition).into()),
            licensee: Some(payload.licensee),
            seats: payload.seats,
            error: if st == LicenseState::Expired {
                Some("授权证书已过期 / License certificate has expired".into())
            } else {
                None
            },
        },
        Err(err) => LicenseImportIntent {
            path: trimmed,
            valid: false,
            state: "invalid".into(),
            edition: None,
            licensee: None,
            seats: 0,
            error: Some(err),
        },
    }
}

pub fn build_launch_args_from_paths(paths: &[String]) -> Option<CliLaunchArgs> {
    if paths.is_empty() {
        return None;
    }
    if paths.len() == 1 {
        let single = &paths[0];
        if is_license_file_path(single) {
            return None;
        }
        if is_patch_file_path(single) {
            return Some(CliLaunchArgs {
                kind: SessionKind::PatchApply,
                left_path: String::new(),
                right_path: single.clone(),
                base_path: None,
                output_path: None,
            });
        }
        if is_snapshot_file_path(single) {
            return Some(CliLaunchArgs {
                kind: SessionKind::FolderCompare,
                left_path: single.clone(),
                right_path: String::new(),
                base_path: None,
                output_path: None,
            });
        }
        if is_registry_launch_target(single) {
            return Some(CliLaunchArgs {
                kind: SessionKind::RegistryCompare,
                left_path: single.clone(),
                right_path: String::new(),
                base_path: None,
                output_path: None,
            });
        }
        let left_path = single.clone();
        let lp = Path::new(&left_path);
        let kind = if lp.is_dir() || is_archive_path(lp) {
            SessionKind::FolderCompare
        } else {
            detect_session_kind(lp, lp, None)
        };
        return Some(CliLaunchArgs {
            kind,
            left_path,
            right_path: String::new(),
            base_path: None,
            output_path: None,
        });
    }
    let left_path = paths[0].clone();
    let right_path = paths[1].clone();
    let base_path = paths.get(2).cloned();
    let output_path = paths.get(3).cloned();
    let lp = Path::new(&left_path);
    let rp = Path::new(&right_path);
    let bp = base_path.as_deref().map(Path::new);
    let left_is_folder_like = lp.is_dir() || is_archive_path(lp) || is_snapshot_file_path(&left_path);
    let right_is_folder_like =
        rp.is_dir() || is_archive_path(rp) || is_snapshot_file_path(&right_path);
    let kind = if bp.is_none() && is_patch_file_path(&right_path) && !is_patch_file_path(&left_path)
    {
        SessionKind::PatchApply
    } else if bp.is_none()
        && is_registry_launch_target(&left_path)
        && is_registry_launch_target(&right_path)
    {
        SessionKind::RegistryCompare
    } else if bp.is_none()
        && (is_snapshot_file_path(&left_path) || is_snapshot_file_path(&right_path))
    {
        SessionKind::FolderCompare
    } else if bp.is_some() && left_is_folder_like && right_is_folder_like {
        SessionKind::FolderMerge
    } else {
        detect_session_kind(lp, rp, bp)
    };
    Some(CliLaunchArgs {
        kind,
        left_path,
        right_path,
        base_path,
        output_path,
    })
}

/// Acquires an exclusive advisory lock file for multi-select Explorer batching.
struct LockFileGuard(PathBuf);

impl Drop for LockFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn acquire_batch_lock() -> Option<LockFileGuard> {
    let lock_path = batch_lock_path();
    for _ in 0..120 {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock_path)
        {
            Ok(mut f) => {
                let _ = write!(f, "{}", std::process::id());
                return Some(LockFileGuard(lock_path));
            }
            Err(_) => {
                // Reclaim stale lock older than 4 seconds
                if let Ok(meta) = std::fs::metadata(&lock_path) {
                    if let Ok(mod_time) = meta.modified() {
                        if mod_time.elapsed().unwrap_or_default() > Duration::from_secs(4) {
                            let _ = std::fs::remove_file(&lock_path);
                            continue;
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
    None
}

/// Collects simultaneously launched Explorer `--shell-compare <path>` invocations into one pair.
fn collect_batched_shell_paths(initial: Vec<String>) -> Option<Vec<String>> {
    if initial.len() >= 2 {
        return Some(initial);
    }
    let single = initial.into_iter().next()?;
    let bf_path = batch_file_path();

    let is_leader = {
        let _guard = acquire_batch_lock()?;
        let now = now_epoch_ms();
        let existing: Option<ShellBatchFile> = std::fs::read_to_string(&bf_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok());
        let (mut batch, leader) = match existing {
            Some(mut b) if now.saturating_sub(b.started_ms) < 1200 && b.paths.len() < 4 => {
                if !b.paths.iter().any(|p| p == &single) {
                    b.paths.push(single.clone());
                }
                (b, false)
            }
            _ => (
                ShellBatchFile {
                    started_ms: now,
                    paths: vec![single.clone()],
                },
                true,
            ),
        };
        if batch.paths.is_empty() {
            batch.paths.push(single.clone());
        }
        if let Ok(json) = serde_json::to_string(&batch) {
            let _ = std::fs::write(&bf_path, json);
        }
        leader
    };

    if !is_leader {
        // Peer leader process will open the combined comparison; exit silently.
        return None;
    }

    // Leader waits briefly for sibling Explorer-spawned processes (usually 15-80ms on Windows).
    let start = std::time::Instant::now();
    let mut saw_two_at: Option<std::time::Instant> = None;
    while start.elapsed() < Duration::from_millis(420) {
        std::thread::sleep(Duration::from_millis(20));
        let count = std::fs::read_to_string(&bf_path)
            .ok()
            .and_then(|s| serde_json::from_str::<ShellBatchFile>(&s).ok())
            .map(|b| b.paths.len())
            .unwrap_or(1);
        if count >= 3 {
            break;
        }
        if count >= 2 {
            let t2 = saw_two_at.get_or_insert_with(std::time::Instant::now);
            if t2.elapsed() >= Duration::from_millis(90) {
                break;
            }
        }
    }

    let final_paths = {
        let _guard = acquire_batch_lock();
        let parsed = std::fs::read_to_string(&bf_path)
            .ok()
            .and_then(|s| serde_json::from_str::<ShellBatchFile>(&s).ok())
            .map(|b| b.paths)
            .unwrap_or_else(|| vec![single.clone()]);
        let _ = std::fs::remove_file(&bf_path);
        parsed
    };
    Some(final_paths)
}

/// Verifies that the process listening on `info.port` is genuinely the ClearDiff IPC server
/// (matching `info.pid`) before trusting the port or transmitting auth tokens / file paths.
fn probe_instance_ping(info: &InstanceInfo, timeout: Duration) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], info.port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, timeout) else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(timeout));
    let _ = stream.set_read_timeout(Some(timeout));
    if stream.write_all(b"{\"kind\":\"ping\"}\n").is_err() {
        return false;
    }
    let deadline = Instant::now() + timeout;
    let Some(reply) = read_ipc_line_bounded(&mut stream, 64, deadline) else {
        return false;
    };
    let trimmed = reply.trim();
    if trimmed == "CLEARDIFF_PONG" {
        return true;
    }
    if let Some(pid_str) = trimmed.strip_prefix("CLEARDIFF_PONG ") {
        return pid_str.trim().parse::<u32>().ok() == Some(info.pid);
    }
    false
}

fn try_send_instance_message(msg_builder: impl FnOnce(String) -> InstanceMessage) -> bool {
    let Ok(raw) = std::fs::read_to_string(instance_info_path()) else {
        return false;
    };
    let Ok(info) = serde_json::from_str::<InstanceInfo>(&raw) else {
        return false;
    };
    if !probe_instance_ping(&info, Duration::from_millis(200)) {
        return false;
    }
    let addr = SocketAddr::from(([127, 0, 0, 1], info.port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(250)) else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let msg = msg_builder(info.token);
    let Ok(payload) = serde_json::to_string(&msg) else {
        return false;
    };
    if stream.write_all(format!("{payload}\n").as_bytes()).is_err() {
        return false;
    }
    let deadline = Instant::now() + Duration::from_millis(500);
    read_ipc_line_bounded(&mut stream, 64, deadline).is_some_and(|ack| ack.trim() == "OK")
}

pub fn try_forward_compare_to_running_instance(args: &CliLaunchArgs) -> bool {
    let cloned = args.clone();
    try_send_instance_message(|token| InstanceMessage::OpenCompare {
        token,
        args: cloned,
    })
}

pub fn try_forward_license_to_running_instance(path: &str) -> bool {
    let owned = path.to_string();
    try_send_instance_message(|token| InstanceMessage::ImportLicense {
        token,
        path: owned,
    })
}

fn try_notify_running_instance(message: String) -> bool {
    try_send_instance_message(|token| InstanceMessage::ShellNotice { token, message })
}

fn is_existing_instance_alive(info_path: &Path) -> bool {
    let Ok(raw) = std::fs::read_to_string(info_path) else {
        return false;
    };
    let Ok(info) = serde_json::from_str::<InstanceInfo>(&raw) else {
        return false;
    };
    if info.pid == std::process::id() {
        return false;
    }
    probe_instance_ping(&info, Duration::from_millis(150))
}

/// Focuses the main window and dispatches a verified `.cdlic` license-import launch intent
/// either directly to the frontend event listener or into `AppState::pending_license_imports`
/// if the webview has not finished mounting yet.
pub fn dispatch_license_import(app: &tauri::AppHandle, path: String) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
    }
    let intent = inspect_license_file_intent(&path);
    let mut should_emit = true;
    if let Some(state) = app.try_state::<crate::commands::AppState>() {
        if let Ok(mut pending) = state.pending_license_imports.lock() {
            if !state.open_compare_listener_ready.load(Ordering::Acquire) {
                if pending.len() < 16 {
                    pending.push(intent.clone());
                }
                should_emit = false;
            }
        }
    }
    if should_emit {
        let _ = app.emit("cleardiff://import-license", &intent);
    }
}

/// Focuses the main window and dispatches a compare request either directly to the frontend event
/// listener or into `AppState::pending_open_compares` if the webview has not finished mounting yet.
pub fn dispatch_open_compare(app: &tauri::AppHandle, args: CliLaunchArgs) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
    }
    let mut should_emit = true;
    if let Some(state) = app.try_state::<crate::commands::AppState>() {
        if let Ok(mut pending) = state.pending_open_compares.lock() {
            if !state.open_compare_listener_ready.load(Ordering::Acquire) {
                if pending.len() < 64 {
                    pending.push(args.clone());
                }
                should_emit = false;
            }
        }
    }
    if should_emit {
        let _ = app.emit("cleardiff://open-compare", &args);
    }
}

/// Starts a lightweight localhost IPC listener so right-click shell invocations open tabs
/// directly inside an already-running ClearDiff window instead of spawning duplicate windows.
pub fn start_instance_ipc_server(app: tauri::AppHandle) {
    let info_path = instance_info_path();
    if is_existing_instance_alive(&info_path) {
        // Keep the primary instance's `instance.json` untouched so exiting a 2nd window never strands it.
        return;
    }
    let Ok(listener) = TcpListener::bind("127.0.0.1:0") else {
        return;
    };
    let Ok(local_addr) = listener.local_addr() else {
        return;
    };
    let token = uuid::Uuid::new_v4().to_string();
    let info = InstanceInfo {
        port: local_addr.port(),
        token: token.clone(),
        pid: std::process::id(),
    };
    if let Ok(json) = serde_json::to_string(&info) {
        let _ = write_private_file_atomic(&info_path, json.as_bytes());
    }

    let active_conns = Arc::new(AtomicUsize::new(0));
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            // Bound concurrent IPC handler threads to block local connection floods / Slowloris.
            let prev = active_conns.fetch_add(1, Ordering::AcqRel);
            if prev >= 8 {
                active_conns.fetch_sub(1, Ordering::AcqRel);
                drop(stream);
                continue;
            }
            let counter = Arc::clone(&active_conns);
            let app_clone = app.clone();
            let token_clone = token.clone();
            std::thread::spawn(move || {
                struct ConnGuard(Arc<AtomicUsize>);
                impl Drop for ConnGuard {
                    fn drop(&mut self) {
                        self.0.fetch_sub(1, Ordering::AcqRel);
                    }
                }
                let _guard = ConnGuard(counter);
                let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
                let deadline = Instant::now() + Duration::from_millis(1500);
                let Some(line) = read_ipc_line_bounded(&mut stream, 65_536, deadline) else {
                    return;
                };
                let trimmed = line.trim();
                if trimmed == "PING" {
                    let _ = stream
                        .write_all(format!("CLEARDIFF_PONG {}\n", std::process::id()).as_bytes());
                    return;
                }
                let Ok(msg) = serde_json::from_str::<InstanceMessage>(trimmed) else {
                    return;
                };
                match msg {
                    InstanceMessage::Ping => {
                        let _ = stream.write_all(
                            format!("CLEARDIFF_PONG {}\n", std::process::id()).as_bytes(),
                        );
                    }
                    InstanceMessage::OpenCompare {
                        token: req_token,
                        args,
                    } => {
                        if !constant_time_eq(req_token.as_bytes(), token_clone.as_bytes()) {
                            let _ = stream.write_all(b"DENIED\n");
                            return;
                        }
                        let _ = stream.write_all(b"OK\n");
                        dispatch_open_compare(&app_clone, args);
                    }
                    InstanceMessage::ImportLicense {
                        token: req_token,
                        path,
                    } => {
                        if !constant_time_eq(req_token.as_bytes(), token_clone.as_bytes()) {
                            let _ = stream.write_all(b"DENIED\n");
                            return;
                        }
                        let _ = stream.write_all(b"OK\n");
                        dispatch_license_import(&app_clone, path);
                    }
                    InstanceMessage::ShellNotice {
                        token: req_token,
                        message,
                    } => {
                        if !constant_time_eq(req_token.as_bytes(), token_clone.as_bytes()) {
                            let _ = stream.write_all(b"DENIED\n");
                            return;
                        }
                        let _ = stream.write_all(b"OK\n");
                        let _ = app_clone.emit("cleardiff://shell-notice", &message);
                    }
                }
            });
        }
    });
}

pub fn cleanup_instance_ipc_file() {
    let path = instance_info_path();
    if let Ok(raw) = std::fs::read_to_string(&path) {
        if let Ok(info) = serde_json::from_str::<InstanceInfo>(&raw) {
            if info.pid == std::process::id() {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

/// Early CLI handler for OS right-click context menu verbs & installer hooks.
pub fn handle_shell_cli_early() -> ShellEarlyAction {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        return ShellEarlyAction::Normal;
    }

    let first = args[0].as_str();
    match first {
        "--register-context-menu" => {
            let locale = args.get(1).map(String::as_str).unwrap_or("zh-CN");
            let code = match register_context_menu(locale) {
                Ok(_) => 0,
                Err(_) => 1,
            };
            ShellEarlyAction::Exit(code)
        }
        "--unregister-context-menu" => {
            let code = match unregister_context_menu() {
                Ok(_) => 0,
                Err(_) => 1,
            };
            ShellEarlyAction::Exit(code)
        }
        "--shell-select-left" => {
            if let Some(raw_path) = args.get(1) {
                let norm = normalize_shell_path(raw_path);
                write_saved_left_path(&norm);
                let _ = update_compare_with_left_menu(&norm);
                let name = basename_for_menu(&norm);
                let labels = shell_menu_labels(&read_saved_menu_locale());
                let notice = labels.selected_left_notice_tpl.replace("{name}", &name);
                let _ = try_notify_running_instance(notice);
            }
            ShellEarlyAction::Exit(0)
        }
        "--shell-compare-with-left" => {
            if let Some(raw_right) = args.get(1) {
                let right = normalize_shell_path(raw_right);
                let paths = match read_saved_left_path() {
                    Some(left) if !left.is_empty() => vec![left, right],
                    _ => vec![right],
                };
                if let Some(launch) = build_launch_args_from_paths(&paths) {
                    if try_forward_compare_to_running_instance(&launch) {
                        return ShellEarlyAction::Exit(0);
                    }
                    return ShellEarlyAction::LaunchGui(launch);
                }
            }
            ShellEarlyAction::Exit(0)
        }
        "--shell-compare" => {
            let raw_paths: Vec<String> = args
                .iter()
                .skip(1)
                .filter(|a| !a.trim().is_empty())
                .map(|a| normalize_shell_path(a))
                .collect();
            if raw_paths.is_empty() {
                return ShellEarlyAction::Normal;
            }
            let Some(collected) = collect_batched_shell_paths(raw_paths) else {
                return ShellEarlyAction::Exit(0);
            };
            if collected.len() == 1 && is_license_file_path(&collected[0]) {
                if try_forward_license_to_running_instance(&collected[0]) {
                    return ShellEarlyAction::Exit(0);
                }
                return ShellEarlyAction::ImportLicense(collected[0].clone());
            }
            if collected.len() == 1 && !is_patch_file_path(&collected[0]) {
                write_saved_left_path(&collected[0]);
                let _ = update_compare_with_left_menu(&collected[0]);
            }
            if let Some(launch) = build_launch_args_from_paths(&collected) {
                if try_forward_compare_to_running_instance(&launch) {
                    return ShellEarlyAction::Exit(0);
                }
                return ShellEarlyAction::LaunchGui(launch);
            }
            ShellEarlyAction::Normal
        }
        _ => ShellEarlyAction::Normal,
    }
}

// ============================================================================
// Platform-specific OS Right-Click Context Menu Registration
// ============================================================================

#[cfg(target_os = "windows")]
mod platform_menu {
    use super::*;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ};
    use winreg::RegKey;

    const KEY_COMPARE: &str = r"Software\Classes\AllFilesystemObjects\shell\ClearDiffCompare";
    const KEY_SELECT_LEFT: &str =
        r"Software\Classes\AllFilesystemObjects\shell\ClearDiffSelectLeft";
    const KEY_COMPARE_WITH_LEFT: &str =
        r"Software\Classes\AllFilesystemObjects\shell\ClearDiffCompareWithLeft";

    fn current_exe_str() -> Result<String, String> {
        let exe = current_app_exe_path().map_err(|e| e.to_string())?;
        Ok(clean_display_path(&exe))
    }

    pub fn register(locale: &str) -> Result<ShellMenuStatus, String> {
        let exe = current_exe_str()?;
        let labels = shell_menu_labels(locale);
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let icon_val = format!("\"{exe}\",0");

        // Verb 1: Direct compare (works on 2+ selected files/folders AND single item)
        {
            let (key, _) = hkcu.create_subkey(KEY_COMPARE).map_err(|e| e.to_string())?;
            let label = labels.compare;
            key.set_value("", &label).map_err(|e| e.to_string())?;
            key.set_value("Icon", &icon_val)
                .map_err(|e| e.to_string())?;
            key.set_value("MultiSelectModel", &"Player")
                .map_err(|e| e.to_string())?;
            let (cmd, _) = key.create_subkey("command").map_err(|e| e.to_string())?;
            cmd.set_value("", &format!("\"{exe}\" --shell-compare \"%1\""))
                .map_err(|e| e.to_string())?;
        }

        // Verb 2: Select Left Side (2-step cross-folder comparison workflow)
        {
            let (key, _) = hkcu
                .create_subkey(KEY_SELECT_LEFT)
                .map_err(|e| e.to_string())?;
            let label = labels.select_left;
            key.set_value("", &label).map_err(|e| e.to_string())?;
            key.set_value("Icon", &icon_val)
                .map_err(|e| e.to_string())?;
            key.set_value("MultiSelectModel", &"Single")
                .map_err(|e| e.to_string())?;
            let (cmd, _) = key.create_subkey("command").map_err(|e| e.to_string())?;
            cmd.set_value("", &format!("\"{exe}\" --shell-select-left \"%1\""))
                .map_err(|e| e.to_string())?;
        }

        // Refresh Verb 3 if a saved left item already exists
        if let Some(left) = read_saved_left_path() {
            let _ = update_compare_with_left(&left, locale);
        }

        Ok(status())
    }

    pub fn update_compare_with_left(left_path: &str, locale: &str) -> Result<(), String> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        // Only write dynamic verb if ClearDiff context menu is registered
        if hkcu.open_subkey_with_flags(KEY_COMPARE, KEY_READ).is_err() {
            return Ok(());
        }
        let exe = current_exe_str()?;
        let icon_val = format!("\"{exe}\",0");
        let short_name = basename_for_menu(left_path);
        let labels = shell_menu_labels(locale);
        let label = labels.compare_with_tpl.replace("{name}", &short_name);
        let (key, _) = hkcu
            .create_subkey(KEY_COMPARE_WITH_LEFT)
            .map_err(|e| e.to_string())?;
        key.set_value("", &label).map_err(|e| e.to_string())?;
        key.set_value("Icon", &icon_val)
            .map_err(|e| e.to_string())?;
        key.set_value("MultiSelectModel", &"Single")
            .map_err(|e| e.to_string())?;
        let (cmd, _) = key.create_subkey("command").map_err(|e| e.to_string())?;
        cmd.set_value("", &format!("\"{exe}\" --shell-compare-with-left \"%1\""))
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn unregister() -> Result<ShellMenuStatus, String> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        for sub in [KEY_COMPARE, KEY_SELECT_LEFT, KEY_COMPARE_WITH_LEFT] {
            let _ = hkcu.delete_subkey_all(sub);
        }
        Ok(status())
    }

    pub fn status() -> ShellMenuStatus {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let registered = hkcu.open_subkey_with_flags(KEY_COMPARE, KEY_READ).is_ok();
        ShellMenuStatus {
            supported: true,
            registered,
            platform: "windows".into(),
            detail: "HKCU\\Software\\Classes\\AllFilesystemObjects\\shell\\ClearDiffCompare".into(),
            saved_left_path: read_saved_left_path(),
        }
    }
}

#[cfg(target_os = "macos")]
mod platform_menu {
    use super::*;

    fn workflow_dir() -> Result<PathBuf, String> {
        let home = std::env::var_os("HOME").ok_or_else(|| "HOME not set".to_string())?;
        Ok(PathBuf::from(home)
            .join("Library")
            .join("Services")
            .join("Compare with ClearDiff.workflow"))
    }

    fn escape_xml(s: &str) -> String {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    }

    fn flush_macos_services_cache() {
        let _ = std::process::Command::new("/System/Library/CoreServices/pbs")
            .arg("-flush")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }

    pub fn register(locale: &str) -> Result<ShellMenuStatus, String> {
        let exe = current_app_exe_path().map_err(|e| e.to_string())?;
        let exe_str = clean_display_path(&exe).replace('\'', "'\\''");
        let wf = workflow_dir()?;
        let contents = wf.join("Contents");
        std::fs::create_dir_all(&contents).map_err(|e| e.to_string())?;

        let menu_title = escape_xml(shell_menu_labels(locale).compare);
        let info_plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>NSServices</key>
  <array>
    <dict>
      <key>NSMenuItem</key>
      <dict>
        <key>default</key>
        <string>{menu_title}</string>
      </dict>
      <key>NSMessage</key>
      <string>runWorkflowAsService</string>
      <key>NSSendFileTypes</key>
      <array>
        <string>public.item</string>
      </array>
    </dict>
  </array>
</dict>
</plist>
"#
        );
        let script = format!("'{exe_str}' --shell-compare \"$@\" >/dev/null 2>&1 &");
        let doc_wflow = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>AMApplicationBuild</key><string>523</string>
  <key>AMApplicationVersion</key><string>2.10</string>
  <key>AMDocumentVersion</key><string>2</string>
  <key>actions</key>
  <array>
    <dict>
      <key>action</key>
      <dict>
        <key>AMAccepts</key><dict><key>Container</key><string>List</string><key>Optional</key><true/><key>Types</key><array><string>com.apple.cocoa.string</string></array></dict>
        <key>AMActionVersion</key><string>2.0.3</string>
        <key>AMApplication</key><array><string>Automator</string></array>
        <key>AMParameterProperties</key><dict><key>COMMAND_STRING</key><dict/><key>CheckedForUserDefaultShell</key><dict/><key>inputMethod</key><dict/><key>shell</key><dict/><key>source</key><dict/></dict>
        <key>AMProvides</key><dict><key>Container</key><string>List</string><key>Types</key><array><string>com.apple.cocoa.string</string></array></dict>
        <key>ActionBundlePath</key><string>/System/Library/Automator/Run Shell Script.action</string>
        <key>ActionName</key><string>Run Shell Script</string>
        <key>ActionParameters</key>
        <dict>
          <key>COMMAND_STRING</key><string>{}</string>
          <key>CheckedForUserDefaultShell</key><true/>
          <key>inputMethod</key><integer>1</integer>
          <key>shell</key><string>/bin/zsh</string>
          <key>source</key><string></string>
        </dict>
        <key>BundleIdentifier</key><string>com.apple.RunShellScript</string>
        <key>CFBundleVersion</key><string>2.0.3</string>
        <key>Class Name</key><string>RunShellScriptAction</string>
        <key>InputUUID</key><string>A1B2C3D4-0001-4000-8000-000000000001</string>
        <key>OutputUUID</key><string>A1B2C3D4-0002-4000-8000-000000000002</string>
        <key>UUID</key><string>A1B2C3D4-0003-4000-8000-000000000003</string>
      </dict>
    </dict>
  </array>
  <key>workflowMetaData</key>
  <dict>
    <key>applicationBundleIDsByPath</key><dict/>
    <key>applicationPaths</key><array/>
    <key>inputTypeIdentifier</key><string>com.apple.Automator.fileSystemObject</string>
    <key>outputTypeIdentifier</key><string>com.apple.Automator.nothing</string>
    <key>presentationMode</key><integer>15</integer>
    <key>processesInput</key><integer>0</integer>
    <key>serviceInputTypeIdentifier</key><string>com.apple.Automator.fileSystemObject</string>
    <key>serviceOutputTypeIdentifier</key><string>com.apple.Automator.nothing</string>
    <key>workflowTypeIdentifier</key><string>com.apple.Automator.servicesMenu</string>
  </dict>
</dict>
</plist>
"#,
            escape_xml(&script)
        );
        std::fs::write(contents.join("Info.plist"), info_plist).map_err(|e| e.to_string())?;
        std::fs::write(contents.join("document.wflow"), doc_wflow).map_err(|e| e.to_string())?;
        flush_macos_services_cache();
        Ok(status())
    }

    pub fn update_compare_with_left(_left_path: &str, _locale: &str) -> Result<(), String> {
        Ok(())
    }

    pub fn unregister() -> Result<ShellMenuStatus, String> {
        if let Ok(wf) = workflow_dir() {
            let _ = std::fs::remove_dir_all(wf);
        }
        flush_macos_services_cache();
        Ok(status())
    }

    pub fn status() -> ShellMenuStatus {
        let wf = workflow_dir().ok();
        let registered = wf
            .as_ref()
            .is_some_and(|p| p.join("Contents/Info.plist").is_file());
        ShellMenuStatus {
            supported: true,
            registered,
            platform: "macos".into(),
            detail: wf
                .map(|p| clean_display_path(&p))
                .unwrap_or_else(|| "~/Library/Services/Compare with ClearDiff.workflow".into()),
            saved_left_path: read_saved_left_path(),
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod platform_menu {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn nautilus_script_path() -> Result<PathBuf, String> {
        let home = std::env::var_os("HOME").ok_or_else(|| "HOME not set".to_string())?;
        Ok(PathBuf::from(home).join(".local/share/nautilus/scripts/Compare with ClearDiff"))
    }

    fn kde_servicemenu_path() -> Result<PathBuf, String> {
        let home = std::env::var_os("HOME").ok_or_else(|| "HOME not set".to_string())?;
        Ok(PathBuf::from(home).join(".local/share/kio/servicemenus/cleardiff-compare.desktop"))
    }

    fn kde5_servicemenu_path() -> Result<PathBuf, String> {
        let home = std::env::var_os("HOME").ok_or_else(|| "HOME not set".to_string())?;
        Ok(PathBuf::from(home)
            .join(".local/share/kservices5/ServiceMenus/cleardiff-compare.desktop"))
    }

    pub fn register(locale: &str) -> Result<ShellMenuStatus, String> {
        let exe = current_app_exe_path().map_err(|e| e.to_string())?;
        let exe_str = clean_display_path(&exe).replace('\'', "'\\''");
        let labels = shell_menu_labels(locale);

        // 1. GNOME Nautilus / Nemo script
        let nautilus = nautilus_script_path()?;
        if let Some(p) = nautilus.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        let script = format!(
            "#!/usr/bin/env bash\nmapfile -t paths <<< \"$NAUTILUS_SCRIPT_SELECTED_FILE_PATHS\"\nargs=()\nfor p in \"${{paths[@]}}\"; do\n  [ -n \"$p\" ] && args+=(\"$p\")\ndone\nif [ ${{#args[@]}} -gt 0 ]; then\n  '{exe_str}' --shell-compare \"${{args[@]}}\" >/dev/null 2>&1 &\nfi\n"
        );
        std::fs::write(&nautilus, script).map_err(|e| e.to_string())?;
        let _ = std::fs::set_permissions(&nautilus, std::fs::Permissions::from_mode(0o755));

        // 2. KDE Dolphin (Plasma 6 + Plasma 5) / UOS / Kylin service menus
        let kde = kde_servicemenu_path()?;
        if let Some(p) = kde.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        let label = labels.compare;
        let raw_exe = clean_display_path(&exe);
        if raw_exe.chars().any(|c| c.is_control()) {
            return Err("Executable path contains illegal control characters".to_string());
        }
        // Apply freedesktop Desktop Entry Exec double-quote escaping (\, ", `, $, and % -> %%).
        let mut desktop_exe = String::with_capacity(raw_exe.len() + 8);
        for ch in raw_exe.chars() {
            match ch {
                '\\' | '"' | '`' | '$' => {
                    desktop_exe.push('\\');
                    desktop_exe.push(ch);
                }
                '%' => desktop_exe.push_str("%%"),
                _ => desktop_exe.push(ch),
            }
        }
        let localized_names = concat!(
            "Name[zh_CN]=使用 ClearDiff 对比\n",
            "Name[zh_TW]=使用 ClearDiff 比較\n",
            "Name[zh_HK]=使用 ClearDiff 比較\n",
            "Name[en]=Compare with ClearDiff\n",
            "Name[es]=Comparar con ClearDiff\n",
            "Name[fr]=Comparer avec ClearDiff\n",
            "Name[pt_BR]=Comparar com ClearDiff\n",
            "Name[ru]=Сравнить в ClearDiff\n",
            "Name[ar]=المقارنة باستخدام ClearDiff\n",
            "Name[hi]=ClearDiff से तुलना करें\n",
            "Name[bn]=ClearDiff দিয়ে তুলনা করুন\n",
            "Name[id]=Bandingkan dengan ClearDiff\n",
        );
        let desktop6 = format!(
            "[Desktop Entry]\nType=Service\nMimeType=all/all;\nActions=ClearDiffCompare;\n\n[Desktop Action ClearDiffCompare]\nName={label}\n{localized_names}Icon=cleardiff\nExec=\"{desktop_exe}\" --shell-compare %F\n"
        );
        std::fs::write(&kde, desktop6).map_err(|e| e.to_string())?;
        let _ = std::fs::set_permissions(&kde, std::fs::Permissions::from_mode(0o755));

        let kde5 = kde5_servicemenu_path()?;
        if let Some(p) = kde5.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        let desktop5 = format!(
            "[Desktop Entry]\nType=Service\nX-KDE-ServiceTypes=KonqPopupMenu/Plugin\nMimeType=all/all;\nActions=ClearDiffCompare;\n\n[Desktop Action ClearDiffCompare]\nName={label}\n{localized_names}Icon=cleardiff\nExec=\"{desktop_exe}\" --shell-compare %F\n"
        );
        std::fs::write(&kde5, desktop5).map_err(|e| e.to_string())?;
        let _ = std::fs::set_permissions(&kde5, std::fs::Permissions::from_mode(0o755));

        Ok(status())
    }

    pub fn update_compare_with_left(_left_path: &str, _locale: &str) -> Result<(), String> {
        Ok(())
    }

    pub fn unregister() -> Result<ShellMenuStatus, String> {
        if let Ok(p) = nautilus_script_path() {
            let _ = std::fs::remove_file(p);
        }
        if let Ok(p) = kde_servicemenu_path() {
            let _ = std::fs::remove_file(p);
        }
        if let Ok(p) = kde5_servicemenu_path() {
            let _ = std::fs::remove_file(p);
        }
        Ok(status())
    }

    pub fn status() -> ShellMenuStatus {
        let registered = nautilus_script_path().is_ok_and(|p| p.is_file())
            || kde_servicemenu_path().is_ok_and(|p| p.is_file())
            || kde5_servicemenu_path().is_ok_and(|p| p.is_file());
        ShellMenuStatus {
            supported: true,
            registered,
            platform: "linux".into(),
            detail: "~/.local/share/nautilus/scripts, ~/.local/share/kio/servicemenus & ~/.local/share/kservices5/ServiceMenus".into(),
            saved_left_path: read_saved_left_path(),
        }
    }
}

pub fn register_context_menu(locale: &str) -> Result<ShellMenuStatus, String> {
    write_saved_menu_locale(locale);
    platform_menu::register(locale)
}

pub fn unregister_context_menu() -> Result<ShellMenuStatus, String> {
    platform_menu::unregister()
}

pub fn get_context_menu_status() -> ShellMenuStatus {
    platform_menu::status()
}

fn update_compare_with_left_menu(left_path: &str) -> Result<(), String> {
    let locale = read_saved_menu_locale();
    platform_menu::update_compare_with_left(left_path, &locale)
}

// ============================================================================
// Windows 11 Modern IExplorerCommand Sparse Package Manifest Generator
// ============================================================================

/// Stable COM CLSIDs for ClearDiff's Windows 11 top-level modern context menu verbs.
pub const WIN11_CLSID_COMPARE: &str = "7C9E6679-7425-40DE-944B-E07FC1F90AE7";
pub const WIN11_CLSID_SELECT_LEFT: &str = "7C9E6679-7425-40DE-944B-E07FC1F90AE8";
pub const WIN11_CLSID_COMPARE_WITH_LEFT: &str = "7C9E6679-7425-40DE-944B-E07FC1F90AE9";

fn normalize_msix_four_part_version(raw: &str) -> String {
    let cleaned = raw
        .trim()
        .trim_start_matches(['v', 'V'])
        .split(['-', '+'])
        .next()
        .unwrap_or("");
    let mut parts: Vec<u16> = cleaned
        .split('.')
        .filter(|s| !s.is_empty())
        .take(4)
        .filter_map(|s| s.parse::<u16>().ok())
        .collect();
    if parts.is_empty() {
        return "1.12.0.0".to_string();
    }
    while parts.len() < 4 {
        parts.push(0);
    }
    format!("{}.{}.{}.{}", parts[0], parts[1], parts[2], parts[3])
}

fn sanitize_manifest_exe_name(exe_name: &str) -> String {
    let leaf = exe_name
        .trim()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .trim();
    let cleaned: String = leaf
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '<' | '>' | '"' | '\'' | '&' | '|' | ';' | '?'))
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "ClearDiff.exe".to_string()
    } else {
        cleaned
    }
}

fn xml_escape_attr(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// Builds a standards-compliant Windows 11 MSIX Sparse Package `AppxManifest.xml` declaring
/// `uap10:AllowExternalContent` and `desktop4:FileExplorerContextMenus` `IExplorerCommand` verbs
/// (`ClearDiffCompare`, `ClearDiffSelectLeft` / Compare Left, and `ClearDiffCompareWithLeft` /
/// Compare with Left) for both files (`*`) and folders (`Directory`).
pub fn build_win11_sparse_package_manifest(app_version: &str, exe_name: &str) -> String {
    let version = normalize_msix_four_part_version(app_version);
    let safe_exe = xml_escape_attr(&sanitize_manifest_exe_name(exe_name));

    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<Package
  xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10"
  xmlns:uap="http://schemas.microsoft.com/appx/manifest/uap/windows10"
  xmlns:uap10="http://schemas.microsoft.com/appx/manifest/uap/windows10/10"
  xmlns:rescap="http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities"
  xmlns:desktop4="http://schemas.microsoft.com/appx/manifest/desktop/windows10/4"
  xmlns:desktop5="http://schemas.microsoft.com/appx/manifest/desktop/windows10/5"
  xmlns:com="http://schemas.microsoft.com/appx/manifest/com/windows10"
  IgnorableNamespaces="uap uap10 rescap desktop4 desktop5 com">

  <Identity
    Name="cn.fwpt.ClearDiff.ShellMenu"
    Publisher="CN=fwpt.cn"
    Version="{version}"
    ProcessorArchitecture="neutral" />

  <Properties>
    <DisplayName>ClearDiff</DisplayName>
    <PublisherDisplayName>fwpt.cn</PublisherDisplayName>
    <Logo>Assets\StoreLogo.png</Logo>
    <uap10:AllowExternalContent>true</uap10:AllowExternalContent>
  </Properties>

  <Dependencies>
    <TargetDeviceFamily Name="Windows.Desktop" MinVersion="10.0.19041.0" MaxVersionTested="10.0.26100.0" />
  </Dependencies>

  <Resources>
    <Resource Language="zh-CN" />
    <Resource Language="en-US" />
  </Resources>

  <Applications>
    <Application
      Id="ClearDiffApp"
      Executable="{safe_exe}"
      uap10:TrustLevel="mediumIL"
      uap10:RuntimeBehavior="win32App">
      <uap:VisualElements
        DisplayName="ClearDiff"
        Description="ClearDiff File and Folder Compare"
        BackgroundColor="transparent"
        Square150x150Logo="Assets\Square150x150Logo.png"
        Square44x44Logo="Assets\Square44x44Logo.png"
        AppListEntry="none" />
      <Extensions>
        <desktop4:Extension Category="windows.fileExplorerContextMenus">
          <desktop4:FileExplorerContextMenus>
            <desktop5:ItemType Type="*">
              <desktop5:Verb Id="ClearDiffCompare" Clsid="{WIN11_CLSID_COMPARE}" />
              <desktop5:Verb Id="ClearDiffSelectLeft" Clsid="{WIN11_CLSID_SELECT_LEFT}" />
              <desktop5:Verb Id="ClearDiffCompareWithLeft" Clsid="{WIN11_CLSID_COMPARE_WITH_LEFT}" />
            </desktop5:ItemType>
            <desktop5:ItemType Type="Directory">
              <desktop5:Verb Id="ClearDiffCompare" Clsid="{WIN11_CLSID_COMPARE}" />
              <desktop5:Verb Id="ClearDiffSelectLeft" Clsid="{WIN11_CLSID_SELECT_LEFT}" />
              <desktop5:Verb Id="ClearDiffCompareWithLeft" Clsid="{WIN11_CLSID_COMPARE_WITH_LEFT}" />
            </desktop5:ItemType>
          </desktop4:FileExplorerContextMenus>
        </desktop4:Extension>
        <com:Extension Category="windows.comServer">
          <com:ComServer>
            <com:SurrogateServer DisplayName="ClearDiff Explorer Command Server">
              <com:Class Id="{WIN11_CLSID_COMPARE}" Path="ClearDiffShellExt.dll" ThreadingModel="STA" />
              <com:Class Id="{WIN11_CLSID_SELECT_LEFT}" Path="ClearDiffShellExt.dll" ThreadingModel="STA" />
              <com:Class Id="{WIN11_CLSID_COMPARE_WITH_LEFT}" Path="ClearDiffShellExt.dll" ThreadingModel="STA" />
            </com:SurrogateServer>
          </com:ComServer>
        </com:Extension>
      </Extensions>
    </Application>
  </Applications>

  <Capabilities>
    <rescap:Capability Name="runFullTrust" />
    <rescap:Capability Name="unvirtualizedResources" />
  </Capabilities>
</Package>
"#
    )
}

/// Exports the Windows 11 modern top-level context menu sparse package files (`AppxManifest.xml`
/// plus register/unregister PowerShell helpers) atomically into `target_dir`.
pub fn export_win11_modern_menu_package_files(
    target_dir: &Path,
    app_version: &str,
) -> Result<Vec<PathBuf>, String> {
    validate_path(target_dir).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(target_dir)
        .map_err(|e| format!("无法创建 Windows 11 右键菜单打包目录: {e}"))?;

    let manifest_path = target_dir.join("AppxManifest.xml");
    let register_script_path = target_dir.join("register-win11-context-menu.ps1");
    let unregister_script_path = target_dir.join("unregister-win11-context-menu.ps1");

    let manifest_xml = build_win11_sparse_package_manifest(app_version, "ClearDiff.exe");
    let register_ps1 = concat!(
        "param(\n",
        "  [Parameter(Mandatory=$true)]\n",
        "  [string]$InstallDir\n",
        ")\n",
        "$ErrorActionPreference = 'Stop'\n",
        "$manifest = Join-Path $PSScriptRoot 'AppxManifest.xml'\n",
        "Add-AppxPackage -Register $manifest -ExternalLocation $InstallDir\n",
        "Write-Host 'ClearDiff Windows 11 modern context menu registered.'\n",
    );
    let unregister_ps1 = concat!(
        "$ErrorActionPreference = 'Stop'\n",
        "Get-AppxPackage -Name 'cn.fwpt.ClearDiff.ShellMenu' | Remove-AppxPackage\n",
        "Write-Host 'ClearDiff Windows 11 modern context menu removed.'\n",
    );

    cleardiff_core::atomic_write_bytes(&manifest_path, manifest_xml.as_bytes())
        .map_err(|e| format!("写入 AppxManifest.xml 失败: {e}"))?;
    cleardiff_core::atomic_write_bytes(&register_script_path, register_ps1.as_bytes())
        .map_err(|e| format!("写入注册脚本失败: {e}"))?;
    cleardiff_core::atomic_write_bytes(&unregister_script_path, unregister_ps1.as_bytes())
        .map_err(|e| format!("写入卸载脚本失败: {e}"))?;

    Ok(vec![
        manifest_path,
        register_script_path,
        unregister_script_path,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_launch_args_detects_folders_files_and_three_way() {
        let tmp = std::env::temp_dir().join(format!("cleardiff_shell_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let d1 = tmp.join("dir_a");
        let d2 = tmp.join("dir_b");
        let d3 = tmp.join("dir_base");
        std::fs::create_dir_all(&d1).unwrap();
        std::fs::create_dir_all(&d2).unwrap();
        std::fs::create_dir_all(&d3).unwrap();
        let f1 = tmp.join("a.ts");
        let f2 = tmp.join("b.ts");
        std::fs::write(&f1, "const a = 1;").unwrap();
        std::fs::write(&f2, "const a = 2;").unwrap();

        let two_dirs =
            build_launch_args_from_paths(&[clean_display_path(&d1), clean_display_path(&d2)])
                .unwrap();
        assert_eq!(two_dirs.kind, SessionKind::FolderCompare);

        let three_dirs = build_launch_args_from_paths(&[
            clean_display_path(&d1),
            clean_display_path(&d2),
            clean_display_path(&d3),
        ])
        .unwrap();
        assert_eq!(three_dirs.kind, SessionKind::FolderMerge);
        assert!(three_dirs.base_path.is_some());

        let two_files =
            build_launch_args_from_paths(&[clean_display_path(&f1), clean_display_path(&f2)])
                .unwrap();
        assert_eq!(two_files.kind, SessionKind::TextCompare);

        let one_dir = build_launch_args_from_paths(&[clean_display_path(&d1)]).unwrap();
        assert_eq!(one_dir.kind, SessionKind::FolderCompare);
        assert!(one_dir.right_path.is_empty());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn build_launch_args_routes_reg_files_to_registry_compare() {
        let single = build_launch_args_from_paths(&["C:\\exports\\before.reg".into()])
            .expect("single .reg should launch RegistryCompare");
        assert_eq!(single.kind, SessionKind::RegistryCompare);
        assert_eq!(single.left_path, "C:\\exports\\before.reg");
        assert!(single.right_path.is_empty());

        let pair = build_launch_args_from_paths(&[
            "C:\\exports\\before.REG".into(),
            "C:\\exports\\after.reg".into(),
        ])
        .expect("pair of .reg files should launch RegistryCompare");
        assert_eq!(pair.kind, SessionKind::RegistryCompare);
        assert_eq!(pair.left_path, "C:\\exports\\before.REG");
        assert_eq!(pair.right_path, "C:\\exports\\after.reg");

        let reg_and_live = build_launch_args_from_paths(&[
            "C:\\exports\\before.reg".into(),
            "reg://HKCU\\Software\\ClearDiff".into(),
        ])
        .expect(".reg + live reg:// should launch RegistryCompare");
        assert_eq!(reg_and_live.kind, SessionKind::RegistryCompare);
    }

    #[test]
    fn basename_for_menu_truncates_long_names_cleanly() {
        let short = basename_for_menu("C:\\work\\RockVault-data");
        assert_eq!(short, "RockVault-data");
        let long = basename_for_menu(
            "/tmp/a_very_very_long_folder_name_that_exceeds_thirty_six_characters_total",
        );
        assert!(long.ends_with("..."));
        assert!(long.chars().count() <= 36);
    }

    #[test]
    fn fixes_windows_drive_root_quote_escaping() {
        assert_eq!(strip_shell_quotes_and_drive_root("D:\""), "D:\\");
        assert_eq!(strip_shell_quotes_and_drive_root("\"D:\\\""), "D:\\");
        assert_eq!(
            strip_shell_quotes_and_drive_root("C:\\work\\a.txt"),
            "C:\\work\\a.txt"
        );
    }

    #[test]
    fn instance_ping_rejects_foreign_ports_and_accepts_matching_pong() {
        let spawn_responder = |response: &'static [u8]| -> u16 {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            std::thread::spawn(move || {
                if let Ok((mut stream, _)) = listener.accept() {
                    let mut buf = [0u8; 256];
                    let _ = stream.read(&mut buf);
                    if !response.is_empty() {
                        let _ = stream.write_all(response);
                    }
                }
            });
            port
        };

        let foreign_port = spawn_responder(b"HTTP/1.1 400 Bad Request\r\n");
        let foreign = InstanceInfo {
            port: foreign_port,
            token: "secret".into(),
            pid: 999_999,
        };
        assert!(!probe_instance_ping(&foreign, Duration::from_millis(250)));

        let silent_port = spawn_responder(b"");
        let silent = InstanceInfo {
            port: silent_port,
            token: "secret".into(),
            pid: 999_999,
        };
        assert!(!probe_instance_ping(&silent, Duration::from_millis(250)));

        let wrong_pid_port = spawn_responder(b"CLEARDIFF_PONG 12345\n");
        let wrong_pid = InstanceInfo {
            port: wrong_pid_port,
            token: "secret".into(),
            pid: 54321,
        };
        assert!(!probe_instance_ping(&wrong_pid, Duration::from_millis(250)));

        let valid_port = spawn_responder(b"CLEARDIFF_PONG 54321\n");
        let valid = InstanceInfo {
            port: valid_port,
            token: "secret".into(),
            pid: 54321,
        };
        assert!(probe_instance_ping(&valid, Duration::from_millis(250)));
    }

    #[test]
    fn shell_menu_labels_localize_zh_tw_and_global_locales() {
        let tw = shell_menu_labels("zh-TW");
        assert_eq!(tw.compare, "使用 ClearDiff 比較");
        assert!(tw.select_left.contains("左側比對項目"));
        assert!(!tw.compare.contains('对'));

        let cn = shell_menu_labels("zh-CN");
        assert_eq!(cn.compare, "使用 ClearDiff 对比");

        let en = shell_menu_labels("en-US");
        assert_eq!(en.compare, "Compare with ClearDiff");

        let ar = shell_menu_labels("ar-SA");
        assert!(ar.compare.contains("ClearDiff"));
        assert!(!ar.compare.contains("Compare"));
    }

    #[test]
    fn handles_cdsnap_and_cdlic_double_click_launch_intents() {
        let tmp = std::env::temp_dir().join(format!("cleardiff_assoc_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let snap1 = tmp.join("baseline.cdsnap");
        let snap2 = tmp.join("current.CDSNAP");
        let dir = tmp.join("project");
        let lic = tmp.join("corp.cdlic");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&snap1, "{}").unwrap();
        std::fs::write(&snap2, "{}").unwrap();
        std::fs::write(&lic, "CLEARDIFF1.invalid.sig").unwrap();

        let s1 = clean_display_path(&snap1);
        let s2 = clean_display_path(&snap2);
        let d = clean_display_path(&dir);
        let l = clean_display_path(&lic);

        // Single .cdsnap -> FolderCompare with snapshot preloaded on left
        let one_snap =
            build_launch_args_from_paths(std::slice::from_ref(&s1)).expect("single .cdsnap");
        assert_eq!(one_snap.kind, SessionKind::FolderCompare);
        assert_eq!(one_snap.left_path, s1);
        assert!(one_snap.right_path.is_empty());

        // Two args (.cdsnap + dir or .cdsnap + .cdsnap) -> FolderCompare
        let snap_vs_dir =
            build_launch_args_from_paths(&[s1.clone(), d.clone()]).expect("snap + dir");
        assert_eq!(snap_vs_dir.kind, SessionKind::FolderCompare);
        assert_eq!(snap_vs_dir.left_path, s1);
        assert_eq!(snap_vs_dir.right_path, d);

        let snap_vs_snap =
            build_launch_args_from_paths(&[s1.clone(), s2.clone()]).expect("snap + snap");
        assert_eq!(snap_vs_snap.kind, SessionKind::FolderCompare);

        // Single .cdlic -> NOT opened as TextCompare; inspected as license import intent
        assert!(is_license_file_path(&l));
        assert!(build_launch_args_from_paths(std::slice::from_ref(&l)).is_none());
        let intent = inspect_license_file_intent(&l);
        assert_eq!(intent.path, l);
        assert!(!intent.valid);
        assert_eq!(intent.state, "invalid");
        assert!(intent.error.is_some());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn builds_and_exports_win11_sparse_package_manifest_files() {
        let xml = build_win11_sparse_package_manifest("v1.12.0-rc1", r"C:\Apps\ClearDiff.exe");
        assert!(xml.contains("Version=\"1.12.0.0\""));
        assert!(xml.contains("Executable=\"ClearDiff.exe\""));
        assert!(xml.contains("<uap10:AllowExternalContent>true</uap10:AllowExternalContent>"));
        assert!(xml.contains("<desktop4:FileExplorerContextMenus>"));
        assert!(xml.contains("<desktop5:ItemType Type=\"*\">"));
        assert!(xml.contains("<desktop5:ItemType Type=\"Directory\">"));
        assert!(xml.contains("Id=\"ClearDiffCompare\""));
        assert!(xml.contains("Id=\"ClearDiffSelectLeft\""));
        assert!(xml.contains("Id=\"ClearDiffCompareWithLeft\""));
        assert!(xml.contains("Category=\"windows.comServer\""));

        // Fallback & XML escaping guards
        let fallback_xml = build_win11_sparse_package_manifest("", "../\"bad&<>.exe");
        assert!(fallback_xml.contains("Version=\"1.12.0.0\""));
        assert!(!fallback_xml.contains("../"));
        assert!(!fallback_xml.contains("&<>"));

        // Export to temp directory and verify traversal rejection
        assert!(export_win11_modern_menu_package_files(Path::new("../escape"), "1.12.0").is_err());

        let tmp = std::env::temp_dir().join(format!(
            "cleardiff_win11_sparse_pkg_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let files = export_win11_modern_menu_package_files(&tmp, "1.12.0")
            .expect("export win11 sparse package files");
        assert_eq!(files.len(), 3);
        assert!(files.iter().all(|p| p.is_file()));

        let manifest_content = std::fs::read_to_string(&files[0]).unwrap();
        assert!(manifest_content.contains("Version=\"1.12.0.0\""));
        assert!(manifest_content.contains("uap10:AllowExternalContent"));
        let reg_ps1 = std::fs::read_to_string(&files[1]).unwrap();
        assert!(reg_ps1.contains("Add-AppxPackage"));
        assert!(reg_ps1.contains("-ExternalLocation"));
        let unreg_ps1 = std::fs::read_to_string(&files[2]).unwrap();
        assert!(unreg_ps1.contains("Remove-AppxPackage"));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
