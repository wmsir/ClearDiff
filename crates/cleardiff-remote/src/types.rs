use std::fmt;

use serde::{Deserialize, Serialize};

pub const REMOTE_URI_SCHEME: &str = "remote://";
pub const MAX_REMOTE_ENTRIES: usize = 25_000;
pub const MAX_REMOTE_FILE_BYTES: u64 = 64 * 1024 * 1024;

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
