//! One-click IDE and VCS external diff/merge tool detection and registration.
//!
//! Supported integrations:
//! - TortoiseGit (Windows registry `HKCU\Software\TortoiseGit`)
//! - TortoiseSVN (Windows registry `HKCU\Software\TortoiseSVN`)
//! - Subversion (SVN) CLI (`~/.subversion/config` / `%APPDATA%\Subversion\config`)
//! - Visual Studio Code user `settings.json`
//! - JetBrains IDEs (`options/diff.external.xml`)
//!
//! Every mutating operation creates a `.cleardiff.bak` safety backup before touching
//! existing user files or registry values and uses safe option termination (`--`).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

const JETBRAINS_PRODUCT_PREFIXES: &[&str] = &[
    "IntelliJIdea",
    "IdeaIC",
    "PyCharm",
    "PyCharmCE",
    "WebStorm",
    "GoLand",
    "CLion",
    "Rider",
    "PhpStorm",
    "RubyMine",
    "DataGrip",
    "RustRover",
    "Aqua",
    "AndroidStudio",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IdeVcsToolStatus {
    pub id: String,
    pub name: String,
    pub supported: bool,
    pub installed: bool,
    pub registered: bool,
    pub config_paths: Vec<String>,
    pub backup_paths: Vec<String>,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IdeVcsIntegrationReport {
    pub platform: String,
    pub executable_path: Option<String>,
    pub tools: Vec<IdeVcsToolStatus>,
}

/// Resolves the current ClearDiff executable path, honoring `APPIMAGE` on Linux.
fn current_executable_path() -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    if let Some(appimage) = std::env::var_os("APPIMAGE") {
        if !appimage.is_empty() {
            let p = PathBuf::from(appimage);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    std::env::current_exe().ok()
}

fn display_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(stripped) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{stripped}")
    } else if let Some(stripped) = raw.strip_prefix(r"\\?\") {
        stripped.to_string()
    } else {
        raw.into_owned()
    }
}

/// Computes the `.cleardiff.bak` sidecar backup path for any configuration file.
pub fn backup_path_for(path: &Path) -> PathBuf {
    let mut raw = path.as_os_str().to_os_string();
    raw.push(".cleardiff.bak");
    PathBuf::from(raw)
}

/// Validates an executable path before embedding it into external tool configs or wrappers.
pub fn validate_executable_path(exe_path: &Path) -> Result<String, String> {
    let raw = display_path(exe_path);
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        return Err("ClearDiff executable path cannot be empty.".to_string());
    }
    if trimmed.chars().any(|c| {
        c.is_control() || matches!(c, '"' | '\'' | '$' | '`' | ';' | '|' | '&' | '<' | '>')
    }) {
        return Err(
            "ClearDiff executable path contains illegal or unsafe command characters.".to_string(),
        );
    }
    Ok(trimmed.to_string())
}

fn validate_windows_command_path(exe_path: &Path) -> Result<String, String> {
    let clean = validate_executable_path(exe_path)?;
    if clean.contains('%') || clean.contains('!') || clean.contains('^') {
        return Err(
            "ClearDiff executable path contains characters unsafe for Windows command expansion."
                .to_string(),
        );
    }
    Ok(clean)
}

fn ensure_backup_file(target: &Path) -> Result<Option<PathBuf>, String> {
    if !target.is_file() {
        return Ok(None);
    }
    let backup = backup_path_for(target);
    if !backup.exists() {
        fs::copy(target, &backup).map_err(|e| {
            format!(
                "Failed to create backup '{}': {e}",
                display_path(&backup)
            )
        })?;
    }
    Ok(Some(backup))
}

fn write_file_atomic(path: &Path, content: &[u8]) -> Result<(), String> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| {
        format!(
            "Failed to create directory '{}': {e}",
            display_path(parent)
        )
    })?;
    let seq = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".cleardiff-tmp-{}-{seq}", std::process::id()));
    fs::write(&tmp, content)
        .map_err(|e| format!("Failed to write temporary file '{}': {e}", display_path(&tmp)))?;
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!(
            "Failed to replace configuration file '{}': {e}",
            display_path(path)
        ));
    }
    Ok(())
}

fn restore_from_backup(target: &Path) -> Result<bool, String> {
    let backup = backup_path_for(target);
    if !backup.is_file() {
        return Ok(false);
    }
    let bytes = fs::read(&backup).map_err(|e| {
        format!(
            "Failed to read backup '{}': {e}",
            display_path(&backup)
        )
    })?;
    write_file_atomic(target, &bytes)?;
    let _ = fs::remove_file(&backup);
    Ok(true)
}

fn home_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::env::var_os("HOME").map(PathBuf::from)
    }
}

fn is_executable_on_path(names: &[&str]) -> bool {
    let Some(raw_path) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&raw_path) {
        for name in names {
            if dir.join(name).is_file() {
                return true;
            }
        }
    }
    false
}

fn contains_cleardiff_case_insensitive(text: &str) -> bool {
    text.to_ascii_lowercase().contains("cleardiff")
}

// ============================================================================
// TortoiseGit & TortoiseSVN (Windows Registry via reg.exe)
// ============================================================================

/// Builds TortoiseGit / TortoiseSVN registry command strings using `--` option termination.
pub fn build_tortoise_commands(
    exe_path: &Path,
    include_diff_props: bool,
) -> Result<Vec<(&'static str, String)>, String> {
    let clean = validate_windows_command_path(exe_path)?;
    let diff_cmd = format!("\"{clean}\" -- \"%base\" \"%mine\"");
    let merge_cmd = format!("\"{clean}\" -- \"%mine\" \"%theirs\" \"%base\" \"%merged\"");
    let mut entries = vec![("Diff", diff_cmd.clone()), ("Merge", merge_cmd)];
    if include_diff_props {
        entries.push(("DiffProps", diff_cmd));
    }
    Ok(entries)
}

/// Parses a `REG_SZ` or `REG_EXPAND_SZ` value from `reg.exe query` stdout.
pub fn parse_reg_query_value(stdout: &str, value_name: &str) -> Option<String> {
    for raw_line in stdout.lines() {
        let line = raw_line.trim();
        let Some(head) = line.get(..value_name.len()) else {
            continue;
        };
        if !head.eq_ignore_ascii_case(value_name) {
            continue;
        }
        let Some(rest) = line.get(value_name.len()..) else {
            continue;
        };
        if !rest.starts_with(char::is_whitespace) {
            continue;
        }
        let after_name = rest.trim_start();
        for reg_type in ["REG_SZ", "REG_EXPAND_SZ"] {
            if let Some(after_type) = after_name.strip_prefix(reg_type) {
                if after_type.is_empty() {
                    return Some(String::new());
                }
                if after_type.starts_with(char::is_whitespace) {
                    return Some(after_type.trim_start().to_string());
                }
            }
        }
    }
    None
}

#[cfg(target_os = "windows")]
mod tortoise_win {
    use super::*;
    use std::collections::BTreeMap;
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    #[derive(Debug, Clone, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct TortoiseRegistryBackup {
        reg_key: String,
        values: BTreeMap<String, Option<String>>,
    }

    pub struct TortoiseSpec {
        pub id: &'static str,
        pub name: &'static str,
        pub hkcu_key: &'static str,
        pub hklm_key: &'static str,
        pub include_diff_props: bool,
        pub proc_exe: &'static str,
        pub install_dir_name: &'static str,
    }

    pub const TORTOISE_GIT: TortoiseSpec = TortoiseSpec {
        id: "tortoisegit",
        name: "TortoiseGit",
        hkcu_key: r"HKCU\Software\TortoiseGit",
        hklm_key: r"HKLM\SOFTWARE\TortoiseGit",
        include_diff_props: true,
        proc_exe: "TortoiseGitProc.exe",
        install_dir_name: "TortoiseGit",
    };

    pub const TORTOISE_SVN: TortoiseSpec = TortoiseSpec {
        id: "tortoisesvn",
        name: "TortoiseSVN",
        hkcu_key: r"HKCU\Software\TortoiseSVN",
        hklm_key: r"HKLM\SOFTWARE\TortoiseSVN",
        include_diff_props: false,
        proc_exe: "TortoiseProc.exe",
        install_dir_name: "TortoiseSVN",
    };

    fn backup_file_path(tool_id: &str) -> PathBuf {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("cn.fwpt.cleardiff")
            .join("integrations");
        backup_path_for(&base.join(format!("{tool_id}.reg.json")))
    }

    fn run_reg(args: &[&str]) -> Result<std::process::Output, String> {
        Command::new("reg.exe")
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("Failed to invoke reg.exe: {e}"))
    }

    fn reg_key_exists(key: &str) -> bool {
        run_reg(&["query", key]).is_ok_and(|o| o.status.success())
    }

    fn reg_query_value(key: &str, value_name: &str) -> Option<String> {
        let out = run_reg(&["query", key, "/v", value_name]).ok()?;
        if !out.status.success() {
            return None;
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        parse_reg_query_value(&stdout, value_name)
    }

    fn reg_set_string(key: &str, value_name: &str, value: &str) -> Result<(), String> {
        let out = run_reg(&["add", key, "/v", value_name, "/t", "REG_SZ", "/d", value, "/f"])?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(format!(
                "Failed to write registry value {key}\\{value_name}: {stderr}"
            ));
        }
        Ok(())
    }

    fn reg_delete_value(key: &str, value_name: &str) -> Result<(), String> {
        let out = run_reg(&["delete", key, "/v", value_name, "/f"])?;
        if !out.status.success() {
            // Treat missing value as already removed.
            if reg_query_value(key, value_name).is_none() {
                return Ok(());
            }
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(format!(
                "Failed to delete registry value {key}\\{value_name}: {stderr}"
            ));
        }
        Ok(())
    }

    fn is_installed(spec: &TortoiseSpec) -> bool {
        if reg_key_exists(spec.hkcu_key) || reg_key_exists(spec.hklm_key) {
            return true;
        }
        for env_var in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(root) = std::env::var_os(env_var) {
                let candidate = PathBuf::from(root)
                    .join(spec.install_dir_name)
                    .join("bin")
                    .join(spec.proc_exe);
                if candidate.is_file() {
                    return true;
                }
            }
        }
        is_executable_on_path(&[spec.proc_exe])
    }

    pub fn detect(spec: &TortoiseSpec) -> IdeVcsToolStatus {
        let installed = is_installed(spec);
        let diff_val = reg_query_value(spec.hkcu_key, "Diff");
        let merge_val = reg_query_value(spec.hkcu_key, "Merge");
        let registered = diff_val
            .as_deref()
            .is_some_and(contains_cleardiff_case_insensitive)
            || merge_val
                .as_deref()
                .is_some_and(contains_cleardiff_case_insensitive);
        let bak = backup_file_path(spec.id);
        let backup_paths = if bak.is_file() {
            vec![display_path(&bak)]
        } else {
            Vec::new()
        };
        let detail = if registered {
            format!("{} external Diff/Merge points to ClearDiff.", spec.name)
        } else if installed {
            format!("{} detected in Windows Registry.", spec.name)
        } else {
            format!("{} not detected on this system.", spec.name)
        };
        IdeVcsToolStatus {
            id: spec.id.to_string(),
            name: spec.name.to_string(),
            supported: true,
            installed,
            registered,
            config_paths: vec![spec.hkcu_key.to_string()],
            backup_paths,
            detail,
        }
    }

    pub fn register(spec: &TortoiseSpec, exe_path: &Path) -> Result<IdeVcsToolStatus, String> {
        let entries = build_tortoise_commands(exe_path, spec.include_diff_props)?;
        let bak_path = backup_file_path(spec.id);
        if !bak_path.exists() {
            let mut snapshot = BTreeMap::new();
            for (name, _) in &entries {
                snapshot.insert((*name).to_string(), reg_query_value(spec.hkcu_key, name));
            }
            let backup = TortoiseRegistryBackup {
                reg_key: spec.hkcu_key.to_string(),
                values: snapshot,
            };
            let json = serde_json::to_string_pretty(&backup)
                .map_err(|e| format!("Failed to serialize registry backup: {e}"))?;
            write_file_atomic(&bak_path, json.as_bytes())?;
        }
        for (name, cmd) in &entries {
            reg_set_string(spec.hkcu_key, name, cmd)?;
        }
        Ok(detect(spec))
    }

    pub fn unregister(spec: &TortoiseSpec) -> Result<IdeVcsToolStatus, String> {
        let bak_path = backup_file_path(spec.id);
        if bak_path.is_file() {
            let raw = fs::read_to_string(&bak_path)
                .map_err(|e| format!("Failed to read registry backup: {e}"))?;
            let backup: TortoiseRegistryBackup = serde_json::from_str(&raw)
                .map_err(|e| format!("Failed to parse registry backup: {e}"))?;
            if !backup.reg_key.eq_ignore_ascii_case(spec.hkcu_key) {
                return Err(format!(
                    "Registry backup key mismatch: expected '{}', found '{}'",
                    spec.hkcu_key, backup.reg_key
                ));
            }
            for (name, prev) in backup.values {
                match prev {
                    Some(val) => reg_set_string(spec.hkcu_key, &name, &val)?,
                    None => reg_delete_value(spec.hkcu_key, &name)?,
                }
            }
            let _ = fs::remove_file(&bak_path);
        } else {
            let names: &[&str] = if spec.include_diff_props {
                &["Diff", "Merge", "DiffProps"]
            } else {
                &["Diff", "Merge"]
            };
            for name in names {
                if reg_query_value(spec.hkcu_key, name)
                    .as_deref()
                    .is_some_and(contains_cleardiff_case_insensitive)
                {
                    reg_delete_value(spec.hkcu_key, name)?;
                }
            }
        }
        Ok(detect(spec))
    }
}

#[cfg(not(target_os = "windows"))]
fn tortoise_unsupported_status(id: &str, name: &str) -> IdeVcsToolStatus {
    IdeVcsToolStatus {
        id: id.to_string(),
        name: name.to_string(),
        supported: false,
        installed: false,
        registered: false,
        config_paths: Vec::new(),
        backup_paths: Vec::new(),
        detail: format!("{name} integration is available on Windows only."),
    }
}

pub fn register_tortoisegit(exe_path: &Path) -> Result<IdeVcsToolStatus, String> {
    #[cfg(target_os = "windows")]
    {
        tortoise_win::register(&tortoise_win::TORTOISE_GIT, exe_path)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = exe_path;
        Err("TortoiseGit integration is only supported on Windows.".to_string())
    }
}

pub fn unregister_tortoisegit() -> Result<IdeVcsToolStatus, String> {
    #[cfg(target_os = "windows")]
    {
        tortoise_win::unregister(&tortoise_win::TORTOISE_GIT)
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err("TortoiseGit integration is only supported on Windows.".to_string())
    }
}

pub fn register_tortoisesvn(exe_path: &Path) -> Result<IdeVcsToolStatus, String> {
    #[cfg(target_os = "windows")]
    {
        tortoise_win::register(&tortoise_win::TORTOISE_SVN, exe_path)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = exe_path;
        Err("TortoiseSVN integration is only supported on Windows.".to_string())
    }
}

pub fn unregister_tortoisesvn() -> Result<IdeVcsToolStatus, String> {
    #[cfg(target_os = "windows")]
    {
        tortoise_win::unregister(&tortoise_win::TORTOISE_SVN)
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err("TortoiseSVN integration is only supported on Windows.".to_string())
    }
}

fn detect_tortoisegit() -> IdeVcsToolStatus {
    #[cfg(target_os = "windows")]
    {
        tortoise_win::detect(&tortoise_win::TORTOISE_GIT)
    }
    #[cfg(not(target_os = "windows"))]
    {
        tortoise_unsupported_status("tortoisegit", "TortoiseGit")
    }
}

fn detect_tortoisesvn() -> IdeVcsToolStatus {
    #[cfg(target_os = "windows")]
    {
        tortoise_win::detect(&tortoise_win::TORTOISE_SVN)
    }
    #[cfg(not(target_os = "windows"))]
    {
        tortoise_unsupported_status("tortoisesvn", "TortoiseSVN")
    }
}

// ============================================================================
// Subversion (SVN) CLI (`~/.subversion/config` / `%APPDATA%\Subversion\config`)
// ============================================================================

fn svn_config_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("APPDATA")
            .map(|p| PathBuf::from(p).join("Subversion"))
            .or_else(|| home_dir().map(|h| h.join(".subversion")))
    }
    #[cfg(not(target_os = "windows"))]
    {
        home_dir().map(|h| h.join(".subversion"))
    }
}

/// Builds a POSIX wrapper script for SVN `diff-cmd` (`$6` = left, `$7` = right).
pub fn build_svn_diff_wrapper_posix(exe_path: &Path) -> Result<String, String> {
    let clean = validate_executable_path(exe_path)?;
    Ok(format!(
        "#!/bin/sh\n# Generated by ClearDiff for Subversion diff-cmd\nif [ \"$#\" -ge 7 ]; then\n  exec '{clean}' -- \"$6\" \"$7\"\nelse\n  exec '{clean}' -- \"$1\" \"$2\"\nfi\n"
    ))
}

/// Builds a POSIX wrapper script for SVN `merge-tool-cmd` (`$1`=base, `$2`=theirs, `$3`=mine, `$4`=merged).
pub fn build_svn_merge_wrapper_posix(exe_path: &Path) -> Result<String, String> {
    let clean = validate_executable_path(exe_path)?;
    Ok(format!(
        "#!/bin/sh\n# Generated by ClearDiff for Subversion merge-tool-cmd\nexec '{clean}' -- \"$3\" \"$2\" \"$1\" \"$4\"\n"
    ))
}

/// Builds a Windows `.cmd` wrapper script for SVN `diff-cmd`.
pub fn build_svn_diff_wrapper_windows(exe_path: &Path) -> Result<String, String> {
    let clean = validate_windows_command_path(exe_path)?;
    Ok(format!(
        "@echo off\r\nrem Generated by ClearDiff for Subversion diff-cmd\r\nif \"%~7\"==\"\" (\r\n  \"{clean}\" -- \"%~1\" \"%~2\"\r\n) else (\r\n  \"{clean}\" -- \"%~6\" \"%~7\"\r\n)\r\n"
    ))
}

/// Builds a Windows `.cmd` wrapper script for SVN `merge-tool-cmd`.
pub fn build_svn_merge_wrapper_windows(exe_path: &Path) -> Result<String, String> {
    let clean = validate_windows_command_path(exe_path)?;
    Ok(format!(
        "@echo off\r\nrem Generated by ClearDiff for Subversion merge-tool-cmd\r\n\"{clean}\" -- \"%~3\" \"%~2\" \"%~1\" \"%~4\"\r\n"
    ))
}

fn parse_ini_section_header(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    trimmed
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .map(str::trim)
}

fn parse_ini_key(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
        return None;
    }
    let (k, v) = trimmed.split_once('=')?;
    Some((k.trim(), v.trim()))
}

/// Updates or inserts `diff-cmd` and `merge-tool-cmd` inside the `[helpers]` section
/// of an SVN `config` INI file while preserving all comments and unrelated keys.
pub fn update_svn_config_ini(existing: &str, diff_cmd: &str, merge_cmd: &str) -> String {
    let eol = if existing.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out: Vec<String> = Vec::new();
    let mut in_helpers = false;
    let mut found_helpers = false;
    let mut wrote_diff = false;
    let mut wrote_merge = false;

    for raw_line in existing.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if let Some(sec) = parse_ini_section_header(line) {
            if in_helpers {
                if !wrote_diff {
                    out.push(format!("diff-cmd = {diff_cmd}"));
                    wrote_diff = true;
                }
                if !wrote_merge {
                    out.push(format!("merge-tool-cmd = {merge_cmd}"));
                    wrote_merge = true;
                }
            }
            in_helpers = sec.eq_ignore_ascii_case("helpers");
            if in_helpers {
                found_helpers = true;
            }
            out.push(line.to_string());
            continue;
        }

        if in_helpers {
            if let Some((key, _)) = parse_ini_key(line) {
                if key.eq_ignore_ascii_case("diff-cmd") {
                    out.push(format!("diff-cmd = {diff_cmd}"));
                    wrote_diff = true;
                    continue;
                }
                if key.eq_ignore_ascii_case("merge-tool-cmd") {
                    out.push(format!("merge-tool-cmd = {merge_cmd}"));
                    wrote_merge = true;
                    continue;
                }
            }
        }
        out.push(line.to_string());
    }

    if in_helpers {
        if !wrote_diff {
            out.push(format!("diff-cmd = {diff_cmd}"));
        }
        if !wrote_merge {
            out.push(format!("merge-tool-cmd = {merge_cmd}"));
        }
    } else if !found_helpers {
        if out.last().is_some_and(|l| !l.trim().is_empty()) {
            out.push(String::new());
        }
        out.push("[helpers]".to_string());
        out.push(format!("diff-cmd = {diff_cmd}"));
        out.push(format!("merge-tool-cmd = {merge_cmd}"));
    }

    let mut rendered = out.join(eol);
    rendered.push_str(eol);
    rendered
}

/// Removes ClearDiff-owned `diff-cmd` and `merge-tool-cmd` lines from `[helpers]`
/// when no `.cleardiff.bak` backup is present.
pub fn remove_cleardiff_from_svn_config_ini(existing: &str) -> String {
    let eol = if existing.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out: Vec<String> = Vec::new();
    let mut in_helpers = false;

    for raw_line in existing.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if let Some(sec) = parse_ini_section_header(line) {
            in_helpers = sec.eq_ignore_ascii_case("helpers");
            out.push(line.to_string());
            continue;
        }
        if in_helpers {
            if let Some((key, val)) = parse_ini_key(line) {
                if (key.eq_ignore_ascii_case("diff-cmd")
                    || key.eq_ignore_ascii_case("merge-tool-cmd"))
                    && contains_cleardiff_case_insensitive(val)
                {
                    continue;
                }
            }
        }
        out.push(line.to_string());
    }

    let mut rendered = out.join(eol);
    if !rendered.is_empty() {
        rendered.push_str(eol);
    }
    rendered
}

fn is_svn_config_registered_for_cleardiff(content: &str) -> bool {
    let mut in_helpers = false;
    for raw_line in content.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if let Some(sec) = parse_ini_section_header(line) {
            in_helpers = sec.eq_ignore_ascii_case("helpers");
            continue;
        }
        if in_helpers {
            if let Some((key, val)) = parse_ini_key(line) {
                if (key.eq_ignore_ascii_case("diff-cmd")
                    || key.eq_ignore_ascii_case("merge-tool-cmd"))
                    && contains_cleardiff_case_insensitive(val)
                {
                    return true;
                }
            }
        }
    }
    false
}

fn svn_helper_paths(config_dir: &Path) -> (PathBuf, PathBuf) {
    let helpers = config_dir.join("cleardiff-helpers");
    #[cfg(target_os = "windows")]
    {
        (
            helpers.join("cleardiff-svn-diff.cmd"),
            helpers.join("cleardiff-svn-merge.cmd"),
        )
    }
    #[cfg(not(target_os = "windows"))]
    {
        (
            helpers.join("cleardiff-svn-diff.sh"),
            helpers.join("cleardiff-svn-merge.sh"),
        )
    }
}

fn register_svn_in_dir(config_dir: &Path, exe_path: &Path) -> Result<(PathBuf, Option<PathBuf>), String> {
    let (diff_wrapper, merge_wrapper) = svn_helper_paths(config_dir);
    #[cfg(target_os = "windows")]
    let (diff_script, merge_script) = (
        build_svn_diff_wrapper_windows(exe_path)?,
        build_svn_merge_wrapper_windows(exe_path)?,
    );
    #[cfg(not(target_os = "windows"))]
    let (diff_script, merge_script) = (
        build_svn_diff_wrapper_posix(exe_path)?,
        build_svn_merge_wrapper_posix(exe_path)?,
    );

    write_file_atomic(&diff_wrapper, diff_script.as_bytes())?;
    write_file_atomic(&merge_wrapper, merge_script.as_bytes())?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&diff_wrapper, fs::Permissions::from_mode(0o700));
        let _ = fs::set_permissions(&merge_wrapper, fs::Permissions::from_mode(0o700));
    }

    let config_file = config_dir.join("config");
    let backup = ensure_backup_file(&config_file)?;
    let existing = fs::read_to_string(&config_file).unwrap_or_default();
    let updated = update_svn_config_ini(
        &existing,
        &display_path(&diff_wrapper),
        &display_path(&merge_wrapper),
    );
    write_file_atomic(&config_file, updated.as_bytes())?;
    Ok((config_file, backup))
}

fn unregister_svn_in_dir(config_dir: &Path) -> Result<(), String> {
    let config_file = config_dir.join("config");
    let restored = restore_from_backup(&config_file)?;
    if !restored && config_file.is_file() {
        let existing = fs::read_to_string(&config_file).map_err(|e| {
            format!(
                "Failed to read SVN config '{}': {e}",
                display_path(&config_file)
            )
        })?;
        let cleaned = remove_cleardiff_from_svn_config_ini(&existing);
        write_file_atomic(&config_file, cleaned.as_bytes())?;
    }
    let (diff_wrapper, merge_wrapper) = svn_helper_paths(config_dir);
    let _ = fs::remove_file(&diff_wrapper);
    let _ = fs::remove_file(&merge_wrapper);
    Ok(())
}

fn detect_svn_cli() -> IdeVcsToolStatus {
    let cli_names: &[&str] = if cfg!(target_os = "windows") {
        &["svn.exe", "svn.cmd"]
    } else {
        &["svn"]
    };
    let dir = svn_config_dir();
    let config_file = dir.as_ref().map(|d| d.join("config"));
    let installed = is_executable_on_path(cli_names)
        || dir.as_deref().is_some_and(Path::is_dir);
    let registered = config_file
        .as_ref()
        .and_then(|p| fs::read_to_string(p).ok())
        .is_some_and(|s| is_svn_config_registered_for_cleardiff(&s));
    let config_paths = config_file
        .as_deref()
        .map(|p| vec![display_path(p)])
        .unwrap_or_default();
    let backup_paths = config_file
        .as_deref()
        .map(backup_path_for)
        .filter(|b| b.is_file())
        .map(|b| vec![display_path(&b)])
        .unwrap_or_default();
    let detail = if registered {
        "SVN [helpers] diff-cmd and merge-tool-cmd are configured for ClearDiff.".to_string()
    } else if installed {
        "Subversion CLI environment detected.".to_string()
    } else {
        "Subversion CLI not detected (config can still be pre-generated).".to_string()
    };

    IdeVcsToolStatus {
        id: "svn".to_string(),
        name: "SVN CLI".to_string(),
        supported: true,
        installed,
        registered,
        config_paths,
        backup_paths,
        detail,
    }
}

pub fn register_svn_cli(exe_path: &Path) -> Result<IdeVcsToolStatus, String> {
    let dir = svn_config_dir()
        .ok_or_else(|| "Unable to determine Subversion configuration directory.".to_string())?;
    let _ = register_svn_in_dir(&dir, exe_path)?;
    Ok(detect_svn_cli())
}

pub fn unregister_svn_cli() -> Result<IdeVcsToolStatus, String> {
    let dir = svn_config_dir()
        .ok_or_else(|| "Unable to determine Subversion configuration directory.".to_string())?;
    unregister_svn_in_dir(&dir)?;
    Ok(detect_svn_cli())
}

// ============================================================================
// Visual Studio Code User `settings.json`
// ============================================================================

fn vscode_settings_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("APPDATA")
            .map(|p| PathBuf::from(p).join("Code").join("User").join("settings.json"))
    }
    #[cfg(target_os = "macos")]
    {
        home_dir().map(|h| {
            h.join("Library")
                .join("Application Support")
                .join("Code")
                .join("User")
                .join("settings.json")
        })
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| home_dir().map(|h| h.join(".config")))
            .map(|c| c.join("Code").join("User").join("settings.json"))
    }
}

/// Strips JSONC `//` line comments, `/* */` block comments, UTF-8 BOM, and trailing commas
/// so standard VS Code `settings.json` files can be parsed safely by `serde_json`.
pub fn strip_jsonc_to_json(input: &str) -> String {
    let trimmed_bom = input.strip_prefix('\u{FEFF}').unwrap_or(input);
    let chars: Vec<char> = trimmed_bom.chars().collect();
    let mut no_comments = String::with_capacity(trimmed_bom.len());
    let mut i = 0;
    let mut in_string = false;
    let mut escaped = false;

    while i < chars.len() {
        let ch = chars[i];
        if in_string {
            no_comments.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        if ch == '"' {
            in_string = true;
            no_comments.push(ch);
            i += 1;
            continue;
        }
        if ch == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            i += 2;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if ch == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(chars.len());
            continue;
        }
        no_comments.push(ch);
        i += 1;
    }

    // Second pass: drop trailing commas before `}` or `]` outside strings.
    let nc_chars: Vec<char> = no_comments.chars().collect();
    let mut cleaned = String::with_capacity(no_comments.len());
    let mut j = 0;
    in_string = false;
    escaped = false;

    while j < nc_chars.len() {
        let ch = nc_chars[j];
        if in_string {
            cleaned.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            j += 1;
            continue;
        }
        if ch == '"' {
            in_string = true;
            cleaned.push(ch);
            j += 1;
            continue;
        }
        if ch == ',' {
            let mut k = j + 1;
            while k < nc_chars.len() && nc_chars[k].is_whitespace() {
                k += 1;
            }
            if k < nc_chars.len() && (nc_chars[k] == '}' || nc_chars[k] == ']') {
                j += 1;
                continue;
            }
        }
        cleaned.push(ch);
        j += 1;
    }

    cleaned
}

fn parse_vscode_settings_map(existing: &str) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    let cleaned = strip_jsonc_to_json(existing);
    if cleaned.trim().is_empty() {
        return Ok(serde_json::Map::new());
    }
    let val: serde_json::Value = serde_json::from_str(&cleaned)
        .map_err(|e| format!("Failed to parse VS Code settings.json: {e}"))?;
    match val {
        serde_json::Value::Object(map) => Ok(map),
        _ => Err("VS Code settings.json root must be a JSON object.".to_string()),
    }
}

/// Merges `cleardiff.executablePath` and `cleardiff.diffCommand` into VS Code `settings.json`.
pub fn merge_vscode_settings_json(existing: &str, exe_path: &Path) -> Result<String, String> {
    let clean_exe = validate_executable_path(exe_path)?;
    let mut map = parse_vscode_settings_map(existing)?;
    map.insert(
        "cleardiff.executablePath".to_string(),
        serde_json::Value::String(clean_exe.clone()),
    );
    map.insert(
        "cleardiff.diffCommand".to_string(),
        serde_json::json!([clean_exe, "--", "${left}", "${right}"]),
    );
    let mut rendered = serde_json::to_string_pretty(&serde_json::Value::Object(map))
        .map_err(|e| format!("Failed to serialize VS Code settings.json: {e}"))?;
    rendered.push('\n');
    Ok(rendered)
}

/// Removes ClearDiff keys from VS Code `settings.json` while preserving all other user settings.
pub fn remove_cleardiff_from_vscode_settings_json(existing: &str) -> Result<String, String> {
    let mut map = parse_vscode_settings_map(existing)?;
    map.remove("cleardiff.executablePath");
    map.remove("cleardiff.diffCommand");
    let mut rendered = serde_json::to_string_pretty(&serde_json::Value::Object(map))
        .map_err(|e| format!("Failed to serialize VS Code settings.json: {e}"))?;
    rendered.push('\n');
    Ok(rendered)
}

fn register_vscode_at_path(settings_path: &Path, exe_path: &Path) -> Result<Option<PathBuf>, String> {
    let backup = ensure_backup_file(settings_path)?;
    let existing = fs::read_to_string(settings_path).unwrap_or_default();
    let merged = merge_vscode_settings_json(&existing, exe_path)?;
    write_file_atomic(settings_path, merged.as_bytes())?;
    Ok(backup)
}

fn unregister_vscode_at_path(settings_path: &Path) -> Result<(), String> {
    if settings_path.is_file() {
        let existing = fs::read_to_string(settings_path).map_err(|e| {
            format!(
                "Failed to read VS Code settings '{}': {e}",
                display_path(settings_path)
            )
        })?;
        match remove_cleardiff_from_vscode_settings_json(&existing) {
            Ok(cleaned) => {
                write_file_atomic(settings_path, cleaned.as_bytes())?;
                let bak = backup_path_for(settings_path);
                if bak.is_file() {
                    let _ = fs::remove_file(bak);
                }
            }
            Err(err) => {
                if !restore_from_backup(settings_path)? {
                    return Err(err);
                }
            }
        }
    } else {
        let _ = restore_from_backup(settings_path)?;
    }
    Ok(())
}

fn detect_vscode() -> IdeVcsToolStatus {
    let settings_path = vscode_settings_path();
    let code_cli: &[&str] = if cfg!(target_os = "windows") {
        &["code.cmd", "code.exe"]
    } else {
        &["code"]
    };
    let installed = is_executable_on_path(code_cli)
        || settings_path
            .as_deref()
            .and_then(Path::parent)
            .and_then(Path::parent)
            .is_some_and(Path::is_dir);

    let registered = settings_path
        .as_ref()
        .and_then(|p| fs::read_to_string(p).ok())
        .and_then(|raw| parse_vscode_settings_map(&raw).ok())
        .is_some_and(|map| {
            map.get("cleardiff.executablePath")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|s| !s.trim().is_empty())
        });

    let config_paths = settings_path
        .as_deref()
        .map(|p| vec![display_path(p)])
        .unwrap_or_default();
    let backup_paths = settings_path
        .as_deref()
        .map(backup_path_for)
        .filter(|b| b.is_file())
        .map(|b| vec![display_path(&b)])
        .unwrap_or_default();
    let detail = if registered {
        "VS Code settings.json contains cleardiff.executablePath integration.".to_string()
    } else if installed {
        "Visual Studio Code detected.".to_string()
    } else {
        "Visual Studio Code not detected on this system.".to_string()
    };

    IdeVcsToolStatus {
        id: "vscode".to_string(),
        name: "Visual Studio Code".to_string(),
        supported: true,
        installed,
        registered,
        config_paths,
        backup_paths,
        detail,
    }
}

pub fn register_vscode(exe_path: &Path) -> Result<IdeVcsToolStatus, String> {
    let settings_path = vscode_settings_path()
        .ok_or_else(|| "Unable to locate VS Code user settings directory.".to_string())?;
    let _ = register_vscode_at_path(&settings_path, exe_path)?;
    Ok(detect_vscode())
}

pub fn unregister_vscode() -> Result<IdeVcsToolStatus, String> {
    let settings_path = vscode_settings_path()
        .ok_or_else(|| "Unable to locate VS Code user settings directory.".to_string())?;
    unregister_vscode_at_path(&settings_path)?;
    Ok(detect_vscode())
}

// ============================================================================
// JetBrains IDEs (`options/diff.external.xml`)
// ============================================================================

fn jetbrains_config_root() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("JetBrains"))
    }
    #[cfg(target_os = "macos")]
    {
        home_dir().map(|h| {
            h.join("Library")
                .join("Application Support")
                .join("JetBrains")
        })
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| home_dir().map(|h| h.join(".config")))
            .map(|c| c.join("JetBrains"))
    }
}

/// Discovers installed JetBrains IDE configuration directories under `jetbrains_root`.
pub fn discover_jetbrains_config_dirs(jetbrains_root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(jetbrains_root) else {
        return Vec::new();
    };
    let mut dirs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(name) = path.file_name().and_then(std::ffi::OsStr::to_str) else {
            continue;
        };
        if JETBRAINS_PRODUCT_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
        {
            dirs.push(path);
        }
    }
    dirs.sort();
    dirs
}

fn escape_xml_attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Generates a standard JetBrains `options/diff.external.xml` configuring ClearDiff
/// as both the external diff tool (`-- %1 %2`) and 3-way merge tool (`-- %1 %2 %3 %4`).
pub fn build_jetbrains_external_diff_xml(exe_path: &Path) -> Result<String, String> {
    let clean = validate_executable_path(exe_path)?;
    let escaped = escape_xml_attr(&clean);
    Ok(format!(
        "<application>\n  <component name=\"ExternalDiffSettings\">\n    <option name=\"DIFF_ENABLED\" value=\"true\" />\n    <option name=\"DIFF_DEFAULT\" value=\"false\" />\n    <option name=\"DIFF_EXE_PATH\" value=\"{escaped}\" />\n    <option name=\"DIFF_PARAMETERS\" value=\"-- %1 %2\" />\n    <option name=\"MERGE_ENABLED\" value=\"true\" />\n    <option name=\"MERGE_EXE_PATH\" value=\"{escaped}\" />\n    <option name=\"MERGE_PARAMETERS\" value=\"-- %1 %2 %3 %4\" />\n    <option name=\"MERGE_TRUST_EXIT_CODE\" value=\"false\" />\n  </component>\n</application>\n"
    ))
}

/// Returns `true` when `diff.external.xml` enables external diff/merge targeting ClearDiff.
pub fn is_jetbrains_xml_configured_for_cleardiff(xml: &str) -> bool {
    let diff_on = xml.contains("name=\"DIFF_ENABLED\" value=\"true\"");
    let merge_on = xml.contains("name=\"MERGE_ENABLED\" value=\"true\"");
    let points_to_cleardiff = xml.lines().any(|line| {
        (line.contains("DIFF_EXE_PATH") || line.contains("MERGE_EXE_PATH"))
            && contains_cleardiff_case_insensitive(line)
    });
    (diff_on || merge_on) && points_to_cleardiff
}

fn register_jetbrains_in_dirs(dirs: &[PathBuf], exe_path: &Path) -> Result<Vec<PathBuf>, String> {
    if dirs.is_empty() {
        return Err(
            "No JetBrains IDE configuration directories were found on this machine.".to_string(),
        );
    }
    let xml = build_jetbrains_external_diff_xml(exe_path)?;
    let mut written = Vec::with_capacity(dirs.len());
    for dir in dirs {
        let target = dir.join("options").join("diff.external.xml");
        let _ = ensure_backup_file(&target)?;
        write_file_atomic(&target, xml.as_bytes())?;
        written.push(target);
    }
    Ok(written)
}

fn unregister_jetbrains_in_dirs(dirs: &[PathBuf]) -> Result<(), String> {
    for dir in dirs {
        let target = dir.join("options").join("diff.external.xml");
        let restored = restore_from_backup(&target)?;
        if !restored && target.is_file() {
            if let Ok(content) = fs::read_to_string(&target) {
                if is_jetbrains_xml_configured_for_cleardiff(&content) {
                    fs::remove_file(&target).map_err(|e| {
                        format!(
                            "Failed to remove '{}': {e}",
                            display_path(&target)
                        )
                    })?;
                }
            }
        }
    }
    Ok(())
}

fn detect_jetbrains() -> IdeVcsToolStatus {
    let dirs = jetbrains_config_root()
        .as_deref()
        .map(discover_jetbrains_config_dirs)
        .unwrap_or_default();
    let installed = !dirs.is_empty();

    let mut config_paths = Vec::new();
    let mut backup_paths = Vec::new();
    let mut registered_count = 0usize;

    for dir in &dirs {
        let xml_path = dir.join("options").join("diff.external.xml");
        config_paths.push(display_path(&xml_path));
        let bak = backup_path_for(&xml_path);
        if bak.is_file() {
            backup_paths.push(display_path(&bak));
        }
        if fs::read_to_string(&xml_path)
            .ok()
            .is_some_and(|s| is_jetbrains_xml_configured_for_cleardiff(&s))
        {
            registered_count += 1;
        }
    }

    let registered = registered_count > 0;
    let detail = if registered {
        format!(
            "Configured ExternalDiffSettings for {registered_count}/{} JetBrains IDE profile(s).",
            dirs.len()
        )
    } else if installed {
        format!("Detected {} JetBrains IDE profile(s).", dirs.len())
    } else {
        "No JetBrains IDE configuration directories detected.".to_string()
    };

    IdeVcsToolStatus {
        id: "jetbrains".to_string(),
        name: "JetBrains IDEs".to_string(),
        supported: true,
        installed,
        registered,
        config_paths,
        backup_paths,
        detail,
    }
}

pub fn register_jetbrains(exe_path: &Path) -> Result<IdeVcsToolStatus, String> {
    let dirs = jetbrains_config_root()
        .as_deref()
        .map(discover_jetbrains_config_dirs)
        .unwrap_or_default();
    let _ = register_jetbrains_in_dirs(&dirs, exe_path)?;
    Ok(detect_jetbrains())
}

pub fn unregister_jetbrains() -> Result<IdeVcsToolStatus, String> {
    let dirs = jetbrains_config_root()
        .as_deref()
        .map(discover_jetbrains_config_dirs)
        .unwrap_or_default();
    unregister_jetbrains_in_dirs(&dirs)?;
    Ok(detect_jetbrains())
}

// ============================================================================
// Unified Detection & Configuration Dispatch
// ============================================================================

/// Detects installation and ClearDiff registration status across all supported IDE/VCS tools.
pub fn detect_ide_vcs_integrations() -> IdeVcsIntegrationReport {
    IdeVcsIntegrationReport {
        platform: std::env::consts::OS.to_string(),
        executable_path: current_executable_path().map(|p| display_path(&p)),
        tools: vec![
            detect_tortoisegit(),
            detect_tortoisesvn(),
            detect_svn_cli(),
            detect_vscode(),
            detect_jetbrains(),
        ],
    }
}

/// Enables or disables ClearDiff external diff/merge registration for a given tool identifier.
pub fn configure_ide_vcs_tool(
    tool_id: &str,
    enable: bool,
    exe_path: &Path,
) -> Result<IdeVcsToolStatus, String> {
    match tool_id.trim().to_ascii_lowercase().as_str() {
        "tortoisegit" | "tortoise-git" => {
            if enable {
                register_tortoisegit(exe_path)
            } else {
                unregister_tortoisegit()
            }
        }
        "tortoisesvn" | "tortoise-svn" => {
            if enable {
                register_tortoisesvn(exe_path)
            } else {
                unregister_tortoisesvn()
            }
        }
        "svn" | "svn-cli" | "subversion" => {
            if enable {
                register_svn_cli(exe_path)
            } else {
                unregister_svn_cli()
            }
        }
        "vscode" | "vs-code" | "code" => {
            if enable {
                register_vscode(exe_path)
            } else {
                unregister_vscode()
            }
        }
        "jetbrains" | "intellij" | "idea" => {
            if enable {
                register_jetbrains(exe_path)
            } else {
                unregister_jetbrains()
            }
        }
        other => Err(format!("Unsupported IDE/VCS integration tool: '{other}'")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_temp_dir(tag: &str) -> PathBuf {
        let seq = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "cleardiff_ide_vcs_{tag}_{}_{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn tortoise_commands_and_reg_query_parsing() {
        let exe = Path::new(r"C:\Program Files\ClearDiff\ClearDiff.exe");
        let git_cmds = build_tortoise_commands(exe, true).unwrap();
        assert_eq!(git_cmds.len(), 3);
        assert_eq!(
            git_cmds[0],
            (
                "Diff",
                r#""C:\Program Files\ClearDiff\ClearDiff.exe" -- "%base" "%mine""#.to_string()
            )
        );
        assert_eq!(
            git_cmds[1],
            (
                "Merge",
                r#""C:\Program Files\ClearDiff\ClearDiff.exe" -- "%mine" "%theirs" "%base" "%merged""#
                    .to_string()
            )
        );
        assert_eq!(git_cmds[2].0, "DiffProps");

        let svn_cmds = build_tortoise_commands(exe, false).unwrap();
        assert_eq!(svn_cmds.len(), 2);

        let reg_out = concat!(
            "\r\nHKEY_CURRENT_USER\\Software\\TortoiseGit\r\n",
            "    Diff    REG_SZ    \"C:\\Program Files\\ClearDiff\\ClearDiff.exe\" -- \"%base\" \"%mine\"\r\n",
        );
        let parsed = parse_reg_query_value(reg_out, "Diff").unwrap();
        assert!(parsed.contains("ClearDiff.exe"));
        assert!(parse_reg_query_value(reg_out, "Merge").is_none());

        assert!(build_tortoise_commands(Path::new("C:\\bad;cmd\\ClearDiff.exe"), true).is_err());
        assert!(build_tortoise_commands(Path::new("C:\\bad%env%\\ClearDiff.exe"), true).is_err());
    }

    #[test]
    fn svn_ini_config_roundtrip_and_backup_restore() {
        let tmp = make_temp_dir("svn");
        let cfg_file = tmp.join("config");
        let original = concat!(
            "[auth]\n",
            "store-passwords = no\n",
            "\n",
            "[helpers]\n",
            "# existing user comment\n",
            "editor-cmd = vim\n",
            "diff-cmd = /usr/bin/meld\n",
            "\n",
            "[miscellany]\n",
            "global-ignores = *.o\n",
        );
        fs::write(&cfg_file, original).unwrap();

        let exe = Path::new("/opt/apps/cn.fwpt.cleardiff/files/bin/ClearDiff");
        let (written, backup) = register_svn_in_dir(&tmp, exe).unwrap();
        assert_eq!(written, cfg_file);
        let bak_path = backup.expect("backup file should be created");
        assert!(bak_path.is_file());
        assert_eq!(bak_path, backup_path_for(&cfg_file));

        let updated = fs::read_to_string(&cfg_file).unwrap();
        assert!(updated.contains("editor-cmd = vim"));
        assert!(updated.contains("global-ignores = *.o"));
        assert!(updated.contains("cleardiff-svn-diff"));
        assert!(updated.contains("cleardiff-svn-merge"));
        assert!(is_svn_config_registered_for_cleardiff(&updated));

        unregister_svn_in_dir(&tmp).unwrap();
        assert!(!bak_path.exists());
        let restored = fs::read_to_string(&cfg_file).unwrap();
        assert_eq!(restored, original);

        // Also test creating [helpers] from scratch and removing without backup
        let no_helpers = "[miscellany]\nuse-commit-times = yes\n";
        let added = update_svn_config_ini(no_helpers, "/tmp/cleardiff-diff.sh", "/tmp/cleardiff-merge.sh");
        assert!(added.contains("[helpers]\ndiff-cmd = /tmp/cleardiff-diff.sh\nmerge-tool-cmd = /tmp/cleardiff-merge.sh\n"));
        let stripped = remove_cleardiff_from_svn_config_ini(&added);
        assert!(!is_svn_config_registered_for_cleardiff(&stripped));
        assert!(stripped.contains("use-commit-times = yes"));

        let posix_diff = build_svn_diff_wrapper_posix(exe).unwrap();
        assert!(posix_diff.contains("-- \"$6\" \"$7\""));
        let posix_merge = build_svn_merge_wrapper_posix(exe).unwrap();
        assert!(posix_merge.contains("-- \"$3\" \"$2\" \"$1\" \"$4\""));
        let win_diff = build_svn_diff_wrapper_windows(Path::new(r"C:\ClearDiff\ClearDiff.exe")).unwrap();
        assert!(win_diff.contains("-- \"%~6\" \"%~7\""));
        let win_merge = build_svn_merge_wrapper_windows(Path::new(r"C:\ClearDiff\ClearDiff.exe")).unwrap();
        assert!(win_merge.contains("-- \"%~3\" \"%~2\" \"%~1\" \"%~4\""));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn vscode_settings_jsonc_merge_backup_and_unregister() {
        let tmp = make_temp_dir("vscode");
        let settings_path = tmp.join("settings.json");
        let original = concat!(
            "\u{FEFF}{\n",
            "  // Keep comments and URLs intact during parse\n",
            "  \"editor.fontSize\": 14,\n",
            "  \"workbench.homepage\": \"https://fwpt.cn/cleardiff.html\",\n",
            "  /* block comment */\n",
            "  \"files.autoSave\": \"afterDelay\",\n",
            "}\n",
        );
        fs::write(&settings_path, original).unwrap();

        let exe = Path::new("/Applications/ClearDiff.app/Contents/MacOS/ClearDiff");
        let bak = register_vscode_at_path(&settings_path, exe)
            .unwrap()
            .expect("backup should exist");
        assert!(bak.is_file());
        assert_eq!(fs::read_to_string(&bak).unwrap(), original);

        let merged_raw = fs::read_to_string(&settings_path).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&merged_raw).unwrap();
        assert_eq!(parsed["editor.fontSize"], 14);
        assert_eq!(parsed["workbench.homepage"], "https://fwpt.cn/cleardiff.html");
        assert_eq!(
            parsed["cleardiff.executablePath"],
            "/Applications/ClearDiff.app/Contents/MacOS/ClearDiff"
        );
        assert_eq!(parsed["cleardiff.diffCommand"][1], "--");

        unregister_vscode_at_path(&settings_path).unwrap();
        let after_raw = fs::read_to_string(&settings_path).unwrap();
        let after: serde_json::Value = serde_json::from_str(&after_raw).unwrap();
        assert_eq!(after["editor.fontSize"], 14);
        assert_eq!(after["files.autoSave"], "afterDelay");
        assert!(after.get("cleardiff.executablePath").is_none());
        assert!(after.get("cleardiff.diffCommand").is_none());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn jetbrains_xml_generation_discovery_and_restore() {
        let tmp = make_temp_dir("jetbrains");
        let idea_dir = tmp.join("IntelliJIdea2024.3");
        let pycharm_dir = tmp.join("PyCharm2024.2");
        let ignored_dir = tmp.join("ConsentOptions");
        fs::create_dir_all(idea_dir.join("options")).unwrap();
        fs::create_dir_all(&pycharm_dir).unwrap();
        fs::create_dir_all(&ignored_dir).unwrap();

        let existing_xml = "<application><component name=\"ExternalDiffSettings\"><option name=\"DIFF_ENABLED\" value=\"false\" /></component></application>\n";
        let idea_xml = idea_dir.join("options").join("diff.external.xml");
        fs::write(&idea_xml, existing_xml).unwrap();

        let discovered = discover_jetbrains_config_dirs(&tmp);
        assert_eq!(discovered.len(), 2);
        assert!(discovered.contains(&idea_dir));
        assert!(discovered.contains(&pycharm_dir));

        let exe = Path::new("/usr/bin/ClearDiff");
        let written = register_jetbrains_in_dirs(&discovered, exe).unwrap();
        assert_eq!(written.len(), 2);

        let idea_after = fs::read_to_string(&idea_xml).unwrap();
        assert!(is_jetbrains_xml_configured_for_cleardiff(&idea_after));
        assert!(idea_after.contains("value=\"-- %1 %2\""));
        assert!(idea_after.contains("value=\"-- %1 %2 %3 %4\""));
        assert!(backup_path_for(&idea_xml).is_file());

        let pycharm_xml = pycharm_dir.join("options").join("diff.external.xml");
        assert!(pycharm_xml.is_file());
        assert!(!backup_path_for(&pycharm_xml).exists());

        unregister_jetbrains_in_dirs(&discovered).unwrap();
        assert_eq!(fs::read_to_string(&idea_xml).unwrap(), existing_xml);
        assert!(!backup_path_for(&idea_xml).exists());
        assert!(!pycharm_xml.exists());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn rejects_unknown_tool_id_and_unsafe_paths() {
        let res = configure_ide_vcs_tool("nonexistent-tool", true, Path::new("/usr/bin/ClearDiff"));
        assert!(res.is_err());

        assert!(validate_executable_path(Path::new("")).is_err());
        assert!(validate_executable_path(Path::new("/tmp/ClearDiff;rm -rf /")).is_err());
        assert!(validate_executable_path(Path::new("/tmp/ClearDiff$(id)")).is_err());
    }
}
