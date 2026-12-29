//! LAN SMB (`smb://`) remote storage backend for ClearDiff.
//!
//! - **Windows (`#[cfg(windows)]`)**: safely validates and resolves `smb://host/share/subpath`
//!   to UNC `\\host\share\subpath` and uses native filesystem calls for directory listing,
//!   bounded file reads/writes, directory creation, deletion, rename, and mtime updates.
//! - **macOS / Linux (`#[cfg(not(windows))]`)**: natively operates on mounted SMB volume paths
//!   (`/Volumes/...`, `/mnt/...`, `/media/...`, `/run/user/.../gvfs/smb-share:...`) OR executes
//!   bounded `smbclient` subprocesses (<= 30s timeout, `--` option termination, credentials stored
//!   exclusively in an ephemeral `0600` auth file — never passed in argv).

use std::collections::{HashSet, VecDeque};
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::Ipv6Addr;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};

use crate::types::{
    is_safe_remote_child_name, reject_control_chars, RemoteBackend, RemoteEntry, RemoteProfile,
    RemoteProtocol, RemoteRangeChunk, RemoteSecret, RemoteTestResult, DEFAULT_MAX_REMOTE_DEPTH,
    MAX_REMOTE_ENTRIES, MAX_REMOTE_FILE_BYTES, MAX_REMOTE_RANGE_BYTES,
};

#[cfg(not(windows))]
const SMBCLIENT_TIMEOUT_SECS: u64 = 30;
#[cfg(not(windows))]
const MAX_SMBCLIENT_STDOUT_BYTES: u64 = 8 * 1024 * 1024;
#[cfg(not(windows))]
const MAX_SMBCLIENT_STDERR_BYTES: u64 = 256 * 1024;

/// Parsed and validated SMB target components (`smb://host[:port]/share[/subpath]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SmbTarget {
    pub host: String,
    pub share: String,
    pub base_subpath: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
}

fn validate_smb_host(raw: &str) -> Result<String, String> {
    let host = raw.trim();
    if host.is_empty() || host.len() > 255 {
        return Err("SMB 主机名无效或为空 / Invalid or empty SMB host".into());
    }
    reject_control_chars(host, "SMB host")?;
    if host == "." || host == ".." || host.starts_with('-') {
        return Err(format!("拒绝非法的 SMB 主机名 / Rejected SMB host: {host}"));
    }
    if host.contains('@')
        || host.contains('/')
        || host.contains('\\')
        || host.chars().any(char::is_whitespace)
    {
        return Err(format!(
            "SMB 主机名包含非法字符 / SMB host contains forbidden characters: {host}"
        ));
    }
    if let Some(inner) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        inner
            .parse::<Ipv6Addr>()
            .map_err(|_| format!("SMB IPv6 主机格式无效 / Invalid SMB IPv6 host: {host}"))?;
        return Ok(host.to_string());
    }
    if host.contains("..") {
        return Err(format!(
            "SMB 主机名不允许包含连续点号 / SMB host cannot contain '..': {host}"
        ));
    }
    if !host
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
    {
        return Err(format!(
            "SMB 主机名包含不受支持的字符 / Unsupported characters in SMB host: {host}"
        ));
    }
    Ok(host.to_string())
}

fn validate_smb_share(raw: &str) -> Result<String, String> {
    if raw.is_empty() || raw.len() > 255 || raw != raw.trim() {
        return Err("SMB 共享名无效或为空 / Invalid or empty SMB share name".into());
    }
    reject_control_chars(raw, "SMB share")?;
    if raw == "." || raw == ".." {
        return Err(format!(
            "拒绝非法的 SMB 共享名 / Rejected SMB share name: {raw}"
        ));
    }
    if raw.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']) {
        return Err(format!(
            "SMB 共享名包含非法字符 / SMB share contains forbidden characters: {raw}"
        ));
    }
    Ok(raw.to_string())
}

/// Strictly validates a relative path within an SMB share, rejecting `..` traversal,
/// NUL/control characters, drive prefixes (`C:`), and forbidden filename characters.
pub fn validate_smb_rel_path(rel_path: &str) -> Result<Vec<String>, String> {
    reject_control_chars(rel_path, "SMB path")?;
    let trimmed = rel_path.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(format!(
            "SMB 相对路径禁止包含盘符 / Drive letter is forbidden in SMB path: {rel_path}"
        ));
    }
    let mut segments = Vec::new();
    for seg in trimmed.split(['/', '\\']) {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(format!(
                "安全拦截：SMB 路径禁止目录穿越 (..) / Path traversal ('..') rejected: {rel_path}"
            ));
        }
        if seg.contains([':', '*', '?', '"', '<', '>', '|']) {
            return Err(format!(
                "SMB 路径分段包含非法字符 / Forbidden character in SMB path segment: {seg}"
            ));
        }
        segments.push(seg.to_string());
    }
    Ok(segments)
}

/// Parses `smb://host[:port]/share[/subpath]`, `\\host\share[\subpath]`, or `//host/share[/subpath]`
/// with strict host, share, and traversal validation.
pub fn parse_smb_uri(raw: &str) -> Result<SmbTarget, String> {
    reject_control_chars(raw, "SMB URI")?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("SMB 地址不能为空 / SMB URI cannot be empty".into());
    }

    let body = if trimmed.len() >= 6 && trimmed[..6].eq_ignore_ascii_case("smb://") {
        &trimmed[6..]
    } else if let Some(rest) = trimmed.strip_prefix("\\\\") {
        rest
    } else if let Some(rest) = trimmed.strip_prefix("//") {
        rest
    } else {
        return Err(format!(
            "无效的 SMB 地址格式（需为 smb://host/share 或 \\\\host\\share）: {raw}"
        ));
    };

    if body.contains(['?', '#']) {
        return Err(format!(
            "SMB 地址不允许包含查询串或片段符 / Query or fragment not allowed in SMB URI: {raw}"
        ));
    }

    let normalized = body.replace('\\', "/");
    let mut parts = normalized.splitn(3, '/');
    let authority = parts.next().unwrap_or("");
    let share_raw = parts.next().unwrap_or("");
    let subpath_raw = parts.next().unwrap_or("");

    if authority.is_empty() {
        return Err("SMB 地址缺少主机名 / Missing host in SMB URI".into());
    }
    if authority.contains('@') {
        return Err(
            "SMB 地址禁止内嵌凭据 (@)，请使用凭据库配置用户名密码 / Embedded credentials (@) in SMB URI are rejected"
                .into(),
        );
    }

    let (host_raw, port) = if authority.starts_with('[') {
        if let Some(close_idx) = authority.find(']') {
            let host_part = &authority[..=close_idx];
            let rest = &authority[close_idx + 1..];
            if rest.is_empty() {
                (host_part, None)
            } else if let Some(p_str) = rest.strip_prefix(':') {
                let parsed = p_str
                    .parse::<u16>()
                    .map_err(|_| format!("SMB 端口号无效 / Invalid SMB port: {p_str}"))?;
                (host_part, Some(parsed))
            } else {
                return Err(format!("SMB 主机格式无效 / Invalid SMB authority: {authority}"));
            }
        } else {
            return Err(format!("SMB IPv6 地址缺少右括号 / Unclosed IPv6 host: {authority}"));
        }
    } else if let Some((h, p_str)) = authority.rsplit_once(':') {
        let parsed = p_str
            .parse::<u16>()
            .map_err(|_| format!("SMB 端口号无效 / Invalid SMB port: {p_str}"))?;
        (h, Some(parsed))
    } else {
        (authority, None)
    };

    let host = validate_smb_host(host_raw)?;
    let share = validate_smb_share(share_raw)?;
    let segs = validate_smb_rel_path(subpath_raw)?;

    Ok(SmbTarget {
        host,
        share,
        base_subpath: segs.join("/"),
        port,
    })
}

/// Safely constructs a Windows UNC path `\\host\share[\subpath]` after validating host, share,
/// and all subpath segments against traversal (`..`), NUL, and control-character injection.
pub fn build_windows_unc_path(host: &str, share: &str, subpath: &str) -> Result<String, String> {
    let clean_host = validate_smb_host(host)?;
    let clean_share = validate_smb_share(share)?;
    let segs = validate_smb_rel_path(subpath)?;
    if segs.is_empty() {
        Ok(format!("\\\\{clean_host}\\{clean_share}"))
    } else {
        Ok(format!("\\\\{clean_host}\\{clean_share}\\{}", segs.join("\\")))
    }
}

/// Resolves an `smb://host/share/base` URI plus a relative child path into a validated Windows
/// UNC path `\\host\share\base\rel`.
pub fn resolve_smb_uri_to_unc(smb_uri: &str, rel_path: &str) -> Result<String, String> {
    let target = parse_smb_uri(smb_uri)?;
    let base_segs = validate_smb_rel_path(&target.base_subpath)?;
    let rel_segs = validate_smb_rel_path(rel_path)?;
    let mut combined = base_segs;
    combined.extend(rel_segs);
    build_windows_unc_path(&target.host, &target.share, &combined.join("/"))
}

/// Returns `true` when `path` looks like a local macOS/Linux mounted SMB volume path
/// (`/Volumes/...`, `/mnt/...`, `/media/...`, or GVFS `/run/user/<uid>/gvfs/smb-share:...`)
/// and contains no control characters or `..` traversal.
pub fn is_mounted_smb_path(path: &str) -> bool {
    let trimmed = path.trim();
    if trimmed.is_empty() || reject_control_chars(trimmed, "mounted SMB path").is_err() {
        return false;
    }
    if trimmed.split('/').any(|seg| seg == "..") {
        return false;
    }
    if trimmed.starts_with("/Volumes/")
        || trimmed.starts_with("/mnt/")
        || trimmed.starts_with("/media/")
    {
        return trimmed.len() > 5;
    }
    if trimmed.starts_with("/run/user/") && trimmed.contains("/gvfs/smb-share:") {
        return true;
    }
    false
}

/// Parses directory listing output produced by `smbclient -c "ls"` into [`RemoteEntry`] items.
pub fn parse_smbclient_dir_output(stdout: &str) -> Vec<RemoteEntry> {
    let mut entries = Vec::new();
    for line in stdout.lines() {
        let trimmed_end = line.trim_end();
        if trimmed_end.is_empty() || !trimmed_end.starts_with(' ') {
            continue;
        }
        let body = trimmed_end.trim_start();
        let tokens: Vec<&str> = body.split_whitespace().collect();
        // Format: <name...> <attrs> <size> <Dow> <Mon> <DD> <HH:MM:SS> <YYYY>
        if tokens.len() < 8 {
            continue;
        }
        let n = tokens.len();
        if tokens[n - 5].len() != 3 || !tokens[n - 5].bytes().all(|b| b.is_ascii_alphabetic()) {
            continue;
        }
        let date_str = format!(
            "{} {} {} {}",
            tokens[n - 4],
            tokens[n - 3],
            tokens[n - 2],
            tokens[n - 1]
        );
        let Ok(dt) = NaiveDateTime::parse_from_str(&date_str, "%b %e %H:%M:%S %Y")
            .or_else(|_| NaiveDateTime::parse_from_str(&date_str, "%b %d %H:%M:%S %Y"))
        else {
            continue;
        };
        let Ok(size) = tokens[n - 6].parse::<u64>() else {
            continue;
        };
        let attrs = tokens[n - 7];
        if attrs.is_empty()
            || !attrs
                .bytes()
                .all(|b| matches!(b, b'D' | b'A' | b'H' | b'S' | b'R' | b'N' | b'V' | b'r'))
        {
            continue;
        }

        // Locate where the trailing `<attrs>  <size>  <date>` section starts from the right
        let Some(date_start) = body.rfind(tokens[n - 5]) else {
            continue;
        };
        let before_date = body[..date_start].trim_end();
        let Some(size_start) = before_date.rfind(tokens[n - 6]) else {
            continue;
        };
        let before_size = before_date[..size_start].trim_end();
        let Some(attrs_start) = before_size.rfind(attrs) else {
            continue;
        };
        let name = before_size[..attrs_start].trim_end();
        if !is_safe_remote_child_name(name) {
            continue;
        }

        let is_dir = attrs.contains('D');
        entries.push(RemoteEntry {
            rel_path: name.to_string(),
            is_dir,
            size: if is_dir { 0 } else { size },
            modified_ms: dt.and_utc().timestamp_millis(),
        });
        if entries.len() >= MAX_REMOTE_ENTRIES {
            break;
        }
    }
    entries
}

fn resolve_target_from_profile(profile: &RemoteProfile) -> Result<SmbTarget, String> {
    let raw_host = profile.host.trim();
    if raw_host.is_empty() {
        return Err("SMB 服务器地址不能为空 / SMB host or URI is required".into());
    }
    reject_control_chars(raw_host, "SMB host")?;
    reject_control_chars(&profile.base_path, "SMB base_path")?;
    reject_control_chars(&profile.bucket, "SMB share")?;
    reject_control_chars(&profile.drive_id, "SMB share")?;

    let mut target = if (raw_host.len() >= 6 && raw_host[..6].eq_ignore_ascii_case("smb://"))
        || raw_host.starts_with("\\\\")
        || raw_host.starts_with("//")
    {
        let mut parsed = parse_smb_uri(raw_host)?;
        let extra = validate_smb_rel_path(&profile.base_path)?;
        if !extra.is_empty() {
            let mut segs = validate_smb_rel_path(&parsed.base_subpath)?;
            segs.extend(extra);
            parsed.base_subpath = segs.join("/");
        }
        parsed
    } else {
        let host = validate_smb_host(raw_host)?;
        let base_segs = validate_smb_rel_path(&profile.base_path)?;
        let (share, rest_segs) = if !profile.bucket.trim().is_empty() {
            (validate_smb_share(profile.bucket.trim())?, base_segs)
        } else if !profile.drive_id.trim().is_empty() {
            (validate_smb_share(profile.drive_id.trim())?, base_segs)
        } else if let Some((first, rest)) = base_segs.split_first() {
            (validate_smb_share(first)?, rest.to_vec())
        } else {
            return Err(
                "SMB 配置缺少共享名（请在主机中使用 smb://host/share 或填写共享名） / SMB share name is required"
                    .into(),
            );
        };
        SmbTarget {
            host,
            share,
            base_subpath: rest_segs.join("/"),
            port: None,
        }
    };

    if target.port.is_none() && profile.port > 0 {
        target.port = Some(profile.port);
    }
    Ok(target)
}

// ---------------------------------------------------------------------------
// Native filesystem implementation (Windows UNC + Unix mounted SMB volumes)
// ---------------------------------------------------------------------------

fn join_fs_child(root: &Path, rel_path: &str) -> Result<PathBuf, String> {
    let segs = validate_smb_rel_path(rel_path)?;
    let mut path = root.to_path_buf();
    for seg in segs {
        path.push(seg);
    }
    Ok(path)
}

fn metadata_modified_ms(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn fs_list_dir_entries(root: &Path, sub_path: &str) -> Result<Vec<RemoteEntry>, String> {
    let dir_path = join_fs_child(root, sub_path)?;
    let read_dir = fs::read_dir(&dir_path)
        .map_err(|e| format!("读取 SMB 目录失败 ({}): {e}", dir_path.display()))?;
    let mut out = Vec::new();
    for entry_res in read_dir {
        let Ok(entry) = entry_res else {
            continue;
        };
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() || (!ft.is_file() && !ft.is_dir()) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_safe_remote_child_name(&name) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let is_dir = meta.is_dir();
        out.push(RemoteEntry {
            rel_path: name,
            is_dir,
            size: if is_dir { 0 } else { meta.len() },
            modified_ms: metadata_modified_ms(&meta),
        });
        if out.len() >= MAX_REMOTE_ENTRIES {
            break;
        }
    }
    out.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    Ok(out)
}

fn fs_list_recursive(
    root: &Path,
    sub_path: &str,
    max_depth: Option<usize>,
) -> Result<Vec<RemoteEntry>, String> {
    let base_dir = join_fs_child(root, sub_path)?;
    if !base_dir.is_dir() {
        return Err(format!(
            "SMB 目录不存在或不可访问 ({}) / SMB directory not found",
            base_dir.display()
        ));
    }
    let eff_max_depth = max_depth
        .map(|m| m.min(DEFAULT_MAX_REMOTE_DEPTH))
        .unwrap_or(DEFAULT_MAX_REMOTE_DEPTH);

    let mut results = Vec::new();
    let mut queue: VecDeque<(String, usize)> = VecDeque::new();
    let mut visited: HashSet<String> = HashSet::new();
    visited.insert(String::new());
    queue.push_back((String::new(), 0));

    while let Some((rel_dir, depth)) = queue.pop_front() {
        if depth > eff_max_depth {
            continue;
        }
        let query_path = if rel_dir.is_empty() {
            base_dir.clone()
        } else {
            join_fs_child(&base_dir, &rel_dir)?
        };
        let rd = fs::read_dir(&query_path)
            .map_err(|e| format!("读取 SMB 目录失败 ({}): {e}", query_path.display()))?;
        let mut level_items = Vec::new();
        for entry_res in rd {
            let Ok(entry) = entry_res else {
                continue;
            };
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() || (!ft.is_file() && !ft.is_dir()) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if !is_safe_remote_child_name(&name) {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let is_dir = meta.is_dir();
            let size = if is_dir { 0 } else { meta.len() };
            let modified_ms = metadata_modified_ms(&meta);
            level_items.push((name, is_dir, size, modified_ms));
        }
        level_items.sort_by(|a, b| a.0.cmp(&b.0));

        for (name, is_dir, size, modified_ms) in level_items {
            if results.len() >= MAX_REMOTE_ENTRIES {
                break;
            }
            let child_rel = if rel_dir.is_empty() {
                name
            } else {
                format!("{rel_dir}/{name}")
            };
            results.push(RemoteEntry {
                rel_path: child_rel.clone(),
                is_dir,
                size,
                modified_ms,
            });
            if is_dir && depth < eff_max_depth && visited.insert(child_rel.clone()) {
                queue.push_back((child_rel, depth + 1));
            }
        }
        if results.len() >= MAX_REMOTE_ENTRIES {
            break;
        }
    }
    Ok(results)
}

fn fs_read_range(
    root: &Path,
    rel_path: &str,
    offset: u64,
    max_len: usize,
) -> Result<RemoteRangeChunk, String> {
    let segs = validate_smb_rel_path(rel_path)?;
    if segs.is_empty() {
        return Err("SMB 读取文件路径不能为空 / SMB file path cannot be empty".into());
    }
    let path = join_fs_child(root, rel_path)?;
    let mut file = fs::File::open(&path)
        .map_err(|e| format!("读取 SMB 文件失败 ({}): {e}", path.display()))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("读取 SMB 文件元数据失败 ({}): {e}", path.display()))?;
    if meta.is_dir() {
        return Err(format!("SMB 目标是目录而非文件: {rel_path}"));
    }
    let total = meta.len();
    let capped_len = max_len.min(MAX_REMOTE_RANGE_BYTES);
    if offset >= total || capped_len == 0 {
        return Ok(RemoteRangeChunk {
            bytes: Vec::new(),
            total_size: Some(total),
            eof: offset >= total,
        });
    }
    if offset > 0 {
        file.seek(SeekFrom::Start(offset))
            .map_err(|e| format!("SMB 文件定位失败 ({}): {e}", path.display()))?;
    }
    let want = (capped_len as u64).min(total.saturating_sub(offset));
    let mut buf = Vec::with_capacity((want as usize).min(64 * 1024));
    file.take(capped_len as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("读取 SMB 分段内容失败 ({}): {e}", path.display()))?;
    let eof = offset.saturating_add(buf.len() as u64) >= total || buf.len() < capped_len;
    Ok(RemoteRangeChunk {
        bytes: buf,
        total_size: Some(total),
        eof,
    })
}

fn fs_read_bytes_from(root: &Path, full_rel_path: &str, offset: u64) -> Result<Vec<u8>, String> {
    let segs = validate_smb_rel_path(full_rel_path)?;
    if segs.is_empty() {
        return Err("SMB 读取文件路径不能为空 / SMB file path cannot be empty".into());
    }
    let path = join_fs_child(root, full_rel_path)?;
    let mut file = fs::File::open(&path)
        .map_err(|e| format!("读取 SMB 文件失败 ({}): {e}", path.display()))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("读取 SMB 文件元数据失败 ({}): {e}", path.display()))?;
    if meta.is_dir() {
        return Err(format!("SMB 目标是目录而非文件: {full_rel_path}"));
    }
    if offset >= meta.len() && offset > 0 {
        return Ok(Vec::new());
    }
    if offset > 0 {
        file.seek(SeekFrom::Start(offset))
            .map_err(|e| format!("SMB 文件定位失败 ({}): {e}", path.display()))?;
    }
    let mut buf = Vec::new();
    file.take(MAX_REMOTE_FILE_BYTES.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| format!("读取 SMB 文件失败 ({}): {e}", path.display()))?;
    if buf.len() as u64 > MAX_REMOTE_FILE_BYTES {
        return Err("SMB 文件体积超过 64 MB 限制 / SMB file exceeds 64 MB limit".into());
    }
    Ok(buf)
}

fn fs_write_bytes(root: &Path, full_rel_path: &str, data: &[u8]) -> Result<(), String> {
    let segs = validate_smb_rel_path(full_rel_path)?;
    if segs.is_empty() {
        return Err("SMB 写入文件路径不能为空 / SMB file path cannot be empty".into());
    }
    let path = join_fs_child(root, full_rel_path)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("创建 SMB 父目录失败 ({}): {e}", parent.display()))?;
    }
    fs::write(&path, data).map_err(|e| format!("写入 SMB 文件失败 ({}): {e}", path.display()))
}

fn fs_write_bytes_at(
    root: &Path,
    full_rel_path: &str,
    offset: u64,
    data: &[u8],
) -> Result<bool, String> {
    if offset == 0 {
        fs_write_bytes(root, full_rel_path, data)?;
        return Ok(true);
    }
    let segs = validate_smb_rel_path(full_rel_path)?;
    if segs.is_empty() {
        return Err("SMB 写入文件路径不能为空 / SMB file path cannot be empty".into());
    }
    let path = join_fs_child(root, full_rel_path)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("创建 SMB 父目录失败 ({}): {e}", parent.display()))?;
    }
    let mut file = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&path)
        .map_err(|e| format!("打开 SMB 断点写入文件失败 ({}): {e}", path.display()))?;
    file.seek(SeekFrom::Start(offset))
        .map_err(|e| format!("SMB 文件写入定位失败: {e}"))?;
    file.write_all(data)
        .map_err(|e| format!("SMB 断点写入失败: {e}"))?;
    Ok(true)
}

fn fs_create_dir(root: &Path, full_rel_path: &str) -> Result<(), String> {
    let path = join_fs_child(root, full_rel_path)?;
    fs::create_dir_all(&path).map_err(|e| format!("创建 SMB 目录失败 ({}): {e}", path.display()))
}

fn fs_delete_entry(root: &Path, full_rel_path: &str, is_dir: bool) -> Result<(), String> {
    let segs = validate_smb_rel_path(full_rel_path)?;
    if segs.is_empty() {
        return Err("拒绝删除 SMB 根目录 / Refusing to delete SMB root directory".into());
    }
    let path = join_fs_child(root, full_rel_path)?;
    let meta = fs::symlink_metadata(&path)
        .map_err(|e| format!("SMB 目标不存在 ({}): {e}", path.display()))?;
    if meta.file_type().is_symlink() {
        return Err(format!("拒绝删除 SMB 符号链接: {full_rel_path}"));
    }
    if is_dir || meta.is_dir() {
        fs::remove_dir_all(&path).map_err(|e| format!("删除 SMB 目录失败 ({}): {e}", path.display()))
    } else {
        fs::remove_file(&path).map_err(|e| format!("删除 SMB 文件失败 ({}): {e}", path.display()))
    }
}

fn fs_rename_entry(root: &Path, old_path: &str, new_path: &str) -> Result<(), String> {
    let old_segs = validate_smb_rel_path(old_path)?;
    let new_segs = validate_smb_rel_path(new_path)?;
    if old_segs.is_empty() || new_segs.is_empty() {
        return Err("SMB 重命名路径不能为空 / SMB rename paths cannot be empty".into());
    }
    if old_segs == new_segs {
        return Ok(());
    }
    let src = join_fs_child(root, old_path)?;
    let dst = join_fs_child(root, new_path)?;
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("创建 SMB 目标父目录失败 ({}): {e}", parent.display()))?;
    }
    fs::rename(&src, &dst)
        .map_err(|e| format!("SMB 重命名失败 ({} -> {}): {e}", src.display(), dst.display()))
}

fn fs_set_mtime(root: &Path, path: &str, unix_secs: i64) -> Result<(), String> {
    if unix_secs < 0 {
        return Ok(());
    }
    let segs = validate_smb_rel_path(path)?;
    if segs.is_empty() {
        return Ok(());
    }
    let target = join_fs_child(root, path)?;
    let file = fs::OpenOptions::new()
        .write(true)
        .truncate(false)
        .open(&target)
        .map_err(|e| format!("更新 SMB 文件修改时间失败 ({}): {e}", target.display()))?;
    let st = UNIX_EPOCH + Duration::from_secs(unix_secs as u64);
    file.set_modified(st)
        .map_err(|e| format!("设置 SMB 文件修改时间失败 ({}): {e}", target.display()))
}

// ---------------------------------------------------------------------------
// macOS / Linux `smbclient` bounded subprocess backend
// ---------------------------------------------------------------------------

#[cfg(not(windows))]
mod unix_smbclient {
    use std::collections::{HashSet, VecDeque};
    use std::fs;
    use std::io::{ErrorKind, Read, Write};
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    use uuid::Uuid;

    use super::{
        parse_smbclient_dir_output, validate_smb_rel_path, SmbTarget, MAX_SMBCLIENT_STDERR_BYTES,
        MAX_SMBCLIENT_STDOUT_BYTES, SMBCLIENT_TIMEOUT_SECS,
    };
    use crate::types::{
        RemoteEntry, RemoteProtocol, RemoteTestResult, DEFAULT_MAX_REMOTE_DEPTH,
        MAX_REMOTE_ENTRIES, MAX_REMOTE_FILE_BYTES,
    };

    struct TempFileGuard(PathBuf);

    impl Drop for TempFileGuard {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    pub(super) struct SmbClientRunner {
        target: SmbTarget,
        username: String,
        password: String,
    }

    fn validate_cmd_segment(seg: &str) -> Result<(), String> {
        if seg.contains(['"', '\'', ';', '`', '$', '|', '&', '\r', '\n', '\0']) {
            return Err(format!(
                "SMB 路径包含不支持的命令分隔字符 / Unsupported character in SMB path: {seg}"
            ));
        }
        Ok(())
    }

    fn build_remote_smb_path(base_subpath: &str, rel_path: &str) -> Result<String, String> {
        let mut segs = validate_smb_rel_path(base_subpath)?;
        segs.extend(validate_smb_rel_path(rel_path)?);
        for seg in &segs {
            validate_cmd_segment(seg)?;
        }
        Ok(segs.join("\\"))
    }

    fn read_stream_bounded<R: Read>(mut reader: R, limit: u64) -> (Vec<u8>, bool) {
        let mut buf = Vec::new();
        let _ = reader
            .by_ref()
            .take(limit.saturating_add(1))
            .read_to_end(&mut buf);
        let overflowed = buf.len() as u64 > limit;
        if overflowed {
            buf.truncate(limit as usize);
        }
        (buf, overflowed)
    }

    impl SmbClientRunner {
        pub(super) fn new(target: SmbTarget, username: String, password: String) -> Self {
            Self {
                target,
                username,
                password,
            }
        }

        fn create_auth_file(&self) -> Result<Option<TempFileGuard>, String> {
            if self.username.is_empty() && self.password.is_empty() {
                return Ok(None);
            }
            let auth_path = std::env::temp_dir()
                .join(format!("cleardiff-smb-auth-{}.cred", Uuid::new_v4().simple()));
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&auth_path)
                .map_err(|e| format!("创建临时 SMB 凭据文件失败: {e}"))?;
            let guard = TempFileGuard(auth_path);
            let mut content = String::new();
            if !self.username.is_empty() {
                content.push_str("username = ");
                content.push_str(&self.username);
                content.push('\n');
            }
            content.push_str("password = ");
            content.push_str(&self.password);
            content.push('\n');
            file.write_all(content.as_bytes())
                .map_err(|e| format!("写入临时 SMB 凭据文件失败: {e}"))?;
            file.flush()
                .map_err(|e| format!("刷新临时 SMB 凭据文件失败: {e}"))?;
            Ok(Some(guard))
        }

        fn run_cmd(&self, smb_cmd: &str) -> Result<String, String> {
            let auth_guard = self.create_auth_file()?;
            let service = format!("//{}/{}", self.target.host, self.target.share);
            let mut cmd = Command::new("smbclient");
            if let Some(port) = self.target.port {
                cmd.arg("-p").arg(port.to_string());
            }
            if let Some(ref guard) = auth_guard {
                cmd.arg("-A").arg(&guard.0);
            } else {
                cmd.arg("-N");
            }
            cmd.arg("-c").arg(smb_cmd).arg("--").arg(&service);
            cmd.stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());

            let mut child = cmd.spawn().map_err(|e| {
                if e.kind() == ErrorKind::NotFound {
                    "未检测到系统 smbclient 工具，请挂载 SMB 共享目录或安装 smbclient / `smbclient` not found; mount the SMB share or install smbclient".to_string()
                } else {
                    format!("启动 smbclient 失败: {e}")
                }
            })?;

            let stdout_pipe = child.stdout.take();
            let stderr_pipe = child.stderr.take();
            let out_handle = std::thread::spawn(move || {
                stdout_pipe
                    .map(|p| read_stream_bounded(p, MAX_SMBCLIENT_STDOUT_BYTES))
                    .unwrap_or_default()
            });
            let err_handle = std::thread::spawn(move || {
                stderr_pipe
                    .map(|p| read_stream_bounded(p, MAX_SMBCLIENT_STDERR_BYTES))
                    .unwrap_or_default()
            });

            let deadline = Instant::now() + Duration::from_secs(SMBCLIENT_TIMEOUT_SECS);
            let status = loop {
                match child.try_wait() {
                    Ok(Some(st)) => break st,
                    Ok(None) => {
                        if Instant::now() >= deadline {
                            let _ = child.kill();
                            let _ = child.wait();
                            let _ = out_handle.join();
                            let _ = err_handle.join();
                            return Err(format!(
                                "smbclient 执行超时（超过 {SMBCLIENT_TIMEOUT_SECS} 秒）/ smbclient timed out"
                            ));
                        }
                        std::thread::sleep(Duration::from_millis(15));
                    }
                    Err(e) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        let _ = out_handle.join();
                        let _ = err_handle.join();
                        return Err(format!("等待 smbclient 进程失败: {e}"));
                    }
                }
            };

            let (stdout_bytes, overflowed) = out_handle.join().unwrap_or_default();
            let (stderr_bytes, _) = err_handle.join().unwrap_or_default();
            if overflowed {
                return Err("smbclient 输出体积超过 8 MB 安全上限 / smbclient output exceeded 8 MB limit".into());
            }
            let stdout_str = String::from_utf8_lossy(&stdout_bytes).into_owned();
            if !status.success() {
                let stderr_str = String::from_utf8_lossy(&stderr_bytes);
                let detail = if !stderr_str.trim().is_empty() {
                    stderr_str.trim().to_string()
                } else {
                    stdout_str.trim().to_string()
                };
                return Err(format!("smbclient 执行失败: {detail}"));
            }
            Ok(stdout_str)
        }

        pub(super) fn list_dir(&self, sub_path: &str) -> Result<Vec<RemoteEntry>, String> {
            let remote_dir = build_remote_smb_path(&self.target.base_subpath, sub_path)?;
            let cmd = if remote_dir.is_empty() {
                "ls".to_string()
            } else {
                format!("cd \"{remote_dir}\"; ls")
            };
            let stdout = self.run_cmd(&cmd)?;
            Ok(parse_smbclient_dir_output(&stdout))
        }

        pub(super) fn test_connection(&self, sub_path: &str) -> Result<RemoteTestResult, String> {
            let items = self.list_dir(sub_path)?;
            Ok(RemoteTestResult {
                ok: true,
                protocol: RemoteProtocol::Smb,
                summary: format!(
                    "SMB 连接成功 ({}/{}，当前目录 {} 项)",
                    self.target.host,
                    self.target.share,
                    items.len()
                ),
                sample_entries: items.len(),
            })
        }

        pub(super) fn list_recursive(
            &self,
            sub_path: &str,
            max_depth: Option<usize>,
        ) -> Result<Vec<RemoteEntry>, String> {
            let eff_max_depth = max_depth
                .map(|m| m.min(DEFAULT_MAX_REMOTE_DEPTH))
                .unwrap_or(DEFAULT_MAX_REMOTE_DEPTH);
            let mut results = Vec::new();
            let mut queue: VecDeque<(String, usize)> = VecDeque::new();
            let mut visited: HashSet<String> = HashSet::new();
            visited.insert(String::new());
            queue.push_back((String::new(), 0));

            while let Some((rel_dir, depth)) = queue.pop_front() {
                if depth > eff_max_depth {
                    continue;
                }
                let query_sub = if rel_dir.is_empty() {
                    sub_path.to_string()
                } else if sub_path.trim().is_empty() {
                    rel_dir.clone()
                } else {
                    format!("{}/{rel_dir}", sub_path.trim_matches('/'))
                };
                let children = self.list_dir(&query_sub)?;
                for child in children {
                    if results.len() >= MAX_REMOTE_ENTRIES {
                        break;
                    }
                    let child_rel = if rel_dir.is_empty() {
                        child.rel_path
                    } else {
                        format!("{rel_dir}/{}", child.rel_path)
                    };
                    let is_dir = child.is_dir;
                    results.push(RemoteEntry {
                        rel_path: child_rel.clone(),
                        is_dir,
                        size: child.size,
                        modified_ms: child.modified_ms,
                    });
                    if is_dir && depth < eff_max_depth && visited.insert(child_rel.clone()) {
                        queue.push_back((child_rel, depth + 1));
                    }
                }
                if results.len() >= MAX_REMOTE_ENTRIES {
                    break;
                }
            }
            Ok(results)
        }

        pub(super) fn read_bytes(&self, full_rel_path: &str) -> Result<Vec<u8>, String> {
            let remote_path = build_remote_smb_path(&self.target.base_subpath, full_rel_path)?;
            if remote_path.is_empty() {
                return Err("SMB 读取路径不能为空 / SMB file path cannot be empty".into());
            }
            let tmp_path = std::env::temp_dir()
                .join(format!("cleardiff-smb-get-{}.bin", Uuid::new_v4().simple()));
            let guard = TempFileGuard(tmp_path);
            let local_str = guard.0.to_string_lossy();
            let cmd = format!("get \"{remote_path}\" \"{local_str}\"");
            let _ = self.run_cmd(&cmd)?;

            let file = fs::File::open(&guard.0)
                .map_err(|e| format!("读取 SMB 下载缓存文件失败: {e}"))?;
            let mut buf = Vec::new();
            file.take(MAX_REMOTE_FILE_BYTES.saturating_add(1))
                .read_to_end(&mut buf)
                .map_err(|e| format!("读取 SMB 下载内容失败: {e}"))?;
            if buf.len() as u64 > MAX_REMOTE_FILE_BYTES {
                return Err("SMB 文件体积超过 64 MB 限制 / SMB file exceeds 64 MB limit".into());
            }
            Ok(buf)
        }

        pub(super) fn write_bytes(&self, full_rel_path: &str, data: &[u8]) -> Result<(), String> {
            let remote_path = build_remote_smb_path(&self.target.base_subpath, full_rel_path)?;
            if remote_path.is_empty() {
                return Err("SMB 写入路径不能为空 / SMB file path cannot be empty".into());
            }
            if let Some((parent, _)) = full_rel_path.trim_matches(['/', '\\']).rsplit_once(['/', '\\'])
            {
                let _ = self.create_dir(parent);
            }
            let tmp_path = std::env::temp_dir()
                .join(format!("cleardiff-smb-put-{}.bin", Uuid::new_v4().simple()));
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp_path)
                .map_err(|e| format!("创建 SMB 上传缓存文件失败: {e}"))?;
            let guard = TempFileGuard(tmp_path);
            file.write_all(data)
                .map_err(|e| format!("写入 SMB 上传缓存文件失败: {e}"))?;
            file.flush()
                .map_err(|e| format!("刷新 SMB 上传缓存文件失败: {e}"))?;
            drop(file);

            let local_str = guard.0.to_string_lossy();
            let cmd = format!("put \"{local_str}\" \"{remote_path}\"");
            let _ = self.run_cmd(&cmd)?;
            Ok(())
        }

        pub(super) fn create_dir(&self, full_rel_path: &str) -> Result<(), String> {
            let mut segs = validate_smb_rel_path(&self.target.base_subpath)?;
            segs.extend(validate_smb_rel_path(full_rel_path)?);
            let mut acc = String::new();
            for seg in segs {
                validate_cmd_segment(&seg)?;
                if !acc.is_empty() {
                    acc.push('\\');
                }
                acc.push_str(&seg);
                let cmd = format!("mkdir \"{acc}\"");
                match self.run_cmd(&cmd) {
                    Ok(_) => {}
                    Err(err) if err.contains("NT_STATUS_OBJECT_NAME_COLLISION") => {}
                    Err(err) => return Err(err),
                }
            }
            Ok(())
        }

        pub(super) fn delete_entry(&self, full_rel_path: &str, is_dir: bool) -> Result<(), String> {
            let remote_path = build_remote_smb_path(&self.target.base_subpath, full_rel_path)?;
            if remote_path.is_empty() {
                return Err("拒绝删除 SMB 根目录 / Refusing to delete SMB root".into());
            }
            let cmd = if is_dir {
                format!("rmdir \"{remote_path}\"")
            } else {
                format!("del \"{remote_path}\"")
            };
            let _ = self.run_cmd(&cmd)?;
            Ok(())
        }

        pub(super) fn rename_entry(&self, old_path: &str, new_path: &str) -> Result<(), String> {
            let old_remote = build_remote_smb_path(&self.target.base_subpath, old_path)?;
            let new_remote = build_remote_smb_path(&self.target.base_subpath, new_path)?;
            if old_remote.is_empty() || new_remote.is_empty() {
                return Err("SMB 重命名路径不能为空 / SMB rename paths cannot be empty".into());
            }
            if old_remote == new_remote {
                return Ok(());
            }
            let cmd = format!("rename \"{old_remote}\" \"{new_remote}\"");
            let _ = self.run_cmd(&cmd)?;
            Ok(())
        }
    }
}

enum SmbDriver {
    NativeFs {
        root: PathBuf,
        display_label: String,
    },
    #[cfg(not(windows))]
    SmbClient(Box<unix_smbclient::SmbClientRunner>),
}

/// LAN SMB (`smb://`) implementation of [`RemoteBackend`].
pub struct SmbBackend {
    driver: SmbDriver,
}

impl SmbBackend {
    pub fn new(profile: &RemoteProfile, secret: &RemoteSecret) -> Result<Self, String> {
        reject_control_chars(&profile.username, "SMB username")?;
        reject_control_chars(&secret.password, "SMB password")?;

        #[cfg(not(windows))]
        {
            let mounted_candidate = if is_mounted_smb_path(&profile.host) {
                Some(profile.host.trim())
            } else if profile.host.trim().is_empty() && is_mounted_smb_path(&profile.base_path) {
                Some(profile.base_path.trim())
            } else {
                None
            };
            if let Some(mount_root) = mounted_candidate {
                let mut root = PathBuf::from(mount_root);
                if is_mounted_smb_path(&profile.host) && !profile.base_path.trim().is_empty() {
                    for seg in validate_smb_rel_path(&profile.base_path)? {
                        root.push(seg);
                    }
                }
                let display_label = root.to_string_lossy().into_owned();
                return Ok(Self {
                    driver: SmbDriver::NativeFs {
                        root,
                        display_label,
                    },
                });
            }
        }

        let target = resolve_target_from_profile(profile)?;

        #[cfg(windows)]
        {
            let unc = build_windows_unc_path(&target.host, &target.share, &target.base_subpath)?;
            let display_label = unc.clone();
            Ok(Self {
                driver: SmbDriver::NativeFs {
                    root: PathBuf::from(unc),
                    display_label,
                },
            })
        }

        #[cfg(not(windows))]
        {
            let runner = unix_smbclient::SmbClientRunner::new(
                target,
                profile.username.trim().to_string(),
                secret.password.clone(),
            );
            Ok(Self {
                driver: SmbDriver::SmbClient(Box::new(runner)),
            })
        }
    }

    /// Lists immediate entries under `sub_path` (non-recursive).
    pub fn list_dir(&self, sub_path: &str) -> Result<Vec<RemoteEntry>, String> {
        match &self.driver {
            SmbDriver::NativeFs { root, .. } => fs_list_dir_entries(root, sub_path),
            #[cfg(not(windows))]
            SmbDriver::SmbClient(runner) => runner.list_dir(sub_path),
        }
    }

    /// Deletes a file or directory under the SMB share root.
    pub fn delete_entry(&self, full_rel_path: &str, is_dir: bool) -> Result<(), String> {
        match &self.driver {
            SmbDriver::NativeFs { root, .. } => fs_delete_entry(root, full_rel_path, is_dir),
            #[cfg(not(windows))]
            SmbDriver::SmbClient(runner) => runner.delete_entry(full_rel_path, is_dir),
        }
    }

    #[cfg(test)]
    fn from_local_root_for_test(root: PathBuf) -> Self {
        let display_label = root.to_string_lossy().into_owned();
        Self {
            driver: SmbDriver::NativeFs {
                root,
                display_label,
            },
        }
    }
}

impl RemoteBackend for SmbBackend {
    fn test_connection(&self, sub_path: &str) -> Result<RemoteTestResult, String> {
        match &self.driver {
            SmbDriver::NativeFs {
                root,
                display_label,
            } => {
                let items = fs_list_dir_entries(root, sub_path)?;
                Ok(RemoteTestResult {
                    ok: true,
                    protocol: RemoteProtocol::Smb,
                    summary: format!(
                        "SMB 连接成功 ({display_label}，当前目录 {} 项)",
                        items.len()
                    ),
                    sample_entries: items.len(),
                })
            }
            #[cfg(not(windows))]
            SmbDriver::SmbClient(runner) => runner.test_connection(sub_path),
        }
    }

    fn list_recursive(
        &self,
        sub_path: &str,
        max_depth: Option<usize>,
    ) -> Result<Vec<RemoteEntry>, String> {
        match &self.driver {
            SmbDriver::NativeFs { root, .. } => fs_list_recursive(root, sub_path, max_depth),
            #[cfg(not(windows))]
            SmbDriver::SmbClient(runner) => runner.list_recursive(sub_path, max_depth),
        }
    }

    fn read_bytes(&self, full_rel_path: &str) -> Result<Vec<u8>, String> {
        self.read_bytes_from(full_rel_path, 0)
    }

    fn read_range(
        &self,
        rel_path: &str,
        offset: u64,
        max_len: usize,
    ) -> Result<RemoteRangeChunk, String> {
        match &self.driver {
            SmbDriver::NativeFs { root, .. } => fs_read_range(root, rel_path, offset, max_len),
            #[cfg(not(windows))]
            SmbDriver::SmbClient(runner) => {
                let capped_len = max_len.min(MAX_REMOTE_RANGE_BYTES);
                if capped_len == 0 {
                    return Ok(RemoteRangeChunk {
                        bytes: Vec::new(),
                        total_size: None,
                        eof: false,
                    });
                }
                let all = runner.read_bytes(rel_path)?;
                let total = all.len() as u64;
                if offset >= total {
                    return Ok(RemoteRangeChunk {
                        bytes: Vec::new(),
                        total_size: Some(total),
                        eof: true,
                    });
                }
                let start = usize::try_from(offset).unwrap_or(all.len());
                let end = start.saturating_add(capped_len).min(all.len());
                Ok(RemoteRangeChunk {
                    bytes: all[start..end].to_vec(),
                    total_size: Some(total),
                    eof: (end as u64) >= total,
                })
            }
        }
    }

    fn read_bytes_from(&self, full_rel_path: &str, offset: u64) -> Result<Vec<u8>, String> {
        match &self.driver {
            SmbDriver::NativeFs { root, .. } => fs_read_bytes_from(root, full_rel_path, offset),
            #[cfg(not(windows))]
            SmbDriver::SmbClient(runner) => {
                let all = runner.read_bytes(full_rel_path)?;
                if offset == 0 {
                    return Ok(all);
                }
                let Ok(off) = usize::try_from(offset) else {
                    return Ok(Vec::new());
                };
                if off >= all.len() {
                    Ok(Vec::new())
                } else {
                    Ok(all[off..].to_vec())
                }
            }
        }
    }

    fn write_bytes(&self, full_rel_path: &str, data: &[u8]) -> Result<(), String> {
        match &self.driver {
            SmbDriver::NativeFs { root, .. } => fs_write_bytes(root, full_rel_path, data),
            #[cfg(not(windows))]
            SmbDriver::SmbClient(runner) => runner.write_bytes(full_rel_path, data),
        }
    }

    fn write_bytes_at(
        &self,
        full_rel_path: &str,
        offset: u64,
        data: &[u8],
    ) -> Result<bool, String> {
        match &self.driver {
            SmbDriver::NativeFs { root, .. } => {
                fs_write_bytes_at(root, full_rel_path, offset, data)
            }
            #[cfg(not(windows))]
            SmbDriver::SmbClient(runner) => {
                if offset == 0 {
                    runner.write_bytes(full_rel_path, data)?;
                    Ok(true)
                } else {
                    Ok(false)
                }
            }
        }
    }

    fn create_dir(&self, full_rel_path: &str) -> Result<(), String> {
        match &self.driver {
            SmbDriver::NativeFs { root, .. } => fs_create_dir(root, full_rel_path),
            #[cfg(not(windows))]
            SmbDriver::SmbClient(runner) => runner.create_dir(full_rel_path),
        }
    }

    fn delete_path(&self, full_rel_path: &str, is_dir: bool) -> Result<(), String> {
        self.delete_entry(full_rel_path, is_dir)
    }

    fn supports_byte_resume(&self) -> bool {
        matches!(self.driver, SmbDriver::NativeFs { .. })
    }

    fn rename_entry(&self, old_path: &str, new_path: &str) -> Result<(), String> {
        match &self.driver {
            SmbDriver::NativeFs { root, .. } => fs_rename_entry(root, old_path, new_path),
            #[cfg(not(windows))]
            SmbDriver::SmbClient(runner) => runner.rename_entry(old_path, new_path),
        }
    }

    fn set_mtime(&self, path: &str, unix_secs: i64) -> Result<(), String> {
        match &self.driver {
            SmbDriver::NativeFs { root, .. } => fs_set_mtime(root, path, unix_secs),
            #[cfg(not(windows))]
            SmbDriver::SmbClient(_) => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn unc_path_builder_and_validator_accepts_valid_and_rejects_traversal_or_control_chars() {
        assert_eq!(
            resolve_smb_uri_to_unc("smb://192.168.1.20/Shared/team", "docs/readme.txt").unwrap(),
            r"\\192.168.1.20\Shared\team\docs\readme.txt"
        );
        assert_eq!(
            resolve_smb_uri_to_unc("smb://nas.local/backup", "").unwrap(),
            r"\\nas.local\backup"
        );
        assert_eq!(
            build_windows_unc_path("fileserver", "Projects", "v1.9/notes.md").unwrap(),
            r"\\fileserver\Projects\v1.9\notes.md"
        );

        let parsed = parse_smb_uri("smb://fileserver.lan:4450/share_a/sub/dir").unwrap();
        assert_eq!(parsed.host, "fileserver.lan");
        assert_eq!(parsed.port, Some(4450));
        assert_eq!(parsed.share, "share_a");
        assert_eq!(parsed.base_subpath, "sub/dir");

        for bad in [
            "smb://192.168.1.20/Shared/../admin",
            "smb://192.168.1.20/..",
            "smb://192.168.1.20/",
            "smb://user:pass@192.168.1.20/Shared",
            "smb://bad host/Shared",
            "smb://-dashhost/Shared",
            "smb://192.168.1.20/Shared\0evil",
            "smb://192.168.1.20/Shared\r\ninject",
            "http://192.168.1.20/Shared",
        ] {
            assert!(
                parse_smb_uri(bad).is_err(),
                "expected SMB URI validation failure for {bad:?}"
            );
        }

        // Subpath traversal & drive-letter injection must be rejected
        assert!(resolve_smb_uri_to_unc("smb://nas/share", "../escape.txt").is_err());
        assert!(resolve_smb_uri_to_unc("smb://nas/share", "a/../../escape.txt").is_err());
        assert!(resolve_smb_uri_to_unc("smb://nas/share", "C:\\Windows\\win.ini").is_err());
        assert!(resolve_smb_uri_to_unc("smb://nas/share", "bad\0name.txt").is_err());
    }

    #[test]
    fn detects_mounted_smb_paths_and_rejects_traversal() {
        assert!(is_mounted_smb_path("/Volumes/CompanyShare/docs"));
        assert!(is_mounted_smb_path("/mnt/nas_share"));
        assert!(is_mounted_smb_path(
            "/run/user/1000/gvfs/smb-share:server=nas.local,share=docs/sub"
        ));
        assert!(!is_mounted_smb_path("/Volumes/CompanyShare/../etc"));
        assert!(!is_mounted_smb_path("/tmp/not-smb"));
        assert!(!is_mounted_smb_path("smb://nas/share"));
    }

    #[test]
    fn parses_smbclient_dir_listing_with_spaces_and_dates() {
        let sample = concat!(
            "  .                                   D        0  Mon Dec 28 10:20:30 2026\n",
            "  ..                                  D        0  Mon Dec 28 10:20:30 2026\n",
            "  docs                                D        0  Sun Dec 27 09:15:00 2026\n",
            "  Q4 Financial Report.pdf             A    54321  Mon Dec 28 12:00:00 2026\n",
            "  readme.txt                          N      512  Tue Dec  8 08:30:45 2026\n",
            "\n",
            "\t\t10240000 blocks of size 4096. 5120000 blocks available\n"
        );

        let entries = parse_smbclient_dir_output(sample);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].rel_path, "docs");
        assert!(entries[0].is_dir);
        assert_eq!(entries[1].rel_path, "Q4 Financial Report.pdf");
        assert!(!entries[1].is_dir);
        assert_eq!(entries[1].size, 54321);
        assert!(entries[1].modified_ms > 0);
        assert_eq!(entries[2].rel_path, "readme.txt");
        assert_eq!(entries[2].size, 512);
    }

    #[test]
    fn native_smb_backend_crud_operations_work_end_to_end() {
        let tmp = std::env::temp_dir().join(format!("cleardiff-smb-test-{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let backend = SmbBackend::from_local_root_for_test(tmp.clone());

        backend.create_dir("nested/sub").unwrap();
        backend
            .write_bytes("nested/sub/hello.txt", b"Hello SMB World")
            .unwrap();
        backend.set_mtime("nested/sub/hello.txt", 1_700_000_000).unwrap();

        let test_res = backend.test_connection("").unwrap();
        assert!(test_res.ok);
        assert_eq!(test_res.protocol, RemoteProtocol::Smb);
        assert_eq!(test_res.sample_entries, 1);

        let top = backend.list_dir("").unwrap();
        assert_eq!(top.len(), 1);
        assert_eq!(top[0].rel_path, "nested");
        assert!(top[0].is_dir);

        let all = backend.list_recursive("", None).unwrap();
        assert!(all
            .iter()
            .any(|e| e.rel_path == "nested/sub/hello.txt" && e.size == 15));

        assert_eq!(
            backend.read_bytes("nested/sub/hello.txt").unwrap(),
            b"Hello SMB World"
        );
        assert_eq!(
            backend.read_bytes_from("nested/sub/hello.txt", 6).unwrap(),
            b"SMB World"
        );

        backend
            .rename_entry("nested/sub/hello.txt", "nested/sub/moved.txt")
            .unwrap();
        assert!(backend.read_bytes("nested/sub/hello.txt").is_err());
        assert_eq!(
            backend.read_bytes("nested/sub/moved.txt").unwrap(),
            b"Hello SMB World"
        );

        // Traversal must be rejected across all operations
        assert!(backend.read_bytes("../outside.txt").is_err());
        assert!(backend.write_bytes("../outside.txt", b"x").is_err());
        assert!(backend.delete_entry("../outside.txt", false).is_err());

        backend.delete_entry("nested/sub/moved.txt", false).unwrap();
        assert!(backend.read_bytes("nested/sub/moved.txt").is_err());
        backend.delete_path("nested", true).unwrap();
        assert!(backend.list_dir("").unwrap().is_empty());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn native_smb_read_range_streams_chunks_and_validates_bounds() {
        let tmp = std::env::temp_dir().join(format!("cleardiff-smb-range-{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let backend = SmbBackend::from_local_root_for_test(tmp.clone());

        let payload: Vec<u8> = (0..1024u32).map(|i| (i % 251) as u8).collect();
        backend.write_bytes("stream/big.bin", &payload).unwrap();

        let mut reassembled = Vec::new();
        let mut offset = 0u64;
        loop {
            let chunk = backend.read_range("stream/big.bin", offset, 300).unwrap();
            assert_eq!(chunk.total_size, Some(1024));
            reassembled.extend_from_slice(&chunk.bytes);
            offset += chunk.bytes.len() as u64;
            if chunk.eof {
                break;
            }
        }
        assert_eq!(reassembled, payload);

        let past = backend.read_range("stream/big.bin", 2000, 64).unwrap();
        assert!(past.bytes.is_empty());
        assert_eq!(past.total_size, Some(1024));
        assert!(past.eof);

        let zero = backend.read_range("stream/big.bin", 10, 0).unwrap();
        assert!(zero.bytes.is_empty());
        assert_eq!(zero.total_size, Some(1024));
        assert!(!zero.eof);

        assert!(backend.read_range("stream", 0, 16).is_err());
        assert!(backend.read_range("../escape.bin", 0, 16).is_err());

        let _ = fs::remove_dir_all(&tmp);
    }
}
