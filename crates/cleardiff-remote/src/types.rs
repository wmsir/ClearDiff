use std::fmt;
use std::io::Read;

use serde::{Deserialize, Serialize};

pub const REMOTE_URI_SCHEME: &str = "remote://";
pub const MAX_REMOTE_ENTRIES: usize = 25_000;
pub const MAX_REMOTE_FILE_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_REMOTE_RANGE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteProtocol {
    Ftp,
    Ftps,
    Sftp,
    #[serde(alias = "webDav", alias = "web_dav")]
    Webdav,
    S3,
    #[serde(alias = "one_drive", alias = "onedrive")]
    OneDrive,
    Dropbox,
    #[serde(alias = "google_drive", alias = "googledrive")]
    GoogleDrive,
    #[serde(alias = "aliyun_drive", alias = "aliyundrive")]
    AliyunDrive,
    #[serde(alias = "baidu_netdisk", alias = "baidunetdisk")]
    BaiduNetdisk,
    #[serde(alias = "cifs", alias = "smb2", alias = "smb3")]
    Smb,
    #[serde(alias = "subversion")]
    Svn,
}

impl RemoteProtocol {
    pub fn default_port(self) -> u16 {
        match self {
            Self::Ftp | Self::Ftps => 21,
            Self::Sftp => 22,
            Self::Smb => 445,
            Self::Svn => 3690,
            Self::Webdav
            | Self::S3
            | Self::OneDrive
            | Self::Dropbox
            | Self::GoogleDrive
            | Self::AliyunDrive
            | Self::BaiduNetdisk => 443,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Ftp => "FTP",
            Self::Ftps => "FTPS",
            Self::Sftp => "SFTP",
            Self::Webdav => "WebDAV",
            Self::S3 => "S3",
            Self::OneDrive => "OneDrive",
            Self::Dropbox => "Dropbox",
            Self::GoogleDrive => "Google Drive",
            Self::AliyunDrive => "Aliyun Drive",
            Self::BaiduNetdisk => "Baidu Netdisk",
            Self::Smb => "SMB",
            Self::Svn => "SVN",
        }
    }

    pub fn is_cloud(self) -> bool {
        matches!(
            self,
            Self::OneDrive
                | Self::Dropbox
                | Self::GoogleDrive
                | Self::AliyunDrive
                | Self::BaiduNetdisk
        )
    }
}

/// Persisted remote connection profile metadata (stored in `remote_profiles.json`).
/// Sensitive credentials (passwords, S3 Secret Access Keys, SSH key passphrases, OAuth tokens)
/// are NEVER stored in this struct — they live in `RemoteSecret` inside the OS credential vault.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProfile {
    pub id: String,
    pub name: String,
    pub protocol: RemoteProtocol,
    /// Hostname (FTP/FTPS/SFTP) or endpoint base URL (WebDAV / S3 / Cloud WebDAV bridge).
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub port: u16,
    /// Username (FTP/SFTP/WebDAV) or Access Key ID (S3).
    #[serde(default)]
    pub username: String,
    /// Remote root directory or object key prefix (e.g. `/var/www` or `releases/`).
    #[serde(default)]
    pub base_path: String,
    /// S3 bucket name (used when `protocol == RemoteProtocol::S3`).
    #[serde(default)]
    pub bucket: String,
    /// S3 region (e.g. `us-east-1`, `cn-beijing`, `auto`).
    #[serde(default)]
    pub region: String,
    /// Use HTTPS/TLS (WebDAV HTTPS, S3 HTTPS, FTPS explicit TLS, Cloud APIs).
    #[serde(default = "default_true")]
    pub use_tls: bool,
    /// For S3-compatible services (MinIO, Ceph, local gateways), use path-style `endpoint/bucket/key`.
    #[serde(default = "default_true")]
    pub path_style: bool,
    /// Optional path to local OpenSSH private key file (SFTP key-based auth).
    #[serde(default)]
    pub private_key_path: String,
    /// Pinned SSH host key SHA-256 fingerprint (e.g. `SHA256:...`) for SFTP TOFU MITM protection.
    #[serde(default)]
    pub host_fingerprint: String,
    /// Indicates to the UI whether a secret has been saved in the OS credential vault.
    #[serde(default)]
    pub has_secret: bool,
    /// Optional cloud drive / root container ID (OneDrive driveId, Aliyun Drive drive_id, Google Drive root/shared ID).
    #[serde(default)]
    pub drive_id: String,
    /// Optional custom cloud OpenAPI endpoint or WebDAV bridge URL (Aliyun Drive / Baidu Netdisk / custom gateway).
    #[serde(default)]
    pub api_endpoint: String,
    /// Optional non-sensitive OAuth application/client identifier.
    #[serde(default)]
    pub oauth_client_id: String,
    /// Optional SSH ProxyJump bastion chain (comma-separated `[user@]host[:port]` hops, max 4).
    #[serde(default)]
    pub ssh_proxy_jump: String,
    /// Attempt SSH agent authentication (`SSH_AUTH_SOCK` on Unix, `\\.\pipe\openssh-ssh-agent` on Windows).
    #[serde(default)]
    pub ssh_use_agent: bool,
}

impl Default for RemoteProfile {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            protocol: RemoteProtocol::Webdav,
            host: String::new(),
            port: 0,
            username: String::new(),
            base_path: String::new(),
            bucket: String::new(),
            region: String::new(),
            use_tls: true,
            path_style: true,
            private_key_path: String::new(),
            host_fingerprint: String::new(),
            has_secret: false,
            drive_id: String::new(),
            api_endpoint: String::new(),
            oauth_client_id: String::new(),
            ssh_proxy_jump: String::new(),
            ssh_use_agent: false,
        }
    }
}

fn default_true() -> bool {
    true
}

/// Sensitive credentials loaded transiently from the OS credential vault (never serialized to profile lists).
/// Custom `Debug` redacts all non-empty credential values so secrets never leak into logs.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSecret {
    /// FTP / SFTP / WebDAV password, or S3 Secret Access Key.
    #[serde(default)]
    pub password: String,
    /// Optional passphrase for encrypted SSH private keys.
    #[serde(default)]
    pub private_key_passphrase: String,
    /// Optional S3 STS session token.
    #[serde(default)]
    pub session_token: String,
    /// OAuth2 / OpenAPI Bearer access token (OneDrive, Dropbox, Google Drive, Aliyun Drive, Baidu Netdisk).
    #[serde(default)]
    pub access_token: String,
    /// Optional OAuth2 refresh token for cloud providers.
    #[serde(default)]
    pub refresh_token: String,
    /// Optional OAuth2 access token expiration timestamp (Unix epoch milliseconds).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_expires_at_ms: Option<i64>,
    /// Optional OAuth2 client ID (overrides or supplements `RemoteProfile::oauth_client_id`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_client_id: String,
    /// Optional OAuth2 client secret (confidential apps / refresh token exchange).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_client_secret: String,
    /// Optional custom OAuth2 token endpoint URL (e.g. enterprise gateway or local mock tests).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_token_endpoint: String,
}

/// Alias for cloud credential payloads stored alongside [`RemoteSecret`].
pub type CloudSecret = RemoteSecret;

impl RemoteSecret {
    pub fn has_any_secret(&self) -> bool {
        !self.password.is_empty()
            || !self.private_key_passphrase.is_empty()
            || !self.session_token.is_empty()
            || !self.access_token.is_empty()
            || !self.refresh_token.is_empty()
            || !self.oauth_client_secret.is_empty()
    }

    /// Returns the effective bearer token (`access_token`, falling back to `password` for
    /// backward compatibility with clients that supply tokens in the password slot).
    pub fn effective_access_token(&self) -> &str {
        let tok = self.access_token.trim();
        if !tok.is_empty() {
            tok
        } else {
            self.password.trim()
        }
    }
}

fn redacted_marker(val: &str) -> &'static str {
    if val.is_empty() {
        ""
    } else {
        "[REDACTED]"
    }
}

impl fmt::Debug for RemoteSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteSecret")
            .field("password", &redacted_marker(&self.password))
            .field(
                "private_key_passphrase",
                &redacted_marker(&self.private_key_passphrase),
            )
            .field("session_token", &redacted_marker(&self.session_token))
            .field("access_token", &redacted_marker(&self.access_token))
            .field("refresh_token", &redacted_marker(&self.refresh_token))
            .field("token_expires_at_ms", &self.token_expires_at_ms)
            .field("oauth_client_id", &self.oauth_client_id)
            .field(
                "oauth_client_secret",
                &redacted_marker(&self.oauth_client_secret),
            )
            .field("oauth_token_endpoint", &self.oauth_token_endpoint)
            .finish()
    }
}

/// Combined transient connection configuration pairing a `RemoteProfile`, its redacted
/// `RemoteSecret`, and an optional target subpath (used by remote-to-remote sync and transfers).
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteConnectionConfig {
    pub profile: RemoteProfile,
    #[serde(default)]
    pub secret: RemoteSecret,
    #[serde(default)]
    pub sub_path: String,
}

impl RemoteConnectionConfig {
    pub fn new(profile: RemoteProfile, secret: RemoteSecret) -> Self {
        Self {
            profile,
            secret,
            sub_path: String::new(),
        }
    }

    pub fn with_sub_path(mut self, sub_path: impl Into<String>) -> Self {
        self.sub_path = sub_path.into();
        self
    }

    /// Returns a stable, non-sensitive endpoint identifier for checkpoints and diagnostics.
    pub fn endpoint_uri(&self) -> String {
        if !self.profile.id.trim().is_empty() {
            return build_remote_uri(&self.profile.id, &self.sub_path);
        }
        let host = if !self.profile.api_endpoint.trim().is_empty() {
            self.profile.api_endpoint.trim()
        } else if !self.profile.host.trim().is_empty() {
            self.profile.host.trim()
        } else {
            self.profile.protocol.label()
        };
        let sub = join_remote_paths(&self.profile.base_path, &self.sub_path);
        if sub.is_empty() {
            format!("{}://{host}", self.profile.protocol.label().to_ascii_lowercase())
        } else {
            format!(
                "{}://{host}/{sub}",
                self.profile.protocol.label().to_ascii_lowercase()
            )
        }
    }
}

impl fmt::Debug for RemoteConnectionConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteConnectionConfig")
            .field("profile", &self.profile)
            .field("secret", &self.secret)
            .field("sub_path", &self.sub_path)
            .finish()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteEntry {
    /// Normalized forward-slash relative path under the browsed root (no leading or trailing `/`).
    pub rel_path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTestResult {
    pub ok: bool,
    pub protocol: RemoteProtocol,
    pub summary: String,
    pub sample_entries: usize,
}

/// Bounded byte chunk returned by [`RemoteBackend::read_range`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRangeChunk {
    pub bytes: Vec<u8>,
    #[serde(default)]
    pub total_size: Option<u64>,
    pub eof: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ParsedContentRange {
    pub start: Option<u64>,
    pub end: Option<u64>,
    pub total_size: Option<u64>,
}

/// Parses an RFC 9110 HTTP `Content-Range` header such as:
/// - `bytes 0-1023/4096`
/// - `bytes 100-199/*`
/// - `bytes */4096`
pub(crate) fn parse_content_range(raw: &str) -> Option<ParsedContentRange> {
    let trimmed = raw.trim();
    let prefix = trimmed.get(..6)?;
    if !prefix.eq_ignore_ascii_case("bytes ") {
        return None;
    }
    let rest = trimmed.get(6..)?.trim();
    let (range_part, total_part) = rest.split_once('/')?;
    let range_part = range_part.trim();
    let total_part = total_part.trim();
    let total_size = if total_part == "*" {
        None
    } else {
        Some(total_part.parse::<u64>().ok()?)
    };
    if range_part == "*" {
        return Some(ParsedContentRange {
            start: None,
            end: None,
            total_size,
        });
    }
    let (start_str, end_str) = range_part.split_once('-')?;
    let start = start_str.trim().parse::<u64>().ok()?;
    let end = end_str.trim().parse::<u64>().ok()?;
    if end < start {
        return None;
    }
    Some(ParsedContentRange {
        start: Some(start),
        end: Some(end),
        total_size,
    })
}

/// Reads an HTTP `206 Partial Content` or fallback `200 OK` response into a bounded
/// [`RemoteRangeChunk`] without buffering large (>64 MB) payloads into memory.
pub(crate) fn read_http_range_response(
    resp: ureq::Response,
    offset: u64,
    capped_len: usize,
    label: &str,
) -> Result<RemoteRangeChunk, String> {
    let status = resp.status();
    if status == 206 {
        let parsed = resp.header("Content-Range").and_then(parse_content_range);
        let total_size = parsed.and_then(|p| p.total_size);
        let mut buf = Vec::with_capacity(capped_len.min(64 * 1024));
        resp.into_reader()
            .take(capped_len as u64)
            .read_to_end(&mut buf)
            .map_err(|e| format!("读取 {label} 分段内容失败: {e}"))?;
        let eof = match total_size {
            Some(total) => offset.saturating_add(buf.len() as u64) >= total,
            None => {
                if let Some(end_incl) = parsed.and_then(|p| p.end) {
                    let expected_span = end_incl
                        .saturating_sub(offset)
                        .saturating_add(1)
                        .min(capped_len as u64);
                    (buf.len() as u64) < expected_span || buf.len() < capped_len
                } else {
                    buf.len() < capped_len
                }
            }
        };
        return Ok(RemoteRangeChunk {
            bytes: buf,
            total_size,
            eof,
        });
    }

    // Fallback when a server ignores `Range` and replies with `200 OK`.
    let content_length = resp
        .header("Content-Length")
        .and_then(|v| v.trim().parse::<u64>().ok());
    if content_length.is_some_and(|len| offset >= len) {
        return Ok(RemoteRangeChunk {
            bytes: Vec::new(),
            total_size: content_length,
            eof: true,
        });
    }
    if offset > MAX_REMOTE_FILE_BYTES {
        return Err(format!(
            "{label} 服务器不支持 Range 分段读取，无法安全跳过超过 64 MB 的偏移 / Server ignored Range header; cannot safely skip offset > 64 MB"
        ));
    }

    let mut reader = resp.into_reader();
    let mut remaining_skip = offset;
    let mut scratch = [0u8; 16 * 1024];
    let mut hit_eof_while_skipping = false;
    while remaining_skip > 0 {
        let want = (remaining_skip as usize).min(scratch.len());
        let n = reader
            .read(&mut scratch[..want])
            .map_err(|e| format!("读取 {label} 分段内容失败: {e}"))?;
        if n == 0 {
            hit_eof_while_skipping = true;
            break;
        }
        remaining_skip -= n as u64;
    }
    if hit_eof_while_skipping {
        let observed_total = content_length.or(Some(offset.saturating_sub(remaining_skip)));
        return Ok(RemoteRangeChunk {
            bytes: Vec::new(),
            total_size: observed_total,
            eof: true,
        });
    }

    let mut buf = Vec::with_capacity(capped_len.min(64 * 1024));
    reader
        .take((capped_len as u64).saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| format!("读取 {label} 分段内容失败: {e}"))?;
    let has_more = buf.len() > capped_len;
    if has_more {
        buf.truncate(capped_len);
    }
    let total_size = content_length.or_else(|| {
        if !has_more {
            Some(offset.saturating_add(buf.len() as u64))
        } else {
            None
        }
    });
    let eof = match content_length {
        Some(total) => offset.saturating_add(buf.len() as u64) >= total,
        None => !has_more,
    };
    Ok(RemoteRangeChunk {
        bytes: buf,
        total_size,
        eof,
    })
}

pub fn is_remote_uri(raw: &str) -> bool {
    raw.trim().starts_with(REMOTE_URI_SCHEME)
}

/// Parses `remote://<profile_id>` or `remote://<profile_id>/sub/path` into `(profile_id, sub_path)`.
pub fn parse_remote_uri(raw: &str) -> Option<(String, String)> {
    let rest = raw.trim().strip_prefix(REMOTE_URI_SCHEME)?;
    let (id, sub) = match rest.split_once('/') {
        Some((a, b)) => (a, b),
        None => (rest, ""),
    };
    let clean_id = id.trim();
    if clean_id.is_empty() {
        return None;
    }
    let clean_sub = normalize_remote_rel_path(sub);
    Some((clean_id.to_string(), clean_sub))
}

pub fn build_remote_uri(profile_id: &str, sub_path: &str) -> String {
    let sub = normalize_remote_rel_path(sub_path);
    if sub.is_empty() {
        format!("{REMOTE_URI_SCHEME}{}", profile_id.trim())
    } else {
        format!("{REMOTE_URI_SCHEME}{}/{sub}", profile_id.trim())
    }
}

/// Default recursion depth cap for remote directory walks to defend against server symlink cycles.
pub const DEFAULT_MAX_REMOTE_DEPTH: usize = 64;

/// Rejects CR, LF, NUL, and other ASCII control characters (prevents FTP/HTTP header/command injection).
pub fn reject_control_chars(s: &str, field: &str) -> Result<(), String> {
    if s.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(format!(
            "{field} 包含非法控制字符 / {field} contains invalid control characters"
        ));
    }
    Ok(())
}

/// Validates a single directory child name returned by a remote server (SFTP/FTP/WebDAV/Cloud).
pub fn is_safe_remote_child_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains('/')
        && !name.contains('\\')
        && !name.bytes().any(|b| b < 0x20 || b == 0x7f)
}

pub fn normalize_remote_rel_path(raw: &str) -> String {
    raw.replace('\\', "/")
        .split('/')
        .filter(|seg| {
            !seg.is_empty()
                && *seg != "."
                && *seg != ".."
                && !seg.bytes().any(|b| b < 0x20 || b == 0x7f)
        })
        .collect::<Vec<_>>()
        .join("/")
}

pub fn join_remote_paths(base: &str, sub: &str) -> String {
    let b = normalize_remote_rel_path(base);
    let s = normalize_remote_rel_path(sub);
    match (b.is_empty(), s.is_empty()) {
        (true, true) => String::new(),
        (false, true) => b,
        (true, false) => s,
        (false, false) => format!("{b}/{s}"),
    }
}

pub trait RemoteReader {
    fn read_bytes(&mut self, full_rel_path: &str) -> Result<Vec<u8>, String>;
}

struct DefaultRemoteReader<'a, B: RemoteBackend + ?Sized>(&'a B);

impl<B: RemoteBackend + ?Sized> RemoteReader for DefaultRemoteReader<'_, B> {
    fn read_bytes(&mut self, full_rel_path: &str) -> Result<Vec<u8>, String> {
        self.0.read_bytes(full_rel_path)
    }
}

pub trait RemoteBackend: Send + Sync {
    fn test_connection(&self, sub_path: &str) -> Result<RemoteTestResult, String>;
    fn list_recursive(
        &self,
        sub_path: &str,
        max_depth: Option<usize>,
    ) -> Result<Vec<RemoteEntry>, String>;
    fn read_bytes(&self, full_rel_path: &str) -> Result<Vec<u8>, String>;
    /// Opens a reusable read session (reusing TCP/SSH/FTP connections across bulk file comparisons).
    /// Backends that already pool connections (HTTP/WebDAV/S3/Cloud) inherit the default delegation.
    fn open_reader(&self) -> Result<Box<dyn RemoteReader + '_>, String> {
        Ok(Box::new(DefaultRemoteReader(self)))
    }
    fn write_bytes(&self, full_rel_path: &str, data: &[u8]) -> Result<(), String>;
    fn create_dir(&self, full_rel_path: &str) -> Result<(), String>;
    fn delete_path(&self, full_rel_path: &str, is_dir: bool) -> Result<(), String>;

    /// Reads a bounded byte range `[offset, offset + max_len)` from a remote file.
    ///
    /// Native range-capable backends (SFTP, S3, WebDAV, SMB) override this method to stream
    /// partial chunks (capped at [`MAX_REMOTE_RANGE_BYTES`] = 16 MiB) without loading large
    /// (>64 MB) files into memory.
    fn read_range(
        &self,
        rel_path: &str,
        offset: u64,
        max_len: usize,
    ) -> Result<RemoteRangeChunk, String> {
        let capped_len = max_len.min(MAX_REMOTE_RANGE_BYTES);
        if capped_len == 0 {
            return Ok(RemoteRangeChunk {
                bytes: Vec::new(),
                total_size: None,
                eof: false,
            });
        }
        let all = self.read_bytes(rel_path)?;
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
        let bytes = all[start..end].to_vec();
        let eof = (end as u64) >= total;
        Ok(RemoteRangeChunk {
            bytes,
            total_size: Some(total),
            eof,
        })
    }

    /// Reads file bytes starting from byte `offset` for resumable downloads.
    /// Protocols supporting native byte-range / offset reads override this method.
    fn read_bytes_from(&self, full_rel_path: &str, offset: u64) -> Result<Vec<u8>, String> {
        let all = self.read_bytes(full_rel_path)?;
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

    /// Writes `data` starting at byte `offset` on the remote target when supported (e.g. SFTP
    /// seek/offset write or FTP `REST`/`APPE`). Returns `Ok(true)` if the write succeeded via
    /// native offset resume, or `Ok(false)` if the caller should fall back to full `write_bytes`.
    fn write_bytes_at(
        &self,
        full_rel_path: &str,
        offset: u64,
        data: &[u8],
    ) -> Result<bool, String> {
        if offset == 0 {
            self.write_bytes(full_rel_path, data)?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Indicates whether this backend natively supports byte-offset resume operations.
    fn supports_byte_resume(&self) -> bool {
        false
    }

    /// Renames or moves a remote file or directory from `old_path` to `new_path`
    /// (both relative to the profile's `base_path`).
    fn rename_entry(&self, old_path: &str, new_path: &str) -> Result<(), String> {
        let _ = (old_path, new_path);
        Err("当前远程协议不支持重命名操作 / Rename is not supported by this remote backend".into())
    }

    /// Updates a remote file's modification timestamp (`unix_secs` UTC epoch seconds) when
    /// supported by the protocol, falling back gracefully with `Ok(())` otherwise.
    fn set_mtime(&self, path: &str, unix_secs: i64) -> Result<(), String> {
        let _ = (path, unix_secs);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MemBackend {
        data: Vec<u8>,
    }

    impl RemoteBackend for MemBackend {
        fn test_connection(&self, _sub_path: &str) -> Result<RemoteTestResult, String> {
            Ok(RemoteTestResult {
                ok: true,
                protocol: RemoteProtocol::Ftp,
                summary: "ok".into(),
                sample_entries: 1,
            })
        }

        fn list_recursive(
            &self,
            _sub_path: &str,
            _max_depth: Option<usize>,
        ) -> Result<Vec<RemoteEntry>, String> {
            Ok(Vec::new())
        }

        fn read_bytes(&self, _full_rel_path: &str) -> Result<Vec<u8>, String> {
            Ok(self.data.clone())
        }

        fn write_bytes(&self, _full_rel_path: &str, _data: &[u8]) -> Result<(), String> {
            Ok(())
        }

        fn create_dir(&self, _full_rel_path: &str) -> Result<(), String> {
            Ok(())
        }

        fn delete_path(&self, _full_rel_path: &str, _is_dir: bool) -> Result<(), String> {
            Ok(())
        }
    }

    #[test]
    fn remote_profile_serde_defaults_and_roundtrips_ssh_jump_and_agent_fields() {
        let legacy_json = r#"{"id":"p1","name":"Prod SFTP","protocol":"sftp","host":"10.0.0.1","port":22,"username":"ops"}"#;
        let legacy: RemoteProfile = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(legacy.ssh_proxy_jump, "");
        assert!(!legacy.ssh_use_agent);

        let upgraded = RemoteProfile {
            id: "p2".into(),
            name: "Bastion SFTP".into(),
            protocol: RemoteProtocol::Sftp,
            host: "10.0.1.20".into(),
            port: 22,
            username: "deploy".into(),
            ssh_proxy_jump: "jump@bastion.example.com:2222".into(),
            ssh_use_agent: true,
            ..Default::default()
        };
        let encoded = serde_json::to_string(&upgraded).unwrap();
        assert!(encoded.contains("\"sshProxyJump\":\"jump@bastion.example.com:2222\""));
        assert!(encoded.contains("\"sshUseAgent\":true"));
        let decoded: RemoteProfile = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, upgraded);
    }

    #[test]
    fn parse_content_range_handles_standard_and_invalid_headers() {
        let full = parse_content_range("bytes 0-1023/4096").unwrap();
        assert_eq!(full.start, Some(0));
        assert_eq!(full.end, Some(1023));
        assert_eq!(full.total_size, Some(4096));

        let unknown_total = parse_content_range("BYTES 50-99/*").unwrap();
        assert_eq!(unknown_total.start, Some(50));
        assert_eq!(unknown_total.end, Some(99));
        assert_eq!(unknown_total.total_size, None);

        let unsatisfied = parse_content_range("bytes */209715200").unwrap();
        assert_eq!(unsatisfied.start, None);
        assert_eq!(unsatisfied.end, None);
        assert_eq!(unsatisfied.total_size, Some(209_715_200));

        let empty_unsatisfied = parse_content_range("bytes */0").unwrap();
        assert_eq!(empty_unsatisfied.total_size, Some(0));

        for bad in [
            "",
            "items 0-10/20",
            "bytes 20-10/30",
            "bytes abc-10/30",
            "bytes 0-10/xyz",
            "bytes 0-10",
        ] {
            assert!(
                parse_content_range(bad).is_none(),
                "expected None for invalid Content-Range: {bad:?}"
            );
        }
    }

    #[test]
    fn default_remote_backend_read_range_slices_and_marks_eof_accurately() {
        let backend = MemBackend {
            data: b"0123456789".to_vec(),
        };
        let c1 = backend.read_range("f.bin", 0, 4).unwrap();
        assert_eq!(c1.bytes, b"0123");
        assert_eq!(c1.total_size, Some(10));
        assert!(!c1.eof);

        let c2 = backend.read_range("f.bin", 4, 6).unwrap();
        assert_eq!(c2.bytes, b"456789");
        assert_eq!(c2.total_size, Some(10));
        assert!(c2.eof);

        let c3 = backend.read_range("f.bin", 8, 50).unwrap();
        assert_eq!(c3.bytes, b"89");
        assert_eq!(c3.total_size, Some(10));
        assert!(c3.eof);

        let past = backend.read_range("f.bin", 10, 4).unwrap();
        assert!(past.bytes.is_empty());
        assert_eq!(past.total_size, Some(10));
        assert!(past.eof);

        let zero = backend.read_range("f.bin", 0, 0).unwrap();
        assert!(zero.bytes.is_empty());
        assert!(!zero.eof);

        let empty_backend = MemBackend { data: Vec::new() };
        let empty = empty_backend.read_range("empty.bin", 0, 16).unwrap();
        assert!(empty.bytes.is_empty());
        assert_eq!(empty.total_size, Some(0));
        assert!(empty.eof);
    }
}
