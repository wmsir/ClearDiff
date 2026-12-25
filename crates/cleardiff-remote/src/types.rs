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
    Webdav,
    S3,
}

impl RemoteProtocol {
    pub fn default_port(self) -> u16 {
        match self {
            Self::Ftp | Self::Ftps => 21,
            Self::Sftp => 22,
            Self::Webdav | Self::S3 => 443,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Ftp => "FTP",
            Self::Ftps => "FTPS",
            Self::Sftp => "SFTP",
            Self::Webdav => "WebDAV",
            Self::S3 => "S3",
        }
    }
}

/// Persisted remote connection profile metadata (stored in `sessions.json`).
/// Sensitive credentials (passwords, S3 Secret Access Keys, SSH key passphrases) are NEVER stored
/// in this struct — they live in `RemoteSecret` inside the OS credential vault (`credential_store`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProfile {
    pub id: String,
    pub name: String,
    pub protocol: RemoteProtocol,
    /// Hostname (FTP/FTPS/SFTP) or endpoint base URL (WebDAV / S3-compatible).
    pub host: String,
    #[serde(default)]
    pub port: u16,
    /// Username (FTP/SFTP/WebDAV) or Access Key ID (S3).
    #[serde(default)]
    pub username: String,
    /// Remote root directory or S3 key prefix (e.g. `/var/www` or `releases/`).
    #[serde(default)]
    pub base_path: String,
    /// S3 bucket name (used when `protocol == RemoteProtocol::S3`).
    #[serde(default)]
    pub bucket: String,
    /// S3 region (e.g. `us-east-1`, `cn-beijing`, `auto`).
    #[serde(default)]
    pub region: String,
    /// Use HTTPS/TLS (WebDAV HTTPS, S3 HTTPS, FTPS explicit TLS).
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
}

fn default_true() -> bool {
    true
}

/// Sensitive credentials loaded transiently from the OS credential vault (never serialized to sessions.json).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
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
        return Err(format!("{field} 包含非法控制字符 / {field} contains invalid control characters"));
    }
    Ok(())
}

/// Validates a single directory child name returned by a remote server (SFTP/FTP/WebDAV).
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
    /// Backends that already pool connections (HTTP/WebDAV/S3) inherit the default delegation.
    fn open_reader(&self) -> Result<Box<dyn RemoteReader + '_>, String> {
        Ok(Box::new(DefaultRemoteReader(self)))
    }
    fn write_bytes(&self, full_rel_path: &str, data: &[u8]) -> Result<(), String>;
    fn create_dir(&self, full_rel_path: &str) -> Result<(), String>;
    fn delete_path(&self, full_rel_path: &str, is_dir: bool) -> Result<(), String>;
}
