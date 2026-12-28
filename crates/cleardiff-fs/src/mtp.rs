//! Cross-platform MTP / PTP / removable portable device discovery.
//!
//! - **Linux**: scans GVFS MTP/gPhoto2 mounts under `/run/user/$UID/gvfs` as well as
//!   removable media directories `/media/$USER/*` and `/run/media/$USER/*`.
//! - **macOS**: scans `/Volumes/*`, excluding the root mount, symlinks to `/`, and
//!   Time Machine / system snapshot volumes.
//! - **Windows**: enumerates removable drive letters via Win32 `GetLogicalDrives` /
//!   `GetDriveTypeW` / `GetVolumeInformationW` / `GetDiskFreeSpaceExW` plus bounded,
//!   timeout-guarded WPD/MTP inspection with zero shell interpolation.

use std::path::Path;

use serde::{Deserialize, Serialize};

/// Metadata describing a discovered portable or removable storage device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortableDeviceInfo {
    pub id: String,
    pub name: String,
    pub mount_path: String,
    pub protocol: String,
    pub writable: bool,
    pub free_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
}

/// Discovers currently attached MTP / PTP / removable portable storage devices on the host OS.
pub fn list_portable_devices() -> Vec<PortableDeviceInfo> {
    #[cfg(target_os = "linux")]
    {
        list_linux_portable_devices()
    }
    #[cfg(target_os = "macos")]
    {
        list_macos_portable_devices()
    }
    #[cfg(target_os = "windows")]
    {
        list_windows_portable_devices()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        Vec::new()
    }
}

/// Percent-decodes UTF-8 `%XX` sequences commonly produced by GVFS mount names.
pub fn percent_decode_device_label(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let h1 = bytes[i + 1];
            let h2 = bytes[i + 2];
            if h1.is_ascii_hexdigit() && h2.is_ascii_hexdigit() {
                if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                    if let Ok(val) = u8::from_str_radix(hex_str, 16) {
                        out.push(val);
                        i += 3;
                        continue;
                    }
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parses a Linux GVFS mount directory name (`mtp:*` or `gphoto2:*`) into `(protocol, display_name)`.
/// Returns `None` for non-portable mounts (e.g., `sftp:*`, `smb-share:*`, `dav:*`) or unsafe names.
pub fn parse_gvfs_entry(dir_name: &str) -> Option<(String, String)> {
    let trimmed = dir_name.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('.')
        || trimmed.contains("..")
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return None;
    }

    let (protocol, rest) = if let Some(r) = trimmed.strip_prefix("mtp:") {
        ("mtp", r)
    } else if let Some(r) = trimmed.strip_prefix("gphoto2:") {
        ("ptp", r)
    } else {
        return None;
    };

    let host_raw = rest
        .split(',')
        .find_map(|kv| kv.strip_prefix("host="))
        .unwrap_or(rest);
    let decoded = percent_decode_device_label(host_raw);
    let cleaned = decoded
        .trim_matches(['[', ']', ' '])
        .replace('_', " ");
    let name = if cleaned.is_empty() {
        format!("{} Device", protocol.to_ascii_uppercase())
    } else {
        cleaned
    };
    Some((protocol.to_string(), name))
}

/// Returns `true` if a `/Volumes/<name>` entry on macOS represents an external/removable volume
/// rather than the root filesystem, Time Machine snapshot, or internal APFS system volume.
pub fn should_include_macos_volume(name: &str, path: &Path, is_symlink_to_root: bool) -> bool {
    if is_symlink_to_root {
        return false;
    }
    if path == Path::new("/") {
        return false;
    }
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('.')
        || trimmed.contains("..")
        || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains(".timemachine")
        || lower.contains("timemachine.localsnapshots")
        || matches!(
            lower.as_str(),
            "macintosh hd"
                | "macintosh hd - data"
                | "preboot"
                | "recovery"
                | "vm"
                | "update"
                | "com.apple.timemachine.localsnapshots"
        )
    {
        return false;
    }
    true
}

/// Parses POSIX `df -k -P` output into `(free_bytes, total_bytes)`.
pub fn parse_df_posix_output(output: &str) -> Option<(u64, u64)> {
    let line = output
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .nth(1)?;
    // POSIX `df -k -P` columns: Filesystem | 1024-blocks | Used | Available | Capacity | Mounted on
    // Walk tokens from the end or find the percentage token (`NN%` / `-`) to tolerate spaces in
    // either the filesystem label or the mount path.
    let tokens: Vec<&str> = line.split_whitespace().collect();
    if tokens.len() < 6 {
        return None;
    }
    let pct_idx = tokens.iter().rposition(|t| {
        t.strip_suffix('%')
            .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
    })?;
    if pct_idx < 3 {
        return None;
    }
    let avail_kib: u64 = tokens[pct_idx - 1].parse().ok()?;
    let total_kib: u64 = tokens[pct_idx - 3].parse().ok()?;
    Some((
        avail_kib.saturating_mul(1024),
        total_kib.saturating_mul(1024),
    ))
}

/// Parses sanitized tab-separated lines (`NAME\tPATH`) emitted by Windows WPD/MTP enumeration.
pub fn parse_windows_mtp_lines(output: &str) -> Vec<PortableDeviceInfo> {
    let mut devices = Vec::new();
    let mut seen_ids = std::collections::HashSet::new();
    for raw_line in output.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split('\t');
        let name = parts.next().unwrap_or("").trim();
        let mount_path = parts.next().unwrap_or("").trim();
        if name.is_empty()
            || name.bytes().any(|b| b < 0x20 || b == 0x7f)
            || mount_path.bytes().any(|b| b < 0x20 || b == 0x7f)
        {
            continue;
        }
        let slug = sanitize_device_id(if mount_path.is_empty() { name } else { mount_path });
        let id = format!("win-mtp-{slug}");
        if !seen_ids.insert(id.clone()) {
            continue;
        }
        let is_fs_mount = is_windows_filesystem_mount(mount_path);
        devices.push(PortableDeviceInfo {
            id,
            name: name.to_string(),
            mount_path: mount_path.to_string(),
            protocol: "mtp".to_string(),
            writable: is_fs_mount && is_dir_writable(Path::new(mount_path)),
            free_bytes: None,
            total_bytes: None,
        });
    }
    devices
}

fn is_windows_filesystem_mount(path: &str) -> bool {
    let b = path.as_bytes();
    (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':') || path.starts_with(r"\\")
}

/// Checks non-destructively whether an existing directory is writable (never creates probe files).
pub fn is_dir_writable(path: &Path) -> bool {
    match std::fs::metadata(path) {
        Ok(meta) => meta.is_dir() && !meta.permissions().readonly(),
        Err(_) => false,
    }
}

/// Produces a deterministic URL/JSON-safe device identifier slug from a mount path or label.
pub fn sanitize_device_id(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(64));
    let mut prev_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
        if out.len() >= 48 {
            break;
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "device".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Runs an OS command with a strict wall-clock timeout and bounded stdout capture (256 KiB),
/// preventing hung USB/MTP mounts or PowerShell queries from blocking callers.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn run_command_with_timeout(
    cmd: &mut std::process::Command,
    timeout: std::time::Duration,
) -> Option<String> {
    use std::io::Read;
    use std::process::Stdio;
    use std::time::Instant;

    const MAX_STDOUT_BYTES: u64 = 256 * 1024;
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    let mut child = cmd.spawn().ok()?;
    let stdout = child.stdout.take()?;
    let reader_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.take(MAX_STDOUT_BYTES).read_to_end(&mut buf);
        buf
    });

    let deadline = Instant::now() + timeout;
    let exited_ok = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break false;
                }
                std::thread::sleep(std::time::Duration::from_millis(30));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };

    let bytes = reader_handle.join().ok()?;
    if !exited_ok {
        return None;
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn query_posix_disk_space(path: &Path) -> (Option<u64>, Option<u64>) {
    let mut cmd = std::process::Command::new("df");
    cmd.args(["-k", "-P", "--"]).arg(path);
    match run_command_with_timeout(&mut cmd, std::time::Duration::from_secs(2))
        .as_deref()
        .and_then(parse_df_posix_output)
    {
        Some((free, total)) => (Some(free), Some(total)),
        None => (None, None),
    }
}

#[cfg(target_os = "linux")]
fn resolve_linux_uid() -> Option<String> {
    if let Ok(runtime) = std::env::var("XDG_RUNTIME_DIR") {
        let trimmed = runtime.trim().trim_end_matches('/');
        if let Some(uid) = trimmed.rsplit('/').next() {
            if !uid.is_empty() && uid.chars().all(|c| c.is_ascii_digit()) {
                return Some(uid.to_string());
            }
        }
    }
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            if let Some(uid) = rest.split_whitespace().next() {
                if !uid.is_empty() && uid.chars().all(|c| c.is_ascii_digit()) {
                    return Some(uid.to_string());
                }
            }
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn resolve_linux_user() -> Option<String> {
    let raw = std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return None;
    }
    Some(trimmed.to_string())
}

#[cfg(target_os = "linux")]
fn list_linux_portable_devices() -> Vec<PortableDeviceInfo> {
    use std::collections::HashSet;
    use std::path::PathBuf;

    let mut devices = Vec::new();
    let mut seen_paths: HashSet<String> = HashSet::new();

    // 1. GVFS MTP / gPhoto2 mounts under /run/user/$UID/gvfs
    let gvfs_root = std::env::var("XDG_RUNTIME_DIR")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|s| PathBuf::from(s).join("gvfs"))
        .or_else(|| resolve_linux_uid().map(|uid| PathBuf::from(format!("/run/user/{uid}/gvfs"))));

    if let Some(gvfs_dir) = gvfs_root {
        if let Ok(rd) = std::fs::read_dir(&gvfs_dir) {
            for entry in rd.flatten() {
                let raw_name = entry.file_name().to_string_lossy().into_owned();
                let Some((protocol, display_name)) = parse_gvfs_entry(&raw_name) else {
                    continue;
                };
                let mount = entry.path();
                if !mount.is_dir() {
                    continue;
                }
                let mount_str = cleardiff_core::clean_display_path(&mount);
                if !seen_paths.insert(mount_str.clone()) {
                    continue;
                }
                let (free_bytes, total_bytes) = query_posix_disk_space(&mount);
                devices.push(PortableDeviceInfo {
                    id: format!("linux-{protocol}-{}", sanitize_device_id(&raw_name)),
                    name: display_name,
                    mount_path: mount_str,
                    protocol,
                    writable: is_dir_writable(&mount),
                    free_bytes,
                    total_bytes,
                });
            }
        }
    }

    // 2. Removable media mounts under /media/$USER/* and /run/media/$USER/*
    if let Some(user) = resolve_linux_user() {
        for base in [
            PathBuf::from(format!("/media/{user}")),
            PathBuf::from(format!("/run/media/{user}")),
        ] {
            let Ok(rd) = std::fs::read_dir(&base) else {
                continue;
            };
            for entry in rd.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.is_empty() || name.starts_with('.') {
                    continue;
                }
                let mount = entry.path();
                if !mount.is_dir() {
                    continue;
                }
                let mount_str = cleardiff_core::clean_display_path(&mount);
                if !seen_paths.insert(mount_str.clone()) {
                    continue;
                }
                let (free_bytes, total_bytes) = query_posix_disk_space(&mount);
                devices.push(PortableDeviceInfo {
                    id: format!("linux-usb-{}", sanitize_device_id(&mount_str)),
                    name,
                    mount_path: mount_str,
                    protocol: "usb".to_string(),
                    writable: is_dir_writable(&mount),
                    free_bytes,
                    total_bytes,
                });
            }
        }
    }

    devices.sort_by(|a, b| a.protocol.cmp(&b.protocol).then_with(|| a.name.cmp(&b.name)));
    devices
}

#[cfg(target_os = "macos")]
fn list_macos_portable_devices() -> Vec<PortableDeviceInfo> {
    use std::collections::HashSet;

    let mut devices = Vec::new();
    let mut seen_paths: HashSet<String> = HashSet::new();

    let Ok(rd) = std::fs::read_dir("/Volumes") else {
        return devices;
    };

    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let is_symlink_to_root = std::fs::symlink_metadata(&path)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
            && std::fs::read_link(&path)
                .map(|target| target == Path::new("/"))
                .unwrap_or(false);

        if !should_include_macos_volume(&name, &path, is_symlink_to_root) {
            continue;
        }
        if !path.is_dir() {
            continue;
        }
        let mount_str = cleardiff_core::clean_display_path(&path);
        if !seen_paths.insert(mount_str.clone()) {
            continue;
        }
        let lower_name = name.to_ascii_lowercase();
        let protocol = if lower_name.contains("mtp") || lower_name.contains("android") {
            "mtp".to_string()
        } else {
            "usb".to_string()
        };
        let (free_bytes, total_bytes) = query_posix_disk_space(&path);
        devices.push(PortableDeviceInfo {
            id: format!("macos-{protocol}-{}", sanitize_device_id(&name)),
            name,
            mount_path: mount_str,
            protocol,
            writable: is_dir_writable(&path),
            free_bytes,
            total_bytes,
        });
    }

    devices.sort_by(|a, b| a.protocol.cmp(&b.protocol).then_with(|| a.name.cmp(&b.name)));
    devices
}

#[cfg(target_os = "windows")]
mod win_ffi {
    pub const DRIVE_REMOVABLE: u32 = 2;
    pub const FILE_READ_ONLY_VOLUME: u32 = 0x0008_0000;

    #[link(name = "kernel32")]
    extern "system" {
        pub fn GetLogicalDrives() -> u32;
        pub fn GetDriveTypeW(lp_root_path_name: *const u16) -> u32;
        pub fn GetVolumeInformationW(
            lp_root_path_name: *const u16,
            lp_volume_name_buffer: *mut u16,
            n_volume_name_size: u32,
            lp_volume_serial_number: *mut u32,
            lp_maximum_component_length: *mut u32,
            lp_file_system_flags: *mut u32,
            lp_file_system_name_buffer: *mut u16,
            n_file_system_name_size: u32,
        ) -> i32;
        pub fn GetDiskFreeSpaceExW(
            lp_directory_name: *const u16,
            lp_free_bytes_available_to_caller: *mut u64,
            lp_total_number_of_bytes: *mut u64,
            lp_total_number_of_free_bytes: *mut u64,
        ) -> i32;
    }
}

#[cfg(target_os = "windows")]
fn list_windows_portable_devices() -> Vec<PortableDeviceInfo> {
    use std::collections::HashSet;
    use std::os::windows::process::CommandExt;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut devices = Vec::new();
    let mut seen_mounts: HashSet<String> = HashSet::new();

    // 1. Fast Win32 API enumeration of mounted removable drive letters (USB / SD / mass storage).
    // SAFETY: GetLogicalDrives takes no pointers and returns a 26-bit mask of logical drives.
    let mask = unsafe { win_ffi::GetLogicalDrives() };
    for idx in 2u32..26u32 {
        if (mask & (1u32 << idx)) == 0 {
            continue;
        }
        let letter = (b'A' + idx as u8) as char;
        let root_str = format!("{letter}:\\");
        let wide_root: Vec<u16> = root_str.encode_utf16().chain(std::iter::once(0)).collect();

        // SAFETY: wide_root is a valid NUL-terminated UTF-16 string.
        let drive_type = unsafe { win_ffi::GetDriveTypeW(wide_root.as_ptr()) };
        if drive_type != win_ffi::DRIVE_REMOVABLE {
            continue;
        }

        let mut vol_name_buf = [0u16; 261];
        let mut fs_flags: u32 = 0;
        // SAFETY: All output buffers have matching lengths and valid pointers.
        let vol_ok = unsafe {
            win_ffi::GetVolumeInformationW(
                wide_root.as_ptr(),
                vol_name_buf.as_mut_ptr(),
                vol_name_buf.len() as u32,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut fs_flags,
                std::ptr::null_mut(),
                0,
            )
        };
        let label = if vol_ok != 0 {
            let nul_pos = vol_name_buf
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(vol_name_buf.len());
            String::from_utf16_lossy(&vol_name_buf[..nul_pos])
                .trim()
                .to_string()
        } else {
            String::new()
        };
        let name = if label.is_empty() {
            format!("Removable Disk ({letter}:)")
        } else {
            format!("{label} ({letter}:)")
        };

        let mut free_avail: u64 = 0;
        let mut total_bytes: u64 = 0;
        let mut total_free: u64 = 0;
        // SAFETY: wide_root is NUL-terminated UTF-16 and all u64 out-pointers are valid.
        let space_ok = unsafe {
            win_ffi::GetDiskFreeSpaceExW(
                wide_root.as_ptr(),
                &mut free_avail,
                &mut total_bytes,
                &mut total_free,
            )
        };
        let (free_opt, total_opt) = if space_ok != 0 {
            (Some(free_avail), Some(total_bytes))
        } else {
            (None, None)
        };
        let writable = if vol_ok != 0 {
            (fs_flags & win_ffi::FILE_READ_ONLY_VOLUME) == 0
        } else {
            is_dir_writable(Path::new(&root_str))
        };

        seen_mounts.insert(root_str.to_ascii_lowercase());
        devices.push(PortableDeviceInfo {
            id: format!("win-drive-{}", letter.to_ascii_lowercase()),
            name,
            mount_path: root_str,
            protocol: "usb".to_string(),
            writable,
            free_bytes: free_opt,
            total_bytes: total_opt,
        });
    }

    // 2. Bounded, injection-free PowerShell Shell.Application WPD/MTP portable device inspection.
    // The script is a compile-time constant with zero user-controlled interpolation.
    const STATIC_WPD_PS_SCRIPT: &str = concat!(
        "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; ",
        "try { ",
        "$sh = New-Object -ComObject Shell.Application; ",
        "$ns = $sh.NameSpace(17); ",
        "if ($ns) { ",
        "foreach ($it in $ns.Items()) { ",
        "if (-not $it.IsFileSystem) { ",
        "$n = ($it.Name -replace '[\\r\\n\\t]', ' ').Trim(); ",
        "$p = ($it.Path -replace '[\\r\\n\\t]', ' ').Trim(); ",
        "if ($n) { Write-Output ($n + \"`t\" + $p) } ",
        "} ",
        "} ",
        "} ",
        "} catch { }"
    );

    let mut cmd = std::process::Command::new("powershell.exe");
    cmd.creation_flags(CREATE_NO_WINDOW).args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        STATIC_WPD_PS_SCRIPT,
    ]);
    if let Some(output) = run_command_with_timeout(&mut cmd, std::time::Duration::from_secs(3)) {
        for dev in parse_windows_mtp_lines(&output) {
            let key = dev.mount_path.to_ascii_lowercase();
            if key.is_empty() || !seen_mounts.contains(&key) {
                devices.push(dev);
            }
        }
    }

    devices.sort_by(|a, b| a.protocol.cmp(&b.protocol).then_with(|| a.name.cmp(&b.name)));
    devices
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gvfs_mtp_and_gphoto2_and_rejects_unrelated_or_unsafe_mounts() {
        assert_eq!(
            parse_gvfs_entry("mtp:host=Google_Pixel_8_Pro"),
            Some(("mtp".to_string(), "Google Pixel 8 Pro".to_string()))
        );
        assert_eq!(
            parse_gvfs_entry("mtp:host=%5Busb%3A001%2C007%5D"),
            Some(("mtp".to_string(), "usb:001,007".to_string()))
        );
        assert_eq!(
            parse_gvfs_entry("gphoto2:host=Canon_EOS_R6"),
            Some(("ptp".to_string(), "Canon EOS R6".to_string()))
        );
        assert_eq!(parse_gvfs_entry("sftp:host=example.com"), None);
        assert_eq!(parse_gvfs_entry("smb-share:server=nas,share=docs"), None);
        assert_eq!(parse_gvfs_entry(".hidden"), None);
        assert_eq!(parse_gvfs_entry("mtp:host=../escape"), None);
        assert_eq!(parse_gvfs_entry("mtp:host=bad\0name"), None);
    }

    #[test]
    fn filters_macos_system_and_timemachine_volumes_cleanly() {
        assert!(!should_include_macos_volume(
            "Macintosh HD",
            Path::new("/Volumes/Macintosh HD"),
            true
        ));
        assert!(!should_include_macos_volume(
            "Macintosh HD - Data",
            Path::new("/Volumes/Macintosh HD - Data"),
            false
        ));
        assert!(!should_include_macos_volume(
            ".timemachine",
            Path::new("/Volumes/.timemachine"),
            false
        ));
        assert!(!should_include_macos_volume(
            "com.apple.TimeMachine.localsnapshots",
            Path::new("/Volumes/com.apple.TimeMachine.localsnapshots"),
            false
        ));
        assert!(!should_include_macos_volume(
            "Recovery",
            Path::new("/Volumes/Recovery"),
            false
        ));
        assert!(should_include_macos_volume(
            "SAMSUNG_T7",
            Path::new("/Volumes/SAMSUNG_T7"),
            false
        ));
        assert!(should_include_macos_volume(
            "EOS_DIGITAL",
            Path::new("/Volumes/EOS_DIGITAL"),
            false
        ));
    }

    #[test]
    fn parses_posix_df_output_with_spaces_in_mount_path() {
        let sample = "\
Filesystem     1024-blocks      Used Available Capacity Mounted on
/dev/disk4s1      62464000  10464000  52000000      17% /Volumes/My Portable SSD
";
        let (free, total) = parse_df_posix_output(sample).unwrap();
        assert_eq!(free, 52_000_000 * 1024);
        assert_eq!(total, 62_464_000 * 1024);
        assert_eq!(parse_df_posix_output("invalid output"), None);
    }

    #[test]
    fn parses_windows_mtp_tab_lines_and_deduplicates() {
        let raw = "\
Pixel 8\t::{20D04FE0-3AEA-1069-A2D8-08002B30309D}\\usb#vid_18d1
Pixel 8\t::{20D04FE0-3AEA-1069-A2D8-08002B30309D}\\usb#vid_18d1
Huawei Mate 70\t::{20D04FE0-3AEA-1069-A2D8-08002B30309D}\\usb#vid_12d1
";
        let list = parse_windows_mtp_lines(raw);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "Pixel 8");
        assert_eq!(list[0].protocol, "mtp");
        assert!(!list[0].writable);
        assert_eq!(list[1].name, "Huawei Mate 70");
    }

    #[test]
    fn sanitize_device_id_produces_stable_slugs() {
        assert_eq!(sanitize_device_id("/Volumes/My USB_Drive!"), "volumes-my-usb-drive");
        assert_eq!(sanitize_device_id("///"), "device");
    }
}
