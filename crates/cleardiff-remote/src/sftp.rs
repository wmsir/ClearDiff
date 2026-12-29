//! Pure-Rust SFTP v3 client built directly on `russh 0.49` (zero libssh2 / OpenSSL / aws-lc-rs).
//! Supports SSH agent authentication (`SSH_AUTH_SOCK` / Windows OpenSSH named pipe),
//! OpenSSH private key authentication (with optional passphrase), password authentication,
//! multi-hop `ProxyJump` bastion tunneling (`direct-tcpip`), TOFU/`known_hosts` host-key
//! verification, and bounded streaming range reads (`SSH_FXP_FSTAT` + `SSH_FXP_READ`).

use std::collections::VecDeque;
use std::io::Read;
use std::net::Ipv6Addr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use base64::Engine as _;
use russh::client;
use russh_keys::key::PrivateKeyWithHashAlg;
use russh_keys::{HashAlg, PublicKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::types::{
    join_remote_paths, normalize_remote_rel_path, reject_control_chars, RemoteBackend, RemoteEntry,
    RemoteProfile, RemoteProtocol, RemoteRangeChunk, RemoteSecret, RemoteTestResult,
    MAX_REMOTE_ENTRIES, MAX_REMOTE_FILE_BYTES, MAX_REMOTE_RANGE_BYTES,
};

/// Maximum number of bastion jump hops permitted in an SSH `ProxyJump` chain.
pub const MAX_PROXY_JUMP_HOPS: usize = 4;
/// Maximum number of keys attempted from an SSH agent to avoid server auth-failure lockouts.
pub const MAX_SSH_AGENT_KEYS: usize = 16;
/// Default Windows OpenSSH Authentication Agent named pipe path.
pub const WINDOWS_OPENSSH_AGENT_PIPE: &str = r"\\.\pipe\openssh-ssh-agent";

// SFTP v3 packet types (draft-ietf-secsh-filexfer-02)
const SSH_FXP_INIT: u8 = 1;
const SSH_FXP_VERSION: u8 = 2;
const SSH_FXP_OPEN: u8 = 3;
const SSH_FXP_CLOSE: u8 = 4;
const SSH_FXP_READ: u8 = 5;
const SSH_FXP_WRITE: u8 = 6;
const SSH_FXP_FSTAT: u8 = 8;
const SSH_FXP_SETSTAT: u8 = 9;
const SSH_FXP_OPENDIR: u8 = 11;
const SSH_FXP_READDIR: u8 = 12;
const SSH_FXP_REMOVE: u8 = 13;
const SSH_FXP_MKDIR: u8 = 14;
const SSH_FXP_RMDIR: u8 = 15;
const SSH_FXP_RENAME: u8 = 18;
const SSH_FXP_STATUS: u8 = 101;
const SSH_FXP_HANDLE: u8 = 102;
const SSH_FXP_DATA: u8 = 103;
const SSH_FXP_NAME: u8 = 104;
const SSH_FXP_ATTRS: u8 = 105;

const SSH_FX_OK: u32 = 0;
const SSH_FX_EOF: u32 = 1;

const SSH_FXF_READ: u32 = 0x0000_0001;
const SSH_FXF_WRITE: u32 = 0x0000_0002;
const SSH_FXF_CREAT: u32 = 0x0000_0008;
const SSH_FXF_TRUNC: u32 = 0x0000_0010;

const SSH_FILEXFER_ATTR_SIZE: u32 = 0x0000_0001;
const SSH_FILEXFER_ATTR_UIDGID: u32 = 0x0000_0002;
const SSH_FILEXFER_ATTR_PERMISSIONS: u32 = 0x0000_0004;
const SSH_FILEXFER_ATTR_ACMODTIME: u32 = 0x0000_0008;
const SSH_FILEXFER_ATTR_EXTENDED: u32 = 0x8000_0000;

const S_IFMT: u32 = 0o170_000;
const S_IFDIR: u32 = 0o040_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostKeyDecision {
    Trusted,
    Untrusted {
        algorithm: String,
        fingerprint: String,
    },
    Mismatch {
        algorithm: String,
        expected: String,
        actual: String,
    },
}

pub fn normalize_host_fingerprint(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed
        .strip_prefix("sha256:")
        .or_else(|| trimmed.strip_prefix("SHA256:"))
    {
        format!("SHA256:{}", rest.trim().trim_end_matches('='))
    } else {
        trimmed.trim_end_matches('=').to_string()
    }
}

pub fn evaluate_host_fingerprint(
    expected_fingerprint: &str,
    algorithm: &str,
    actual_fingerprint: &str,
) -> HostKeyDecision {
    let expected = normalize_host_fingerprint(expected_fingerprint);
    let actual = normalize_host_fingerprint(actual_fingerprint);
    if expected.is_empty() {
        return HostKeyDecision::Untrusted {
            algorithm: algorithm.to_string(),
            fingerprint: actual,
        };
    }
    if expected == actual {
        HostKeyDecision::Trusted
    } else {
        HostKeyDecision::Mismatch {
            algorithm: algorithm.to_string(),
            expected,
            actual,
        }
    }
}

pub fn format_host_key_rejection(host: &str, port: u16, decision: &HostKeyDecision) -> String {
    match decision {
        HostKeyDecision::Trusted => String::new(),
        HostKeyDecision::Untrusted {
            algorithm,
            fingerprint,
        } => format!(
            "[CLEARDIFF_SFTP_UNTRUSTED_HOST|{host}|{port}|{algorithm}|{fingerprint}] 首次连接 SFTP 服务器 {host}:{port}，请核对主机指纹（{algorithm} {fingerprint}）并确认信任后再连接 / First connection to SFTP server {host}:{port}: verify and trust host key fingerprint ({algorithm} {fingerprint}) before connecting"
        ),
        HostKeyDecision::Mismatch {
            algorithm,
            expected,
            actual,
        } => format!(
            "[CLEARDIFF_SFTP_HOST_KEY_MISMATCH|{host}|{port}|{algorithm}|{expected}|{actual}] 安全警告：SFTP 服务器 {host}:{port} 主机指纹已变更（存在中间人攻击风险）！已保存指纹：{expected}，服务器返回：{actual}。已拒绝连接 / SECURITY WARNING: SFTP host key for {host}:{port} HAS CHANGED (possible MITM attack)! Expected {expected}, received {actual}. Connection refused"
        ),
    }
}

/// A single parsed bastion hop in an SSH `ProxyJump` chain (`[user@]host[:port]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxyJumpHop {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    pub host: String,
    pub port: u16,
}

fn validate_ssh_hostname(raw: &str) -> Result<String, String> {
    let host = raw.trim();
    if host.is_empty() || host.len() > 253 {
        return Err("SSH 主机名不能为空且长度不能超过 253 / SSH hostname must be 1..=253 chars".into());
    }
    reject_control_chars(host, "SSH host")?;
    if host == "."
        || host == ".."
        || host.starts_with('-')
        || host.starts_with('.')
        || host.contains("..")
    {
        return Err(format!("无效的 SSH 主机名 / Invalid SSH hostname: {host}"));
    }
    if !host
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
    {
        return Err(format!(
            "SSH 主机名包含非法字符 / SSH hostname contains invalid characters: {host}"
        ));
    }
    Ok(host.to_string())
}

fn validate_ssh_username(raw: &str) -> Result<String, String> {
    let user = raw.trim();
    if user.is_empty() || user.len() > 128 {
        return Err("SSH 跳板机用户名无效 / Invalid ProxyJump username".into());
    }
    reject_control_chars(user, "SSH username")?;
    if user.starts_with('-')
        || user.chars().any(char::is_whitespace)
        || user.contains([':', '/', '\\', '@', '?', '#', ';'])
    {
        return Err(format!(
            "SSH 跳板机用户名包含非法字符 / Invalid ProxyJump username: {user}"
        ));
    }
    Ok(user.to_string())
}

fn parse_single_proxy_jump_hop(raw: &str) -> Result<ProxyJumpHop, String> {
    let spec = raw.trim();
    if spec.is_empty() {
        return Err("SSH ProxyJump 包含空的跳板机项 / SSH ProxyJump contains an empty hop".into());
    }
    reject_control_chars(spec, "SSH ProxyJump hop")?;
    if spec.chars().any(char::is_whitespace)
        || spec.contains(['/', '\\', '?', '#', ';', '"', '\''])
    {
        return Err(format!(
            "SSH ProxyJump 跳板机格式包含非法字符 / Invalid characters in ProxyJump hop: {spec}"
        ));
    }

    let (username, host_port) = if let Some((user_part, rest)) = spec.split_once('@') {
        if rest.contains('@') {
            return Err(format!(
                "SSH ProxyJump 跳板机格式无效（包含多个 '@'）: {spec}"
            ));
        }
        (Some(validate_ssh_username(user_part)?), rest)
    } else {
        (None, spec)
    };

    if host_port.is_empty() {
        return Err(format!(
            "SSH ProxyJump 跳板机缺少主机名 / Missing host in ProxyJump hop: {spec}"
        ));
    }

    let (host, port) = if let Some(after_open) = host_port.strip_prefix('[') {
        let Some((ip_part, rest)) = after_open.split_once(']') else {
            return Err(format!(
                "SSH ProxyJump IPv6 地址缺少右括号 / Unclosed IPv6 bracket in hop: {spec}"
            ));
        };
        ip_part
            .parse::<Ipv6Addr>()
            .map_err(|_| format!("SSH ProxyJump IPv6 地址无效 / Invalid IPv6 host: {spec}"))?;
        let port = if rest.is_empty() {
            22
        } else if let Some(p_str) = rest.strip_prefix(':') {
            let p = p_str
                .parse::<u16>()
                .map_err(|_| format!("SSH ProxyJump 端口号无效 / Invalid port in hop: {spec}"))?;
            if p == 0 {
                return Err(format!(
                    "SSH ProxyJump 端口号不能为 0 / Port cannot be 0 in hop: {spec}"
                ));
            }
            p
        } else {
            return Err(format!(
                "SSH ProxyJump IPv6 地址后存在非法字符 / Trailing characters in hop: {spec}"
            ));
        };
        (ip_part.to_string(), port)
    } else if let Some((h, p_str)) = host_port.rsplit_once(':') {
        if h.contains(':') {
            return Err(format!(
                "IPv6 跳板机地址需使用方括号包裹（如 [::1]:2222） / IPv6 ProxyJump host must be bracketed: {spec}"
            ));
        }
        let port = p_str
            .parse::<u16>()
            .map_err(|_| format!("SSH ProxyJump 端口号无效 / Invalid port in hop: {spec}"))?;
        if port == 0 {
            return Err(format!(
                "SSH ProxyJump 端口号不能为 0 / Port cannot be 0 in hop: {spec}"
            ));
        }
        (validate_ssh_hostname(h)?, port)
    } else {
        (validate_ssh_hostname(host_port)?, 22)
    };

    Ok(ProxyJumpHop {
        username,
        host,
        port,
    })
}

/// Parses an OpenSSH `ProxyJump` specification (comma-separated `[user@]host[:port]` hops,
/// up to [`MAX_PROXY_JUMP_HOPS`] = 4 hops). Empty input or `"none"` returns an empty `Vec`.
pub fn parse_proxy_jump_chain(raw: &str) -> Result<Vec<ProxyJumpHop>, String> {
    reject_control_chars(raw, "SSH ProxyJump")?;
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        return Ok(Vec::new());
    }
    let parts: Vec<&str> = trimmed.split(',').collect();
    if parts.len() > MAX_PROXY_JUMP_HOPS {
        return Err(format!(
            "SSH ProxyJump 最多支持 {MAX_PROXY_JUMP_HOPS} 级跳板机（当前 {} 级） / SSH ProxyJump supports at most {MAX_PROXY_JUMP_HOPS} hops (got {})",
            parts.len(),
            parts.len()
        ));
    }
    let mut hops = Vec::with_capacity(parts.len());
    for part in parts {
        hops.push(parse_single_proxy_jump_hop(part)?);
    }
    Ok(hops)
}

fn unbracket_host(host: &str) -> &str {
    host.trim()
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host.trim())
}

fn format_socket_addr(host: &str, port: u16) -> String {
    let clean = unbracket_host(host);
    if clean.contains(':') {
        format!("[{clean}]:{port}")
    } else {
        format!("{clean}:{port}")
    }
}

fn is_plain_sha256_pin(token: &str) -> bool {
    token.starts_with("SHA256:") || token.starts_with("sha256:")
}

/// Resolves an explicit pinned SHA-256 fingerprint for `(host, port)` from `profile.host_fingerprint`.
/// Supports both legacy single-fingerprint strings (`"SHA256:..."`) for the final target host
/// and semicolon-delimited per-host pins (`"bastion:22=SHA256:...;SHA256:target"`).
fn resolve_expected_host_fingerprint(
    configured_pins: &str,
    host: &str,
    port: u16,
    is_target: bool,
) -> String {
    let trimmed = configured_pins.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let clean_host = unbracket_host(host);
    let mut target_fallback = String::new();

    for raw_token in trimmed.split(';') {
        let token = raw_token.trim();
        if token.is_empty() {
            continue;
        }
        if is_plain_sha256_pin(token) {
            if is_target && target_fallback.is_empty() {
                target_fallback = token.to_string();
            }
            continue;
        }
        if let Some((spec, fp)) = token.split_once('=') {
            let fp_trimmed = fp.trim();
            if is_plain_sha256_pin(fp_trimmed) {
                let (spec_host, spec_port) = parse_pin_host_spec(spec.trim());
                let host_matches = spec_host.eq_ignore_ascii_case(clean_host);
                let port_matches = spec_port.is_none_or(|p| p == port);
                if host_matches && port_matches {
                    return fp_trimmed.to_string();
                }
                continue;
            }
        }
        // Backward compatibility for non-prefixed raw fingerprint strings on target host
        if is_target && target_fallback.is_empty() && !trimmed.contains(';') {
            target_fallback = token.to_string();
        }
    }

    if is_target {
        target_fallback
    } else {
        String::new()
    }
}

fn parse_pin_host_spec(spec: &str) -> (&str, Option<u16>) {
    if let Some(after_open) = spec.strip_prefix('[') {
        if let Some((ip, rest)) = after_open.split_once(']') {
            let port = rest.strip_prefix(':').and_then(|p| p.parse::<u16>().ok());
            return (ip, port);
        }
    }
    if let Some((h, p_str)) = spec.rsplit_once(':') {
        if !h.contains(':') {
            if let Ok(port) = p_str.parse::<u16>() {
                return (h, Some(port));
            }
        }
    }
    (spec, None)
}

fn evaluate_known_hosts_for_key(
    host: &str,
    port: u16,
    server_public_key: &PublicKey,
    known_hosts_path: Option<&Path>,
) -> HostKeyDecision {
    let alg = server_public_key.algorithm().as_str().to_string();
    let actual_fp = normalize_host_fingerprint(
        &server_public_key.fingerprint(HashAlg::Sha256).to_string(),
    );
    let clean_host = unbracket_host(host);

    let default_path = ssh_home_dir().map(|h| h.join(".ssh").join("known_hosts"));
    let Some(path) = known_hosts_path.or(default_path.as_deref()) else {
        return HostKeyDecision::Untrusted {
            algorithm: alg,
            fingerprint: actual_fp,
        };
    };

    let mut same_alg_expected: Option<String> = None;
    if let Some(content) = read_bounded_utf8(path, MAX_SSH_CONFIG_BYTES) {
        let entries = parse_known_hosts_str(&content);
        for entry in entries {
            if entry.is_hashed {
                continue;
            }
            let port_matches = entry.port.unwrap_or(22) == port;
            if !port_matches || !ssh_wildcard_match(&entry.host_pattern, clean_host) {
                continue;
            }
            let entry_fp = normalize_host_fingerprint(&entry.fingerprint_sha256);
            if entry_fp == actual_fp {
                return HostKeyDecision::Trusted;
            }
            if entry.key_type == alg && same_alg_expected.is_none() {
                same_alg_expected = Some(entry_fp);
            }
        }
    }

    // Also verify hashed `|1|...` known_hosts entries via russh_keys
    if path.exists() {
        match russh_keys::check_known_hosts_path(clean_host, port, server_public_key, path) {
            Ok(true) => return HostKeyDecision::Trusted,
            Err(russh_keys::Error::KeyChanged { .. }) => {
                return HostKeyDecision::Mismatch {
                    algorithm: alg,
                    expected: same_alg_expected.unwrap_or_else(|| "known_hosts (hashed)".into()),
                    actual: actual_fp,
                };
            }
            Ok(false) | Err(_) => {}
        }
    }

    if let Some(expected) = same_alg_expected {
        return HostKeyDecision::Mismatch {
            algorithm: alg,
            expected,
            actual: actual_fp,
        };
    }

    HostKeyDecision::Untrusted {
        algorithm: alg,
        fingerprint: actual_fp,
    }
}

struct TofuHostKeyHandler {
    host: String,
    port: u16,
    expected_fingerprint: String,
    known_hosts_path: Option<PathBuf>,
    decision: Arc<Mutex<Option<HostKeyDecision>>>,
}

#[async_trait]
impl client::Handler for TofuHostKeyHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKey,
    ) -> Result<bool, Self::Error> {
        let alg = server_public_key.algorithm().as_str().to_string();
        let fp = server_public_key.fingerprint(HashAlg::Sha256).to_string();
        let decision = if !self.expected_fingerprint.trim().is_empty() {
            evaluate_host_fingerprint(&self.expected_fingerprint, &alg, &fp)
        } else {
            evaluate_known_hosts_for_key(
                &self.host,
                self.port,
                server_public_key,
                self.known_hosts_path.as_deref(),
            )
        };
        let ok = matches!(decision, HostKeyDecision::Trusted);
        if let Ok(mut guard) = self.decision.lock() {
            *guard = Some(decision);
        }
        Ok(ok)
    }
}

type SshHandle = client::Handle<TofuHostKeyHandler>;
type TunnelConnection = (SshHandle, Vec<SshHandle>);
type ConnectTimeoutResult =
    Result<Result<SshHandle, russh::Error>, tokio::time::error::Elapsed>;

#[derive(Debug, Clone, PartialEq, Eq)]
enum AgentAuthOutcome {
    Authenticated,
    NoMatchingKey { tried: usize, total: usize },
    Unavailable(String),
}

async fn authenticate_handle_with_agent<S>(
    handle: &mut client::Handle<TofuHostKeyHandler>,
    username: &str,
    agent: &mut russh_keys::agent::client::AgentClient<S>,
) -> AgentAuthOutcome
where
    S: russh_keys::agent::client::AgentStream + Unpin + Send + 'static,
{
    let identities =
        match tokio::time::timeout(Duration::from_secs(5), agent.request_identities()).await {
            Ok(Ok(keys)) => keys,
            Ok(Err(e)) => {
                return AgentAuthOutcome::Unavailable(format!(
                    "读取 SSH Agent 密钥列表失败: {e} / Failed to query ssh-agent identities: {e}"
                ));
            }
            Err(_) => {
                return AgentAuthOutcome::Unavailable(
                    "读取 SSH Agent 密钥列表超时 / Timed out querying ssh-agent identities".into(),
                );
            }
        };

    let total = identities.len();
    if total == 0 {
        return AgentAuthOutcome::NoMatchingKey { tried: 0, total: 0 };
    }

    let mut tried = 0usize;
    let mut last_err: Option<String> = None;
    for pubkey in identities.into_iter().take(MAX_SSH_AGENT_KEYS) {
        if handle.is_closed() {
            break;
        }
        tried += 1;
        match tokio::time::timeout(
            Duration::from_secs(10),
            handle.authenticate_publickey_with(username, pubkey, agent),
        )
        .await
        {
            Ok(Ok(true)) => return AgentAuthOutcome::Authenticated,
            Ok(Ok(false)) => continue,
            Ok(Err(e)) => {
                last_err = Some(e.to_string());
                if handle.is_closed() {
                    break;
                }
            }
            Err(_) => {
                return AgentAuthOutcome::Unavailable(
                    "SSH Agent 签名认证超时 / Timed out during ssh-agent publickey auth".into(),
                );
            }
        }
    }

    if let Some(err) = last_err {
        return AgentAuthOutcome::Unavailable(format!(
            "SSH Agent 签名失败（已尝试 {tried}/{total} 把密钥）: {err}"
        ));
    }
    AgentAuthOutcome::NoMatchingKey { tried, total }
}

#[cfg(unix)]
async fn try_authenticate_via_system_agent(
    handle: &mut client::Handle<TofuHostKeyHandler>,
    username: &str,
) -> AgentAuthOutcome {
    let Some(sock_path) = detect_ssh_agent_socket() else {
        return AgentAuthOutcome::Unavailable(
            "未检测到 SSH_AUTH_SOCK 代理套接字 / SSH_AUTH_SOCK is not set".into(),
        );
    };
    match tokio::time::timeout(
        Duration::from_secs(3),
        russh_keys::agent::client::AgentClient::connect_uds(&sock_path),
    )
    .await
    {
        Ok(Ok(mut agent)) => authenticate_handle_with_agent(handle, username, &mut agent).await,
        Ok(Err(e)) => AgentAuthOutcome::Unavailable(format!(
            "无法连接 SSH Agent ({sock_path}): {e} / Failed to connect to ssh-agent ({sock_path}): {e}"
        )),
        Err(_) => AgentAuthOutcome::Unavailable(format!(
            "连接 SSH Agent 超时 ({sock_path}) / Timed out connecting to ssh-agent ({sock_path})"
        )),
    }
}

#[cfg(windows)]
fn resolve_windows_agent_pipe_path() -> String {
    if let Some(env_sock) = std::env::var("SSH_AUTH_SOCK")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        if env_sock.starts_with(r"\\.\pipe\") || env_sock.starts_with("//./pipe/") {
            return env_sock.replace('/', "\\");
        }
    }
    WINDOWS_OPENSSH_AGENT_PIPE.to_string()
}

#[cfg(windows)]
async fn try_authenticate_via_system_agent(
    handle: &mut client::Handle<TofuHostKeyHandler>,
    username: &str,
) -> AgentAuthOutcome {
    let pipe_path = resolve_windows_agent_pipe_path();
    match tokio::time::timeout(
        Duration::from_secs(3),
        russh_keys::agent::client::AgentClient::connect_named_pipe(&pipe_path),
    )
    .await
    {
        Ok(Ok(mut agent)) => authenticate_handle_with_agent(handle, username, &mut agent).await,
        Ok(Err(e)) => AgentAuthOutcome::Unavailable(format!(
            "Windows OpenSSH Agent ({pipe_path}) 不可用或未运行: {e} / Windows OpenSSH agent pipe ({pipe_path}) unavailable: {e}"
        )),
        Err(_) => AgentAuthOutcome::Unavailable(format!(
            "连接 Windows OpenSSH Agent 超时 ({pipe_path}) / Timed out connecting to Windows OpenSSH agent ({pipe_path})"
        )),
    }
}

pub struct SftpClient {
    host: String,
    port: u16,
    username: String,
    password: String,
    private_key_path: String,
    passphrase: String,
    host_fingerprint: String,
    base_path: String,
    proxy_jumps: Vec<ProxyJumpHop>,
    ssh_use_agent: bool,
    known_hosts_path: Option<PathBuf>,
}

impl SftpClient {
    pub fn new(profile: &RemoteProfile, secret: &RemoteSecret) -> Result<Self, String> {
        let host = profile
            .host
            .trim()
            .strip_prefix("sftp://")
            .unwrap_or(profile.host.trim())
            .trim_end_matches('/')
            .to_string();
        if host.is_empty() {
            return Err("SFTP 主机地址不能为空 / SFTP host is required".into());
        }
        reject_control_chars(&host, "SFTP host")?;
        if profile.username.trim().is_empty() {
            return Err("SFTP 用户名不能为空 / SFTP username is required".into());
        }
        reject_control_chars(&profile.username, "SFTP username")?;
        let proxy_jumps = parse_proxy_jump_chain(&profile.ssh_proxy_jump)?;
        Ok(Self {
            host,
            port: if profile.port == 0 { 22 } else { profile.port },
            username: profile.username.trim().to_string(),
            password: secret.password.clone(),
            private_key_path: profile.private_key_path.trim().to_string(),
            passphrase: secret.private_key_passphrase.clone(),
            host_fingerprint: profile.host_fingerprint.trim().to_string(),
            base_path: normalize_remote_rel_path(&profile.base_path),
            proxy_jumps,
            ssh_use_agent: profile.ssh_use_agent,
            known_hosts_path: None,
        })
    }

    #[cfg(test)]
    fn with_known_hosts_path(mut self, path: PathBuf) -> Self {
        self.known_hosts_path = Some(path);
        self
    }

    fn run_async<F, T>(&self, fut: F) -> Result<T, String>
    where
        F: std::future::Future<Output = Result<T, String>>,
    {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| format!("初始化 SFTP 运行时失败: {e} / Failed to start SFTP runtime: {e}"))?;
        rt.block_on(fut)
    }

    fn make_host_key_handler(
        &self,
        host: &str,
        port: u16,
        is_target: bool,
    ) -> (TofuHostKeyHandler, Arc<Mutex<Option<HostKeyDecision>>>) {
        let decision_slot: Arc<Mutex<Option<HostKeyDecision>>> = Arc::new(Mutex::new(None));
        let expected_fingerprint =
            resolve_expected_host_fingerprint(&self.host_fingerprint, host, port, is_target);
        let handler = TofuHostKeyHandler {
            host: unbracket_host(host).to_string(),
            port,
            expected_fingerprint,
            known_hosts_path: self.known_hosts_path.clone(),
            decision: Arc::clone(&decision_slot),
        };
        (handler, decision_slot)
    }

    fn map_connect_result(
        host: &str,
        port: u16,
        role_label: &str,
        decision_slot: &Arc<Mutex<Option<HostKeyDecision>>>,
        res: ConnectTimeoutResult,
    ) -> Result<SshHandle, String> {
        let addr = format_socket_addr(host, port);
        match res {
            Ok(Ok(h)) => Ok(h),
            Ok(Err(e)) => {
                if let Ok(guard) = decision_slot.lock() {
                    if let Some(ref dec) = *guard {
                        if !matches!(dec, HostKeyDecision::Trusted) {
                            return Err(format_host_key_rejection(unbracket_host(host), port, dec));
                        }
                    }
                }
                Err(format!(
                    "无法连接 {role_label} ({addr}): {e} / Failed to connect to {role_label} ({addr}): {e}"
                ))
            }
            Err(_) => Err(format!(
                "连接 {role_label} 超时 ({addr}) / {role_label} connection timed out ({addr})"
            )),
        }
    }

    async fn connect_direct_ssh(
        &self,
        cfg: Arc<client::Config>,
        host: &str,
        port: u16,
        is_target: bool,
        role_label: &str,
    ) -> Result<client::Handle<TofuHostKeyHandler>, String> {
        let addr = format_socket_addr(host, port);
        let (handler, decision_slot) = self.make_host_key_handler(host, port, is_target);
        let res = tokio::time::timeout(
            Duration::from_secs(15),
            client::connect(cfg, &addr, handler),
        )
        .await;
        Self::map_connect_result(host, port, role_label, &decision_slot, res)
    }

    async fn connect_stream_ssh<R>(
        &self,
        cfg: Arc<client::Config>,
        stream: R,
        host: &str,
        port: u16,
        is_target: bool,
        role_label: &str,
    ) -> Result<client::Handle<TofuHostKeyHandler>, String>
    where
        R: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let (handler, decision_slot) = self.make_host_key_handler(host, port, is_target);
        let res = tokio::time::timeout(
            Duration::from_secs(15),
            client::connect_stream(cfg, stream, handler),
        )
        .await;
        Self::map_connect_result(host, port, role_label, &decision_slot, res)
    }

    async fn authenticate_handle(
        &self,
        handle: &mut client::Handle<TofuHostKeyHandler>,
        username: &str,
        role_label: &str,
    ) -> Result<(), String> {
        let has_key = !self.private_key_path.is_empty();
        let has_password = !self.password.is_empty();
        let try_agent_first = self.ssh_use_agent;
        let try_agent_fallback = !self.ssh_use_agent && !has_key && !has_password;

        let mut authed = false;
        let mut agent_note: Option<String> = None;

        if try_agent_first {
            match try_authenticate_via_system_agent(handle, username).await {
                AgentAuthOutcome::Authenticated => authed = true,
                AgentAuthOutcome::NoMatchingKey { tried, total } => {
                    agent_note = Some(format!(
                        "SSH Agent 未匹配可用密钥（已尝试 {tried}/{total} 把密钥）"
                    ));
                }
                AgentAuthOutcome::Unavailable(reason) => {
                    agent_note = Some(reason);
                }
            }
        }

        if !authed && has_key && !handle.is_closed() {
            let expanded = if let Some(rest) = self
                .private_key_path
                .strip_prefix("~/")
                .or_else(|| self.private_key_path.strip_prefix("~\\"))
            {
                std::env::var_os("HOME")
                    .or_else(|| std::env::var_os("USERPROFILE"))
                    .map(|h| PathBuf::from(h).join(rest))
                    .unwrap_or_else(|| PathBuf::from(&self.private_key_path))
            } else {
                PathBuf::from(&self.private_key_path)
            };
            cleardiff_core::validate_path(&expanded)
                .map_err(|e| format!("SSH 私钥路径无效 ({}): {e}", self.private_key_path))?;
            let pass_opt = if self.passphrase.is_empty() {
                None
            } else {
                Some(self.passphrase.as_str())
            };
            let key_pair = russh_keys::load_secret_key(&expanded, pass_opt)
                .map_err(|e| format!("加载 SSH 私钥失败 ({}): {e}", self.private_key_path))?;
            let key_with_alg = PrivateKeyWithHashAlg::new(Arc::new(key_pair), None)
                .map_err(|e| format!("SSH 密钥初始化失败: {e}"))?;
            authed = handle
                .authenticate_publickey(username, key_with_alg)
                .await
                .map_err(|e| format!("{role_label} 公钥认证失败: {e}"))?;
        }

        if !authed && has_password && !handle.is_closed() {
            authed = handle
                .authenticate_password(username, &self.password)
                .await
                .map_err(|e| format!("{role_label} 密码认证失败: {e}"))?;
        }

        if !authed && try_agent_fallback && !handle.is_closed() {
            match try_authenticate_via_system_agent(handle, username).await {
                AgentAuthOutcome::Authenticated => authed = true,
                AgentAuthOutcome::NoMatchingKey { tried, total } => {
                    agent_note = Some(format!(
                        "SSH Agent 未匹配可用密钥（已尝试 {tried}/{total} 把密钥）"
                    ));
                }
                AgentAuthOutcome::Unavailable(reason) => {
                    agent_note = Some(reason);
                }
            }
        }

        if !authed {
            if let Some(note) = agent_note {
                return Err(format!(
                    "{role_label} 身份认证未通过（{note}），请核对用户名、SSH Agent、私钥或密码 / {role_label} authentication failed ({note})"
                ));
            }
            return Err(format!(
                "{role_label} 身份认证未通过，请核对用户名、密码或私钥 / {role_label} authentication failed"
            ));
        }

        Ok(())
    }

    async fn establish_target_handle(
        &self,
        cfg: Arc<client::Config>,
    ) -> Result<TunnelConnection, String> {
        if self.proxy_jumps.is_empty() {
            let mut handle = self
                .connect_direct_ssh(cfg, &self.host, self.port, true, "SFTP 服务器")
                .await?;
            self.authenticate_handle(&mut handle, &self.username, "SFTP")
                .await?;
            return Ok((handle, Vec::new()));
        }

        let mut jump_handles = Vec::with_capacity(self.proxy_jumps.len());
        let first_hop = &self.proxy_jumps[0];
        let first_role = format!("SSH 跳板机 #1 ({}:{})", first_hop.host, first_hop.port);
        let mut current = self
            .connect_direct_ssh(
                Arc::clone(&cfg),
                &first_hop.host,
                first_hop.port,
                false,
                &first_role,
            )
            .await?;
        let first_user = first_hop.username.as_deref().unwrap_or(&self.username);
        self.authenticate_handle(&mut current, first_user, &first_role)
            .await?;

        for (idx, hop) in self.proxy_jumps.iter().enumerate().skip(1) {
            let next_host = unbracket_host(&hop.host);
            let channel = tokio::time::timeout(
                Duration::from_secs(15),
                current.channel_open_direct_tcpip(next_host, u32::from(hop.port), "127.0.0.1", 0),
            )
            .await
            .map_err(|_| {
                format!(
                    "通过跳板机建立到 {next_host}:{} 的转发隧道超时 / ProxyJump tunnel open timed out",
                    hop.port
                )
            })?
            .map_err(|e| {
                format!(
                    "通过跳板机打开 direct-tcpip 转发通道到 {next_host}:{} 失败: {e}",
                    hop.port
                )
            })?;
            jump_handles.push(current);

            let hop_role = format!("SSH 跳板机 #{} ({}:{})", idx + 1, hop.host, hop.port);
            let mut next_handle = self
                .connect_stream_ssh(
                    Arc::clone(&cfg),
                    channel.into_stream(),
                    &hop.host,
                    hop.port,
                    false,
                    &hop_role,
                )
                .await?;
            let hop_user = hop.username.as_deref().unwrap_or(&self.username);
            self.authenticate_handle(&mut next_handle, hop_user, &hop_role)
                .await?;
            current = next_handle;
        }

        let target_host = unbracket_host(&self.host);
        let target_channel = tokio::time::timeout(
            Duration::from_secs(15),
            current.channel_open_direct_tcpip(target_host, u32::from(self.port), "127.0.0.1", 0),
        )
        .await
        .map_err(|_| {
            format!(
                "通过跳板机建立到目标主机 {target_host}:{} 的转发隧道超时 / ProxyJump tunnel to target timed out",
                self.port
            )
        })?
        .map_err(|e| {
            format!(
                "通过跳板机打开到目标主机 {target_host}:{} 的 direct-tcpip 隧道失败: {e}",
                self.port
            )
        })?;
        jump_handles.push(current);

        let mut target_handle = self
            .connect_stream_ssh(
                cfg,
                target_channel.into_stream(),
                &self.host,
                self.port,
                true,
                "SFTP 目标服务器",
            )
            .await?;
        self.authenticate_handle(&mut target_handle, &self.username, "SFTP")
            .await?;
        Ok((target_handle, jump_handles))
    }

    async fn open_sftp_session(&self) -> Result<SftpSession, String> {
        let cfg = Arc::new(client::Config {
            inactivity_timeout: Some(Duration::from_secs(30)),
            ..Default::default()
        });
        let (handle, jump_handles) = self.establish_target_handle(cfg).await?;

        let channel = handle
            .channel_open_session()
            .await
            .map_err(|e| format!("打开 SSH 会话通道失败: {e}"))?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(|e| format!("启动 SFTP 子系统失败: {e}"))?;

        let mut session = SftpSession {
            _handle: handle,
            _jump_handles: jump_handles,
            stream: channel.into_stream(),
            next_id: 1,
        };
        session.init().await?;
        Ok(session)
    }

    fn remote_abs_path(&self, rel: &str) -> String {
        let joined = join_remote_paths(&self.base_path, rel);
        if joined.is_empty() {
            ".".into()
        } else if self.base_path.is_empty() && !rel.starts_with('/') {
            joined
        } else {
            format!("/{joined}")
        }
    }
}

struct SftpSession {
    _handle: client::Handle<TofuHostKeyHandler>,
    _jump_handles: Vec<client::Handle<TofuHostKeyHandler>>,
    stream: russh::ChannelStream<client::Msg>,
    next_id: u32,
}

impl SftpSession {
    fn alloc_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        id
    }

    async fn send_packet(&mut self, ptype: u8, payload: &[u8]) -> Result<(), String> {
        let packet = encode_sftp_packet(ptype, payload);
        self.stream
            .write_all(&packet)
            .await
            .map_err(|e| format!("SFTP 写入数据包失败: {e}"))?;
        self.stream
            .flush()
            .await
            .map_err(|e| format!("SFTP 刷新流失败: {e}"))
    }

    async fn recv_packet(&mut self) -> Result<(u8, Vec<u8>), String> {
        let mut len_buf = [0u8; 4];
        self.stream
            .read_exact(&mut len_buf)
            .await
            .map_err(|e| format!("SFTP 读取包头失败: {e}"))?;
        let len = u32::from_be_bytes(len_buf) as usize;
        if len == 0 || len > 16 * 1024 * 1024 {
            return Err(format!("SFTP 数据包长度异常: {len}"));
        }
        let mut body = vec![0u8; len];
        self.stream
            .read_exact(&mut body)
            .await
            .map_err(|e| format!("SFTP 读取包体失败: {e}"))?;
        let ptype = body[0];
        Ok((ptype, body[1..].to_vec()))
    }

    async fn init(&mut self) -> Result<(), String> {
        self.send_packet(SSH_FXP_INIT, &3u32.to_be_bytes()).await?;
        let (ptype, _) = self.recv_packet().await?;
        if ptype != SSH_FXP_VERSION {
            return Err(format!("SFTP 握手失败，意外响应类型 {ptype}"));
        }
        Ok(())
    }

    async fn opendir(&mut self, path: &str) -> Result<Vec<u8>, String> {
        let id = self.alloc_id();
        let mut buf = Vec::new();
        buf.extend_from_slice(&id.to_be_bytes());
        put_ssh_str(&mut buf, path.as_bytes());
        self.send_packet(SSH_FXP_OPENDIR, &buf).await?;
        let (ptype, payload) = self.recv_packet().await?;
        parse_handle_or_error(ptype, &payload)
    }

    async fn readdir(&mut self, handle: &[u8]) -> Result<Option<Vec<(String, bool, u64, i64)>>, String> {
        let id = self.alloc_id();
        let mut buf = Vec::new();
        buf.extend_from_slice(&id.to_be_bytes());
        put_ssh_str(&mut buf, handle);
        self.send_packet(SSH_FXP_READDIR, &buf).await?;
        let (ptype, payload) = self.recv_packet().await?;
        if ptype == SSH_FXP_STATUS {
            let (code, msg) = parse_status(&payload)?;
            if code == SSH_FX_EOF {
                return Ok(None);
            }
            return Err(format!("SFTP READDIR 错误 ({code}): {msg}"));
        }
        if ptype != SSH_FXP_NAME {
            return Err(format!("SFTP READDIR 意外响应类型 {ptype}"));
        }
        Ok(Some(parse_name_entries(&payload)?))
    }

    async fn close_handle(&mut self, handle: &[u8]) {
        let id = self.alloc_id();
        let mut buf = Vec::new();
        buf.extend_from_slice(&id.to_be_bytes());
        put_ssh_str(&mut buf, handle);
        if self.send_packet(SSH_FXP_CLOSE, &buf).await.is_ok() {
            let _ = self.recv_packet().await;
        }
    }

    async fn list_dir(&mut self, path: &str) -> Result<Vec<(String, bool, u64, i64)>, String> {
        let handle = self.opendir(path).await?;
        let mut all = Vec::new();
        while let Some(batch) = self.readdir(&handle).await? {
            for (name, is_dir, size, mtime) in batch {
                if crate::types::is_safe_remote_child_name(&name) {
                    all.push((name, is_dir, size, mtime));
                    if all.len() >= MAX_REMOTE_ENTRIES {
                        break;
                    }
                }
            }
            if all.len() >= MAX_REMOTE_ENTRIES {
                break;
            }
        }
        self.close_handle(&handle).await;
        Ok(all)
    }

    async fn fstat_size(&mut self, handle: &[u8]) -> Result<Option<u64>, String> {
        let id = self.alloc_id();
        let mut buf = Vec::with_capacity(8 + handle.len());
        buf.extend_from_slice(&id.to_be_bytes());
        put_ssh_str(&mut buf, handle);
        self.send_packet(SSH_FXP_FSTAT, &buf).await?;
        let (ptype, payload) = self.recv_packet().await?;
        if ptype != SSH_FXP_ATTRS {
            return Ok(None);
        }
        parse_attrs_size(&payload)
    }

    async fn read_file_range(
        &mut self,
        path: &str,
        start_offset: u64,
        max_len: usize,
    ) -> Result<RemoteRangeChunk, String> {
        let capped_len = max_len.min(MAX_REMOTE_RANGE_BYTES);
        let id = self.alloc_id();
        let mut open_buf = Vec::new();
        open_buf.extend_from_slice(&id.to_be_bytes());
        put_ssh_str(&mut open_buf, path.as_bytes());
        open_buf.extend_from_slice(&SSH_FXF_READ.to_be_bytes());
        open_buf.extend_from_slice(&0u32.to_be_bytes()); // empty attrs
        self.send_packet(SSH_FXP_OPEN, &open_buf).await?;
        let (ptype, payload) = self.recv_packet().await?;
        let handle = parse_handle_or_error(ptype, &payload)?;

        let total_size = self.fstat_size(&handle).await.unwrap_or(None);
        if capped_len == 0 {
            self.close_handle(&handle).await;
            return Ok(RemoteRangeChunk {
                bytes: Vec::new(),
                total_size,
                eof: total_size.is_some_and(|total| start_offset >= total),
            });
        }
        if let Some(total) = total_size {
            if start_offset >= total {
                self.close_handle(&handle).await;
                return Ok(RemoteRangeChunk {
                    bytes: Vec::new(),
                    total_size: Some(total),
                    eof: true,
                });
            }
        }

        let target_bytes = match total_size {
            Some(total) => (capped_len as u64).min(total.saturating_sub(start_offset)) as usize,
            None => capped_len,
        };
        let mut out = Vec::with_capacity(target_bytes.min(64 * 1024));
        let mut offset = start_offset;
        const CHUNK_LEN: usize = 64 * 1024;
        const PIPELINE: usize = 8;
        let mut hit_eof = false;

        while out.len() < target_bytes && !hit_eof {
            let remaining = target_bytes.saturating_sub(out.len());
            let mut batch: Vec<(u32, u64, u32)> = Vec::with_capacity(PIPELINE);
            let mut planned = 0usize;
            for _ in 0..PIPELINE {
                let left = remaining.saturating_sub(planned);
                if left == 0 {
                    break;
                }
                let req_len = left.min(CHUNK_LEN) as u32;
                let req_off = offset.saturating_add(planned as u64);
                let rid = self.alloc_id();
                let mut rbuf = Vec::with_capacity(handle.len() + 20);
                rbuf.extend_from_slice(&rid.to_be_bytes());
                put_ssh_str(&mut rbuf, &handle);
                rbuf.extend_from_slice(&req_off.to_be_bytes());
                rbuf.extend_from_slice(&req_len.to_be_bytes());
                if let Err(err) = self.send_packet(SSH_FXP_READ, &rbuf).await {
                    self.close_handle(&handle).await;
                    return Err(err);
                }
                batch.push((rid, req_off, req_len));
                planned += req_len as usize;
            }
            if batch.is_empty() {
                break;
            }

            let mut received: std::collections::BTreeMap<u64, Option<Vec<u8>>> =
                std::collections::BTreeMap::new();
            let mut first_err: Option<String> = None;
            for _ in 0..batch.len() {
                let (rt, rp) = match self.recv_packet().await {
                    Ok(pkt) => pkt,
                    Err(err) => {
                        self.close_handle(&handle).await;
                        return Err(err);
                    }
                };
                if rp.len() < 4 {
                    first_err.get_or_insert_with(|| "SFTP 响应包过短".into());
                    continue;
                }
                let resp_id = u32::from_be_bytes([rp[0], rp[1], rp[2], rp[3]]);
                let Some(req_off) = batch
                    .iter()
                    .find(|(id, _, _)| *id == resp_id)
                    .map(|(_, o, _)| *o)
                else {
                    first_err.get_or_insert_with(|| {
                        format!("SFTP 响应序号不匹配 (resp_id={resp_id})")
                    });
                    continue;
                };
                if rt == SSH_FXP_STATUS {
                    match parse_status(&rp) {
                        Ok((code, _)) if code == SSH_FX_EOF => {
                            received.insert(req_off, None);
                        }
                        Ok((code, msg)) => {
                            first_err
                                .get_or_insert_with(|| format!("SFTP 分段读取失败 ({code}): {msg}"));
                        }
                        Err(e) => {
                            first_err.get_or_insert(e);
                        }
                    }
                } else if rt == SSH_FXP_DATA {
                    let mut cur = 4usize;
                    match read_ssh_bytes(&rp, &mut cur) {
                        Ok(data) => {
                            received.insert(req_off, Some(data.to_vec()));
                        }
                        Err(e) => {
                            first_err.get_or_insert(e);
                        }
                    }
                } else {
                    first_err.get_or_insert_with(|| format!("SFTP 分段读取意外响应类型 {rt}"));
                }
            }
            if let Some(err) = first_err {
                self.close_handle(&handle).await;
                return Err(err);
            }

            for (_, req_off, req_len) in &batch {
                match received.remove(req_off) {
                    Some(Some(data)) if !data.is_empty() => {
                        if *req_off != offset {
                            break;
                        }
                        let take_n = data.len().min(target_bytes.saturating_sub(out.len()));
                        out.extend_from_slice(&data[..take_n]);
                        offset = offset.saturating_add(take_n as u64);
                        if out.len() >= target_bytes || (data.len() as u32) < *req_len {
                            break;
                        }
                    }
                    _ => {
                        hit_eof = true;
                        break;
                    }
                }
            }
        }

        self.close_handle(&handle).await;
        let eof = hit_eof
            || total_size.is_some_and(|total| start_offset.saturating_add(out.len() as u64) >= total);
        Ok(RemoteRangeChunk {
            bytes: out,
            total_size,
            eof,
        })
    }

    async fn read_file(&mut self, path: &str) -> Result<Vec<u8>, String> {
        self.read_file_from(path, 0).await
    }

    async fn read_file_from(&mut self, path: &str, start_offset: u64) -> Result<Vec<u8>, String> {
        let id = self.alloc_id();
        let mut open_buf = Vec::new();
        open_buf.extend_from_slice(&id.to_be_bytes());
        put_ssh_str(&mut open_buf, path.as_bytes());
        open_buf.extend_from_slice(&SSH_FXF_READ.to_be_bytes());
        open_buf.extend_from_slice(&0u32.to_be_bytes()); // empty attrs
        self.send_packet(SSH_FXP_OPEN, &open_buf).await?;
        let (ptype, payload) = self.recv_packet().await?;
        let handle = parse_handle_or_error(ptype, &payload)?;

        let mut out = Vec::new();
        let mut offset: u64 = start_offset;
        let max_end = start_offset.saturating_add(MAX_REMOTE_FILE_BYTES);
        // 64 KB SFTP read chunks with 8-way pipelining cuts high-RTT transfer time by ~8-16x
        const CHUNK_LEN: u32 = 64 * 1024;
        const PIPELINE: usize = 8;

        let mut eof_reached = false;
        while !eof_reached {
            let mut batch_ids: Vec<(u32, u64)> = Vec::with_capacity(PIPELINE);
            for k in 0..PIPELINE {
                let req_off = offset.saturating_add((k as u64) * (CHUNK_LEN as u64));
                if req_off > max_end {
                    break;
                }
                let rid = self.alloc_id();
                let mut rbuf = Vec::with_capacity(handle.len() + 20);
                rbuf.extend_from_slice(&rid.to_be_bytes());
                put_ssh_str(&mut rbuf, &handle);
                rbuf.extend_from_slice(&req_off.to_be_bytes());
                rbuf.extend_from_slice(&CHUNK_LEN.to_be_bytes());
                self.send_packet(SSH_FXP_READ, &rbuf).await?;
                batch_ids.push((rid, req_off));
            }
            if batch_ids.is_empty() {
                self.close_handle(&handle).await;
                return Err("SFTP 文件体积超过 64 MB 限制 / SFTP file exceeds 64 MB limit".into());
            }

            let mut received: std::collections::BTreeMap<u64, Option<Vec<u8>>> =
                std::collections::BTreeMap::new();
            let mut first_err: Option<String> = None;
            for _ in 0..batch_ids.len() {
                let (rt, rp) = self.recv_packet().await?;
                if rp.len() < 4 {
                    first_err.get_or_insert_with(|| "SFTP 响应包过短".into());
                    continue;
                }
                let resp_id = u32::from_be_bytes([rp[0], rp[1], rp[2], rp[3]]);
                let Some(req_off) = batch_ids
                    .iter()
                    .find(|(id, _)| *id == resp_id)
                    .map(|(_, o)| *o)
                else {
                    first_err.get_or_insert_with(|| {
                        format!("SFTP 响应序号不匹配 (resp_id={resp_id})")
                    });
                    continue;
                };
                if rt == SSH_FXP_STATUS {
                    match parse_status(&rp) {
                        Ok((code, _)) if code == SSH_FX_EOF => {
                            received.insert(req_off, None);
                        }
                        Ok((code, msg)) => {
                            first_err.get_or_insert_with(|| format!("SFTP 读取失败 ({code}): {msg}"));
                        }
                        Err(e) => {
                            first_err.get_or_insert(e);
                        }
                    }
                } else if rt == SSH_FXP_DATA {
                    let mut cur = 4usize;
                    match read_ssh_bytes(&rp, &mut cur) {
                        Ok(data) => {
                            received.insert(req_off, Some(data.to_vec()));
                        }
                        Err(e) => {
                            first_err.get_or_insert(e);
                        }
                    }
                } else {
                    first_err.get_or_insert_with(|| format!("SFTP 读取意外响应类型 {rt}"));
                }
            }
            if let Some(err) = first_err {
                self.close_handle(&handle).await;
                return Err(err);
            }

            // Reassemble strictly in ascending offset order; if server returned a short chunk,
            // resume cleanly from the exact end of the contiguous data we received.
            for (_, req_off) in &batch_ids {
                match received.remove(req_off) {
                    Some(Some(data)) if !data.is_empty() => {
                        if *req_off != offset {
                            // Earlier chunk was short; restart pipeline from exact `offset`
                            break;
                        }
                        out.extend_from_slice(&data);
                        offset += data.len() as u64;
                        if out.len() as u64 > MAX_REMOTE_FILE_BYTES {
                            self.close_handle(&handle).await;
                            return Err(
                                "SFTP 文件体积超过 64 MB 限制 / SFTP file exceeds 64 MB limit"
                                    .into(),
                            );
                        }
                        if (data.len() as u32) < CHUNK_LEN {
                            // Short read — next iteration will resume at exact `offset` (or hit EOF)
                            break;
                        }
                    }
                    _ => {
                        eof_reached = true;
                        break;
                    }
                }
            }
        }
        self.close_handle(&handle).await;
        Ok(out)
    }

    async fn write_file(&mut self, path: &str, data: &[u8]) -> Result<(), String> {
        self.write_file_at(path, 0, data).await
    }

    async fn write_file_at(
        &mut self,
        path: &str,
        start_offset: u64,
        data: &[u8],
    ) -> Result<(), String> {
        let id = self.alloc_id();
        let mut open_buf = Vec::new();
        open_buf.extend_from_slice(&id.to_be_bytes());
        put_ssh_str(&mut open_buf, path.as_bytes());
        let flags = if start_offset == 0 {
            SSH_FXF_WRITE | SSH_FXF_CREAT | SSH_FXF_TRUNC
        } else {
            // Preserve bytes [0..start_offset] when resuming a partial SFTP upload
            SSH_FXF_WRITE | SSH_FXF_CREAT
        };
        open_buf.extend_from_slice(&flags.to_be_bytes());
        open_buf.extend_from_slice(&0u32.to_be_bytes()); // empty attrs
        self.send_packet(SSH_FXP_OPEN, &open_buf).await?;
        let (ptype, payload) = self.recv_packet().await?;
        let handle = parse_handle_or_error(ptype, &payload)?;

        // 64 KB chunks with 8-way pipelined SSH_FXP_WRITE (cuts high-RTT upload time by ~8-16x)
        const WRITE_CHUNK: usize = 64 * 1024;
        const WRITE_PIPELINE: usize = 8;
        let mut offset: u64 = start_offset;
        let chunks: Vec<&[u8]> = data.chunks(WRITE_CHUNK).collect();
        for batch in chunks.chunks(WRITE_PIPELINE) {
            let mut pending_ids: Vec<u32> = Vec::with_capacity(batch.len());
            for chunk in batch {
                let wid = self.alloc_id();
                let mut wbuf = Vec::with_capacity(handle.len() + chunk.len() + 24);
                wbuf.extend_from_slice(&wid.to_be_bytes());
                put_ssh_str(&mut wbuf, &handle);
                wbuf.extend_from_slice(&offset.to_be_bytes());
                put_ssh_str(&mut wbuf, chunk);
                self.send_packet(SSH_FXP_WRITE, &wbuf).await?;
                pending_ids.push(wid);
                offset += chunk.len() as u64;
            }
            let mut first_err: Option<String> = None;
            for _ in 0..pending_ids.len() {
                let (wt, wp) = self.recv_packet().await?;
                if wt != SSH_FXP_STATUS {
                    first_err.get_or_insert_with(|| format!("SFTP 写入意外响应类型 {wt}"));
                    continue;
                }
                if wp.len() >= 4 {
                    let rid = u32::from_be_bytes([wp[0], wp[1], wp[2], wp[3]]);
                    if !pending_ids.contains(&rid) {
                        first_err.get_or_insert_with(|| {
                            format!("SFTP 写入响应序号不匹配 (resp_id={rid})")
                        });
                        continue;
                    }
                }
                match parse_status(&wp) {
                    Ok((code, _)) if code == SSH_FX_OK => {}
                    Ok((code, msg)) => {
                        first_err.get_or_insert_with(|| format!("SFTP 写入失败 ({code}): {msg}"));
                    }
                    Err(e) => {
                        first_err.get_or_insert(e);
                    }
                }
            }
            if let Some(err) = first_err {
                self.close_handle(&handle).await;
                return Err(err);
            }
        }
        self.close_handle(&handle).await;
        Ok(())
    }

    async fn mkdir(&mut self, path: &str) -> Result<(), String> {
        let id = self.alloc_id();
        let mut buf = Vec::new();
        buf.extend_from_slice(&id.to_be_bytes());
        put_ssh_str(&mut buf, path.as_bytes());
        buf.extend_from_slice(&0u32.to_be_bytes()); // empty attrs
        self.send_packet(SSH_FXP_MKDIR, &buf).await?;
        let (_, payload) = self.recv_packet().await?;
        let (code, msg) = parse_status(&payload)?;
        if code == SSH_FX_OK {
            Ok(())
        } else {
            Err(format!("SFTP MKDIR 失败 ({code}): {msg}"))
        }
    }

    async fn remove(&mut self, path: &str, is_dir: bool) -> Result<(), String> {
        let id = self.alloc_id();
        let mut buf = Vec::new();
        buf.extend_from_slice(&id.to_be_bytes());
        put_ssh_str(&mut buf, path.as_bytes());
        self.send_packet(if is_dir { SSH_FXP_RMDIR } else { SSH_FXP_REMOVE }, &buf)
            .await?;
        let (_, payload) = self.recv_packet().await?;
        let (code, msg) = parse_status(&payload)?;
        if code == SSH_FX_OK {
            Ok(())
        } else {
            Err(format!("SFTP 删除失败 ({code}): {msg}"))
        }
    }

    async fn rename(&mut self, old_path: &str, new_path: &str) -> Result<(), String> {
        let id = self.alloc_id();
        let mut buf = Vec::new();
        buf.extend_from_slice(&id.to_be_bytes());
        put_ssh_str(&mut buf, old_path.as_bytes());
        put_ssh_str(&mut buf, new_path.as_bytes());
        self.send_packet(SSH_FXP_RENAME, &buf).await?;
        let (_, payload) = self.recv_packet().await?;
        let (code, msg) = parse_status(&payload)?;
        if code == SSH_FX_OK {
            Ok(())
        } else {
            Err(format!("SFTP 重命名失败 ({code}): {msg}"))
        }
    }

    async fn set_mtime(&mut self, path: &str, unix_secs: i64) -> Result<(), String> {
        let id = self.alloc_id();
        let ts = u32::try_from(unix_secs.max(0)).unwrap_or(u32::MAX);
        let mut buf = Vec::new();
        buf.extend_from_slice(&id.to_be_bytes());
        put_ssh_str(&mut buf, path.as_bytes());
        buf.extend_from_slice(&SSH_FILEXFER_ATTR_ACMODTIME.to_be_bytes());
        buf.extend_from_slice(&ts.to_be_bytes()); // atime
        buf.extend_from_slice(&ts.to_be_bytes()); // mtime
        self.send_packet(SSH_FXP_SETSTAT, &buf).await?;
        let (_, payload) = self.recv_packet().await?;
        let (code, msg) = parse_status(&payload)?;
        if code == SSH_FX_OK {
            Ok(())
        } else {
            Err(format!("SFTP SETSTAT 修改时间失败 ({code}): {msg}"))
        }
    }
}

impl RemoteBackend for SftpClient {
    fn test_connection(&self, sub_path: &str) -> Result<RemoteTestResult, String> {
        self.run_async(async {
            let mut sftp = self.open_sftp_session().await?;
            let target = self.remote_abs_path(sub_path);
            let entries = sftp.list_dir(&target).await?;
            Ok(RemoteTestResult {
                ok: true,
                protocol: RemoteProtocol::Sftp,
                summary: format!("SFTP 连接成功（当前目录 {} 项）", entries.len()),
                sample_entries: entries.len(),
            })
        })
    }

    fn list_recursive(
        &self,
        sub_path: &str,
        max_depth: Option<usize>,
    ) -> Result<Vec<RemoteEntry>, String> {
        self.run_async(async {
            let mut sftp = self.open_sftp_session().await?;
            let root_sub = normalize_remote_rel_path(sub_path);
            let eff_max_depth = max_depth
                .map(|m| m.min(crate::types::DEFAULT_MAX_REMOTE_DEPTH))
                .unwrap_or(crate::types::DEFAULT_MAX_REMOTE_DEPTH);
            let mut results = Vec::new();
            let mut queue: VecDeque<(String, usize)> = VecDeque::new();
            let mut visited_dirs: std::collections::HashSet<String> =
                std::collections::HashSet::new();
            visited_dirs.insert(String::new());
            queue.push_back((String::new(), 0));

            while let Some((rel_dir, depth)) = queue.pop_front() {
                if depth > eff_max_depth {
                    continue;
                }
                let combined_rel = join_remote_paths(&root_sub, &rel_dir);
                let query_path = self.remote_abs_path(&combined_rel);
                let children = sftp.list_dir(&query_path).await?;
                for (name, is_dir, size, modified_ms) in children {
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
                    if is_dir && depth < eff_max_depth && visited_dirs.insert(child_rel.clone()) {
                        queue.push_back((child_rel, depth + 1));
                    }
                }
                if results.len() >= MAX_REMOTE_ENTRIES {
                    break;
                }
            }
            Ok(results)
        })
    }

    fn read_bytes(&self, full_rel_path: &str) -> Result<Vec<u8>, String> {
        self.run_async(async {
            let mut sftp = self.open_sftp_session().await?;
            let path = self.remote_abs_path(full_rel_path);
            sftp.read_file(&path).await
        })
    }

    fn read_range(
        &self,
        rel_path: &str,
        offset: u64,
        max_len: usize,
    ) -> Result<RemoteRangeChunk, String> {
        self.run_async(async {
            let mut sftp = self.open_sftp_session().await?;
            let path = self.remote_abs_path(rel_path);
            sftp.read_file_range(&path, offset, max_len).await
        })
    }

    fn open_reader(&self) -> Result<Box<dyn crate::types::RemoteReader + '_>, String> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| format!("初始化 SFTP 运行时失败: {e} / Failed to start SFTP runtime: {e}"))?;
        let sftp = rt.block_on(self.open_sftp_session())?;
        Ok(Box::new(SftpBatchReader {
            client: self,
            rt,
            sftp: Some(sftp),
        }))
    }

    fn write_bytes(&self, full_rel_path: &str, data: &[u8]) -> Result<(), String> {
        self.run_async(async {
            let mut sftp = self.open_sftp_session().await?;
            let clean = normalize_remote_rel_path(full_rel_path);
            if let Some((parent, _)) = clean.rsplit_once('/') {
                let mut acc = String::new();
                for seg in parent.split('/') {
                    acc = if acc.is_empty() {
                        seg.to_string()
                    } else {
                        format!("{acc}/{seg}")
                    };
                    let _ = sftp.mkdir(&self.remote_abs_path(&acc)).await;
                }
            }
            let path = self.remote_abs_path(&clean);
            sftp.write_file(&path, data).await
        })
    }

    fn create_dir(&self, full_rel_path: &str) -> Result<(), String> {
        self.run_async(async {
            let mut sftp = self.open_sftp_session().await?;
            let path = self.remote_abs_path(full_rel_path);
            sftp.mkdir(&path).await
        })
    }

    fn delete_path(&self, full_rel_path: &str, is_dir: bool) -> Result<(), String> {
        self.run_async(async {
            let mut sftp = self.open_sftp_session().await?;
            let path = self.remote_abs_path(full_rel_path);
            sftp.remove(&path, is_dir).await
        })
    }

    fn read_bytes_from(&self, full_rel_path: &str, offset: u64) -> Result<Vec<u8>, String> {
        self.run_async(async {
            let mut sftp = self.open_sftp_session().await?;
            let path = self.remote_abs_path(full_rel_path);
            sftp.read_file_from(&path, offset).await
        })
    }

    fn write_bytes_at(
        &self,
        full_rel_path: &str,
        offset: u64,
        data: &[u8],
    ) -> Result<bool, String> {
        self.run_async(async {
            let mut sftp = self.open_sftp_session().await?;
            let clean = normalize_remote_rel_path(full_rel_path);
            if let Some((parent, _)) = clean.rsplit_once('/') {
                let mut acc = String::new();
                for seg in parent.split('/') {
                    acc = if acc.is_empty() {
                        seg.to_string()
                    } else {
                        format!("{acc}/{seg}")
                    };
                    let _ = sftp.mkdir(&self.remote_abs_path(&acc)).await;
                }
            }
            let path = self.remote_abs_path(&clean);
            sftp.write_file_at(&path, offset, data).await?;
            Ok(true)
        })
    }

    fn supports_byte_resume(&self) -> bool {
        true
    }

    fn rename_entry(&self, old_path: &str, new_path: &str) -> Result<(), String> {
        reject_control_chars(old_path, "SFTP old_path")?;
        reject_control_chars(new_path, "SFTP new_path")?;
        let old_clean = normalize_remote_rel_path(old_path);
        let new_clean = normalize_remote_rel_path(new_path);
        if old_clean.is_empty() || new_clean.is_empty() {
            return Err("SFTP 重命名路径不能为空 / SFTP rename paths cannot be empty".into());
        }
        if old_clean == new_clean {
            return Ok(());
        }
        self.run_async(async {
            let mut sftp = self.open_sftp_session().await?;
            if let Some((parent, _)) = new_clean.rsplit_once('/') {
                let mut acc = String::new();
                for seg in parent.split('/') {
                    acc = if acc.is_empty() {
                        seg.to_string()
                    } else {
                        format!("{acc}/{seg}")
                    };
                    let _ = sftp.mkdir(&self.remote_abs_path(&acc)).await;
                }
            }
            let src = self.remote_abs_path(&old_clean);
            let dst = self.remote_abs_path(&new_clean);
            sftp.rename(&src, &dst).await
        })
    }

    fn set_mtime(&self, path: &str, unix_secs: i64) -> Result<(), String> {
        reject_control_chars(path, "SFTP path")?;
        let clean = normalize_remote_rel_path(path);
        if clean.is_empty() {
            return Ok(());
        }
        self.run_async(async {
            let mut sftp = self.open_sftp_session().await?;
            let abs = self.remote_abs_path(&clean);
            sftp.set_mtime(&abs, unix_secs).await
        })
    }
}

struct SftpBatchReader<'a> {
    client: &'a SftpClient,
    rt: tokio::runtime::Runtime,
    sftp: Option<SftpSession>,
}

impl crate::types::RemoteReader for SftpBatchReader<'_> {
    fn read_bytes(&mut self, full_rel_path: &str) -> Result<Vec<u8>, String> {
        let abs = self.client.remote_abs_path(full_rel_path);
        if let Some(ref mut sftp) = self.sftp {
            if let Ok(bytes) = self.rt.block_on(sftp.read_file(&abs)) {
                return Ok(bytes);
            }
        }
        // Reconnect once if the server closed the idle channel, then propagate exact error.
        let mut sftp = self.rt.block_on(self.client.open_sftp_session())?;
        let res = self.rt.block_on(sftp.read_file(&abs));
        if res.is_ok() {
            self.sftp = Some(sftp);
        } else {
            self.sftp = None;
        }
        res
    }
}

// ---------------------------------------------------------------------------
// SFTP v3 binary wire encoding / decoding helpers
// ---------------------------------------------------------------------------

pub(crate) fn encode_sftp_packet(ptype: u8, payload: &[u8]) -> Vec<u8> {
    let len = (1 + payload.len()) as u32;
    let mut out = Vec::with_capacity(4 + len as usize);
    out.extend_from_slice(&len.to_be_bytes());
    out.push(ptype);
    out.extend_from_slice(payload);
    out
}

pub(crate) fn put_ssh_str(buf: &mut Vec<u8>, bytes: &[u8]) {
    buf.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    buf.extend_from_slice(bytes);
}

fn read_u32(data: &[u8], cur: &mut usize) -> Result<u32, String> {
    if *cur + 4 > data.len() {
        return Err("SFTP 响应截断 (u32)".into());
    }
    let val = u32::from_be_bytes([data[*cur], data[*cur + 1], data[*cur + 2], data[*cur + 3]]);
    *cur += 4;
    Ok(val)
}

fn read_u64(data: &[u8], cur: &mut usize) -> Result<u64, String> {
    if *cur + 8 > data.len() {
        return Err("SFTP 响应截断 (u64)".into());
    }
    let mut b = [0u8; 8];
    b.copy_from_slice(&data[*cur..*cur + 8]);
    *cur += 8;
    Ok(u64::from_be_bytes(b))
}

fn read_ssh_bytes<'a>(data: &'a [u8], cur: &mut usize) -> Result<&'a [u8], String> {
    let len = read_u32(data, cur)? as usize;
    if *cur + len > data.len() {
        return Err("SFTP 响应截断 (bytes)".into());
    }
    let slice = &data[*cur..*cur + len];
    *cur += len;
    Ok(slice)
}

fn parse_status(payload: &[u8]) -> Result<(u32, String), String> {
    let mut cur = 4usize; // skip req_id
    let code = read_u32(payload, &mut cur)?;
    let msg = if cur + 4 <= payload.len() {
        String::from_utf8_lossy(read_ssh_bytes(payload, &mut cur)?).into_owned()
    } else {
        String::new()
    };
    Ok((code, msg))
}

fn parse_handle_or_error(ptype: u8, payload: &[u8]) -> Result<Vec<u8>, String> {
    if ptype == SSH_FXP_STATUS {
        let (code, msg) = parse_status(payload)?;
        return Err(format!("SFTP 操作失败 ({code}): {msg}"));
    }
    if ptype != SSH_FXP_HANDLE {
        return Err(format!("SFTP 期望 HANDLE，实际收到类型 {ptype}"));
    }
    let mut cur = 4usize; // skip req_id
    Ok(read_ssh_bytes(payload, &mut cur)?.to_vec())
}

pub(crate) fn parse_attrs_size(payload: &[u8]) -> Result<Option<u64>, String> {
    let mut cur = 4usize; // skip req_id
    let flags = read_u32(payload, &mut cur)?;
    if (flags & SSH_FILEXFER_ATTR_SIZE) != 0 {
        Ok(Some(read_u64(payload, &mut cur)?))
    } else {
        Ok(None)
    }
}

pub(crate) fn parse_name_entries(payload: &[u8]) -> Result<Vec<(String, bool, u64, i64)>, String> {
    let mut cur = 4usize; // skip req_id
    let count = read_u32(payload, &mut cur)? as usize;
    let mut out = Vec::with_capacity(count.min(1024));
    for _ in 0..count {
        let fname = String::from_utf8_lossy(read_ssh_bytes(payload, &mut cur)?).into_owned();
        let longname = String::from_utf8_lossy(read_ssh_bytes(payload, &mut cur)?).into_owned();
        let flags = read_u32(payload, &mut cur)?;
        let mut size = 0u64;
        let mut is_dir = longname.starts_with('d');
        let mut mtime_ms = 0i64;
        if (flags & SSH_FILEXFER_ATTR_SIZE) != 0 {
            size = read_u64(payload, &mut cur)?;
        }
        if (flags & SSH_FILEXFER_ATTR_UIDGID) != 0 {
            let _uid = read_u32(payload, &mut cur)?;
            let _gid = read_u32(payload, &mut cur)?;
        }
        if (flags & SSH_FILEXFER_ATTR_PERMISSIONS) != 0 {
            let perm = read_u32(payload, &mut cur)?;
            is_dir = (perm & S_IFMT) == S_IFDIR;
        }
        if (flags & SSH_FILEXFER_ATTR_ACMODTIME) != 0 {
            let _atime = read_u32(payload, &mut cur)?;
            let mtime = read_u32(payload, &mut cur)?;
            mtime_ms = i64::from(mtime) * 1000;
        }
        if (flags & SSH_FILEXFER_ATTR_EXTENDED) != 0 {
            let ext_count = read_u32(payload, &mut cur)?;
            for _ in 0..ext_count {
                let _k = read_ssh_bytes(payload, &mut cur)?;
                let _v = read_ssh_bytes(payload, &mut cur)?;
            }
        }
        out.push((fname, is_dir, size, mtime_ms));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Pure-Rust SSH Known Hosts, ~/.ssh/config & Agent Socket Helpers
// ---------------------------------------------------------------------------

const MAX_SSH_CONFIG_BYTES: u64 = 4 * 1024 * 1024;

/// A parsed OpenSSH host key record imported from `~/.ssh/known_hosts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownHostEntry {
    pub host_pattern: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    pub key_type: String,
    pub fingerprint_sha256: String,
    pub is_hashed: bool,
}

/// Connection hints resolved for a target host from `~/.ssh/config`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshConfigHint {
    pub host_alias: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hostname: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_jump: Option<String>,
}

fn ssh_home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn read_bounded_utf8(path: &std::path::Path, max_bytes: u64) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut buf = Vec::new();
    file.take(max_bytes).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn parse_host_and_port(token: &str) -> (String, Option<u16>, bool) {
    if token.starts_with("|1|") {
        return (token.to_string(), None, true);
    }
    if let Some(rest) = token.strip_prefix('[') {
        if let Some((host, after)) = rest.split_once(']') {
            let port = after.strip_prefix(':').and_then(|p| p.parse::<u16>().ok());
            return (host.to_string(), port, false);
        }
    }
    (token.to_string(), None, false)
}

/// Parses OpenSSH `known_hosts` text content into structured host key fingerprints (`SHA256:...`).
pub fn parse_known_hosts_str(content: &str) -> Vec<KnownHostEntry> {
    let mut entries = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(first) = parts.next() else {
            continue;
        };
        let hosts_field = if first == "@revoked" {
            continue;
        } else if first == "@cert-authority" {
            let Some(next) = parts.next() else {
                continue;
            };
            next
        } else {
            first
        };
        let (Some(key_type), Some(key_b64)) = (parts.next(), parts.next()) else {
            continue;
        };
        let Ok(key_bytes) = STANDARD.decode(key_b64) else {
            continue;
        };
        if key_bytes.is_empty() {
            continue;
        }
        let digest = Sha256::digest(&key_bytes);
        let fp = format!("SHA256:{}", STANDARD_NO_PAD.encode(digest));

        for raw_host in hosts_field.split(',') {
            let raw_host = raw_host.trim();
            if raw_host.is_empty() {
                continue;
            }
            let (host_pattern, port, is_hashed) = parse_host_and_port(raw_host);
            if host_pattern.is_empty() {
                continue;
            }
            entries.push(KnownHostEntry {
                host_pattern,
                port,
                key_type: key_type.to_string(),
                fingerprint_sha256: fp.clone(),
                is_hashed,
            });
        }
    }
    entries
}

/// Reads and parses `~/.ssh/known_hosts` safely (returns empty vec if absent or unreadable).
pub fn import_system_known_hosts() -> Vec<KnownHostEntry> {
    let Some(home) = ssh_home_dir() else {
        return Vec::new();
    };
    let path = home.join(".ssh").join("known_hosts");
    let Some(content) = read_bounded_utf8(&path, MAX_SSH_CONFIG_BYTES) else {
        return Vec::new();
    };
    parse_known_hosts_str(&content)
}

fn ssh_wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (None::<usize>, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_p = Some(pi);
            star_t = ti;
            pi += 1;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn ssh_host_block_matches(patterns_str: &str, host: &str) -> bool {
    let mut matched_positive = false;
    for tok in patterns_str.split_whitespace() {
        let clean = tok.trim_matches('"');
        if clean.is_empty() {
            continue;
        }
        if let Some(neg) = clean.strip_prefix('!') {
            if ssh_wildcard_match(neg, host) {
                return false;
            }
        } else if ssh_wildcard_match(clean, host) {
            matched_positive = true;
        }
    }
    matched_positive
}

fn strip_ssh_inline_comment(line: &str) -> &str {
    let mut in_quotes = false;
    for (idx, ch) in line.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            '#' if !in_quotes => return line[..idx].trim(),
            _ => {}
        }
    }
    line.trim()
}

fn is_ssh_directive_sep(c: char) -> bool {
    c.is_whitespace() || c == '='
}

fn split_ssh_directive(line: &str) -> Option<(&str, &str)> {
    let clean = strip_ssh_inline_comment(line);
    if clean.is_empty() {
        return None;
    }
    let split_idx = clean.find(is_ssh_directive_sep)?;
    let key = clean[..split_idx].trim();
    let rest = clean[split_idx..].trim_start();
    let val = rest.strip_prefix('=').unwrap_or(rest).trim();
    if key.is_empty() || val.is_empty() {
        return None;
    }
    Some((key, val))
}

fn expand_ssh_tilde(raw: &str) -> String {
    let unquoted = raw.trim().trim_matches('"');
    if let Some(rest) = unquoted
        .strip_prefix("~/")
        .or_else(|| unquoted.strip_prefix("~\\"))
    {
        if let Some(home) = ssh_home_dir() {
            return home.join(rest).to_string_lossy().into_owned();
        }
    }
    unquoted.to_string()
}

/// Parses OpenSSH config text for `host` following OpenSSH first-match-wins semantics.
pub fn parse_ssh_config_str_for_host(content: &str, host: &str) -> Option<SshConfigHint> {
    let target = host.trim();
    if target.is_empty() {
        return None;
    }
    let mut hint = SshConfigHint {
        host_alias: target.to_string(),
        ..Default::default()
    };
    let mut active = true;
    let mut matched_any_directive = false;

    for raw_line in content.lines() {
        let Some((key, val)) = split_ssh_directive(raw_line) else {
            continue;
        };
        match key.to_ascii_lowercase().as_str() {
            "host" => {
                active = ssh_host_block_matches(val, target);
            }
            "match" => {
                active = false;
            }
            "hostname" if active && hint.hostname.is_none() => {
                hint.hostname = Some(val.trim_matches('"').to_string());
                matched_any_directive = true;
            }
            "user" if active && hint.user.is_none() => {
                hint.user = Some(val.trim_matches('"').to_string());
                matched_any_directive = true;
            }
            "port" if active && hint.port.is_none() => {
                if let Ok(p) = val.trim_matches('"').parse::<u16>() {
                    hint.port = Some(p);
                    matched_any_directive = true;
                }
            }
            "identityfile" if active && hint.identity_file.is_none() => {
                hint.identity_file = Some(expand_ssh_tilde(val));
                matched_any_directive = true;
            }
            "proxyjump" if active && hint.proxy_jump.is_none() => {
                hint.proxy_jump = Some(val.trim_matches('"').to_string());
                matched_any_directive = true;
            }
            _ => {}
        }
    }

    if matched_any_directive {
        Some(hint)
    } else {
        None
    }
}

/// Resolves SSH connection hints for `host` from `~/.ssh/config`.
pub fn parse_ssh_config_for_host(host: &str) -> Option<SshConfigHint> {
    let home = ssh_home_dir()?;
    let path = home.join(".ssh").join("config");
    let content = read_bounded_utf8(&path, MAX_SSH_CONFIG_BYTES)?;
    parse_ssh_config_str_for_host(&content, host)
}

/// Inspects `SSH_AUTH_SOCK` (or on Windows, the OpenSSH agent named pipe
/// `\\.\pipe\openssh-ssh-agent` when present) to detect an active local SSH agent endpoint.
pub fn detect_ssh_agent_socket() -> Option<String> {
    if let Some(sock) = std::env::var("SSH_AUTH_SOCK")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        return Some(sock);
    }
    #[cfg(windows)]
    {
        if Path::new(WINDOWS_OPENSSH_AGENT_PIPE).exists() {
            return Some(WINDOWS_OPENSSH_AGENT_PIPE.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sftp_v3_packet_framing_and_name_entry_parser_work() {
        let pkt = encode_sftp_packet(SSH_FXP_INIT, &3u32.to_be_bytes());
        assert_eq!(&pkt[..4], &5u32.to_be_bytes());
        assert_eq!(pkt[4], SSH_FXP_INIT);
        assert_eq!(&pkt[5..9], &3u32.to_be_bytes());

        // Construct a synthetic SSH_FXP_NAME payload with 1 dir + 1 file
        let mut payload = Vec::new();
        payload.extend_from_slice(&7u32.to_be_bytes()); // req_id
        payload.extend_from_slice(&2u32.to_be_bytes()); // count = 2

        // Entry 1: dir "etc"
        put_ssh_str(&mut payload, b"etc");
        put_ssh_str(&mut payload, b"drwxr-xr-x 2 root root 4096 Dec 13 10:00 etc");
        payload.extend_from_slice(
            &(SSH_FILEXFER_ATTR_SIZE | SSH_FILEXFER_ATTR_PERMISSIONS | SSH_FILEXFER_ATTR_ACMODTIME)
                .to_be_bytes(),
        );
        payload.extend_from_slice(&4096u64.to_be_bytes());
        payload.extend_from_slice(&(S_IFDIR | 0o755).to_be_bytes());
        payload.extend_from_slice(&1_797_156_000u32.to_be_bytes());
        payload.extend_from_slice(&1_797_156_000u32.to_be_bytes());

        // Entry 2: file "nginx.conf"
        put_ssh_str(&mut payload, b"nginx.conf");
        put_ssh_str(&mut payload, b"-rw-r--r-- 1 root root 1234 Dec 13 10:05 nginx.conf");
        payload.extend_from_slice(
            &(SSH_FILEXFER_ATTR_SIZE | SSH_FILEXFER_ATTR_PERMISSIONS).to_be_bytes(),
        );
        payload.extend_from_slice(&1234u64.to_be_bytes());
        payload.extend_from_slice(&(0o100_644u32).to_be_bytes());

        let parsed = parse_name_entries(&payload).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].0, "etc");
        assert!(parsed[0].1);
        assert_eq!(parsed[0].3, 1_797_156_000_000);
        assert_eq!(parsed[1].0, "nginx.conf");
        assert!(!parsed[1].1);
        assert_eq!(parsed[1].2, 1234);
    }

    #[test]
    fn sftp_tofu_host_key_verification_rejects_unknown_and_mismatch_and_accepts_pinned() {
        let fp_a = "SHA256:47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU";
        let fp_b = "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

        // 1. First connection with no pinned fingerprint must be rejected with structured TOFU prompt
        let dec_unknown = evaluate_host_fingerprint("", "ssh-ed25519", fp_a);
        assert_eq!(
            dec_unknown,
            HostKeyDecision::Untrusted {
                algorithm: "ssh-ed25519".into(),
                fingerprint: fp_a.into(),
            }
        );
        let msg_unknown = format_host_key_rejection("example.com", 22, &dec_unknown);
        assert!(msg_unknown.starts_with("[CLEARDIFF_SFTP_UNTRUSTED_HOST|example.com|22|ssh-ed25519|SHA256:"));

        // 2. Pinned matching fingerprint (tolerant of lowercase prefix & trailing '=') must be trusted
        let dec_ok = evaluate_host_fingerprint(
            "sha256:47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=",
            "ssh-ed25519",
            fp_a,
        );
        assert_eq!(dec_ok, HostKeyDecision::Trusted);

        // 3. Changed host key must be hard-rejected with MITM mismatch marker
        let dec_mismatch = evaluate_host_fingerprint(fp_a, "ssh-ed25519", fp_b);
        assert_eq!(
            dec_mismatch,
            HostKeyDecision::Mismatch {
                algorithm: "ssh-ed25519".into(),
                expected: fp_a.into(),
                actual: fp_b.into(),
            }
        );
        let msg_mismatch = format_host_key_rejection("example.com", 22, &dec_mismatch);
        assert!(msg_mismatch.starts_with("[CLEARDIFF_SFTP_HOST_KEY_MISMATCH|example.com|22|ssh-ed25519|"));
    }

    #[test]
    fn parses_known_hosts_and_ssh_config_with_first_match_wins() {
        // Test known_hosts with standard host, [host]:port, multiple aliases, hashed host, and @revoked
        let key_b64 = STANDARD.encode(b"mock-ed25519-public-key-blob");
        let kh = format!(
            "# comment line\n\
             prod.example.com,10.0.0.5 ssh-ed25519 {key_b64} ops@prod\n\
             [bastion.internal]:2222 ssh-ed25519 {key_b64}\n\
             |1|abc123=|def456= ssh-ed25519 {key_b64}\n\
             @revoked evil.example.com ssh-ed25519 {key_b64}\n"
        );
        let parsed = parse_known_hosts_str(&kh);
        assert_eq!(parsed.len(), 4);
        assert_eq!(parsed[0].host_pattern, "prod.example.com");
        assert_eq!(parsed[0].port, None);
        assert!(!parsed[0].is_hashed);
        assert!(parsed[0].fingerprint_sha256.starts_with("SHA256:"));
        assert_eq!(parsed[1].host_pattern, "10.0.0.5");
        assert_eq!(parsed[2].host_pattern, "bastion.internal");
        assert_eq!(parsed[2].port, Some(2222));
        assert!(parsed[3].is_hashed);

        // Test ~/.ssh/config parsing (first-match-wins, wildcards, negation, ProxyJump, = syntax)
        let cfg = r#"
            Host prod-app
                HostName 192.0.2.10
                User deploy
                Port 2200
                IdentityFile "~/.ssh/id_prod"
                ProxyJump bastion.example.com

            Host prod-* !prod-staging
                User fallback_user
                Port 2222
                IdentityFile ~/.ssh/id_fallback

            Host *
                User default_user
                Port 22
        "#;
        let prod = parse_ssh_config_str_for_host(cfg, "prod-app").unwrap();
        assert_eq!(prod.hostname.as_deref(), Some("192.0.2.10"));
        assert_eq!(prod.user.as_deref(), Some("deploy"));
        assert_eq!(prod.port, Some(2200));
        assert_eq!(prod.proxy_jump.as_deref(), Some("bastion.example.com"));
        assert!(prod
            .identity_file
            .as_deref()
            .is_some_and(|p| p.ends_with("id_prod")));

        let staging = parse_ssh_config_str_for_host(cfg, "prod-staging").unwrap();
        assert_eq!(staging.user.as_deref(), Some("default_user"));
        assert_eq!(staging.port, Some(22));

        let other = parse_ssh_config_str_for_host(cfg, "prod-db").unwrap();
        assert_eq!(other.user.as_deref(), Some("fallback_user"));
        assert_eq!(other.port, Some(2222));
    }

    #[test]
    fn encodes_sftp_rename_and_setstat_packets() {
        let mut rename_payload = Vec::new();
        rename_payload.extend_from_slice(&11u32.to_be_bytes());
        put_ssh_str(&mut rename_payload, b"/old.txt");
        put_ssh_str(&mut rename_payload, b"/new.txt");
        let pkt = encode_sftp_packet(SSH_FXP_RENAME, &rename_payload);
        assert_eq!(pkt[4], SSH_FXP_RENAME);

        let mut setstat_payload = Vec::new();
        setstat_payload.extend_from_slice(&12u32.to_be_bytes());
        put_ssh_str(&mut setstat_payload, b"/new.txt");
        setstat_payload.extend_from_slice(&SSH_FILEXFER_ATTR_ACMODTIME.to_be_bytes());
        setstat_payload.extend_from_slice(&1_700_000_000u32.to_be_bytes());
        setstat_payload.extend_from_slice(&1_700_000_000u32.to_be_bytes());
        let stat_pkt = encode_sftp_packet(SSH_FXP_SETSTAT, &setstat_payload);
        assert_eq!(stat_pkt[4], SSH_FXP_SETSTAT);

        let mut attrs_payload = Vec::new();
        attrs_payload.extend_from_slice(&13u32.to_be_bytes());
        attrs_payload.extend_from_slice(&SSH_FILEXFER_ATTR_SIZE.to_be_bytes());
        attrs_payload.extend_from_slice(&(200u64 * 1024 * 1024).to_be_bytes());
        assert_eq!(
            parse_attrs_size(&attrs_payload).unwrap(),
            Some(200 * 1024 * 1024)
        );
    }

    #[test]
    fn parse_proxy_jump_chain_validates_hops_ipv6_ports_and_limits() {
        assert!(parse_proxy_jump_chain("").unwrap().is_empty());
        assert!(parse_proxy_jump_chain("   ").unwrap().is_empty());
        assert!(parse_proxy_jump_chain("none").unwrap().is_empty());
        assert!(parse_proxy_jump_chain("NONE").unwrap().is_empty());

        let single = parse_proxy_jump_chain("ops@bastion.example.com:2222").unwrap();
        assert_eq!(
            single,
            vec![ProxyJumpHop {
                username: Some("ops".into()),
                host: "bastion.example.com".into(),
                port: 2222,
            }]
        );

        let chain = parse_proxy_jump_chain(
            "bastion1, user2@bastion2.internal:2200, [::1]:2222, jump@[2001:db8::1]",
        )
        .unwrap();
        assert_eq!(chain.len(), 4);
        assert_eq!(chain[0].username, None);
        assert_eq!(chain[0].host, "bastion1");
        assert_eq!(chain[0].port, 22);
        assert_eq!(chain[1].username.as_deref(), Some("user2"));
        assert_eq!(chain[1].host, "bastion2.internal");
        assert_eq!(chain[1].port, 2200);
        assert_eq!(chain[2].host, "::1");
        assert_eq!(chain[2].port, 2222);
        assert_eq!(chain[3].username.as_deref(), Some("jump"));
        assert_eq!(chain[3].host, "2001:db8::1");
        assert_eq!(chain[3].port, 22);

        for bad in [
            "h1,h2,h3,h4,h5",
            ",bastion1",
            "bastion1,",
            "bastion1,,bastion2",
            "bastion\r\n",
            "bastion\0evil",
            "@bastion",
            "a@b@bastion",
            "bastion:0",
            "bastion:99999",
            "bastion:abc",
            "-dash.host",
            "..bad",
            "bad host",
            "bastion/path",
            "::1",
            "[not-ipv6]:22",
            "[::1]:0",
        ] {
            assert!(
                parse_proxy_jump_chain(bad).is_err(),
                "expected parse_proxy_jump_chain error for {bad:?}"
            );
        }
    }

    #[test]
    fn host_fingerprint_pin_resolution_supports_legacy_and_per_host_pins() {
        let legacy = "SHA256:47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=";
        assert_eq!(
            resolve_expected_host_fingerprint(legacy, "target.local", 22, true),
            legacy
        );
        assert_eq!(
            resolve_expected_host_fingerprint(legacy, "bastion.local", 22, false),
            ""
        );

        let multi = "bastion.local:2222=SHA256:jump1;[::1]:2200=SHA256:jumpv6;SHA256:targetfp";
        assert_eq!(
            resolve_expected_host_fingerprint(multi, "bastion.local", 2222, false),
            "SHA256:jump1"
        );
        assert_eq!(
            resolve_expected_host_fingerprint(multi, "bastion.local", 22, false),
            ""
        );
        assert_eq!(
            resolve_expected_host_fingerprint(multi, "::1", 2200, false),
            "SHA256:jumpv6"
        );
        assert_eq!(
            resolve_expected_host_fingerprint(multi, "target.local", 22, true),
            "SHA256:targetfp"
        );
    }

    fn make_test_ed25519_key(seed_byte: u8) -> russh_keys::PrivateKey {
        let seed = [seed_byte; 32];
        let kp = russh_keys::ssh_key::private::Ed25519Keypair::from_seed(&seed);
        russh_keys::PrivateKey::from(kp)
    }

    #[test]
    fn known_hosts_verifier_accepts_trusted_and_rejects_mismatch_and_unknown() {
        let key_ok = make_test_ed25519_key(11);
        let key_other = make_test_ed25519_key(22);
        let pub_ok = key_ok.public_key();
        let pub_other = key_other.public_key();

        let kh_path = std::env::temp_dir().join(format!(
            "cleardiff-sftp-kh-{}.txt",
            uuid::Uuid::new_v4().simple()
        ));
        let line = format!("[127.0.0.1]:2222 {}\n", pub_ok.to_openssh().unwrap());
        std::fs::write(&kh_path, line).unwrap();

        assert_eq!(
            evaluate_known_hosts_for_key("127.0.0.1", 2222, pub_ok, Some(&kh_path)),
            HostKeyDecision::Trusted
        );
        assert!(matches!(
            evaluate_known_hosts_for_key("127.0.0.1", 2222, pub_other, Some(&kh_path)),
            HostKeyDecision::Mismatch { .. }
        ));
        assert!(matches!(
            evaluate_known_hosts_for_key("127.0.0.1", 2299, pub_ok, Some(&kh_path)),
            HostKeyDecision::Untrusted { .. }
        ));

        let _ = std::fs::remove_file(&kh_path);
    }

    struct MockJumpHandler {
        expected_user: String,
        expected_pass: String,
        tunnels_opened: Arc<std::sync::atomic::AtomicUsize>,
    }

    #[async_trait]
    impl russh::server::Handler for MockJumpHandler {
        type Error = russh::Error;

        async fn auth_password(
            &mut self,
            user: &str,
            password: &str,
        ) -> Result<russh::server::Auth, Self::Error> {
            if user == self.expected_user && password == self.expected_pass {
                Ok(russh::server::Auth::Accept)
            } else {
                Ok(russh::server::Auth::Reject {
                    proceed_with_methods: None,
                })
            }
        }

        async fn channel_open_direct_tcpip(
            &mut self,
            channel: russh::Channel<russh::server::Msg>,
            host_to_connect: &str,
            port_to_connect: u32,
            _originator_address: &str,
            _originator_port: u32,
            _session: &mut russh::server::Session,
        ) -> Result<bool, Self::Error> {
            self.tunnels_opened
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let addr = format_socket_addr(host_to_connect, port_to_connect as u16);
            let mut ch_stream = channel.into_stream();
            tokio::spawn(async move {
                if let Ok(mut tcp) = tokio::net::TcpStream::connect(&addr).await {
                    let _ = tokio::io::copy_bidirectional(&mut ch_stream, &mut tcp).await;
                }
            });
            Ok(true)
        }
    }

    struct MockTargetSftpHandler {
        expected_user: String,
        expected_pass: Option<String>,
        allowed_pubkey: Option<PublicKey>,
        sftp_channel: Option<russh::Channel<russh::server::Msg>>,
    }

    async fn run_mock_sftp_v3_server(mut stream: russh::ChannelStream<russh::server::Msg>) {
        const HUGE_TOTAL: u64 = 200 * 1024 * 1024;
        const SMALL_BYTES: &[u8] = b"SftpRangePayload";

        loop {
            let mut len_buf = [0u8; 4];
            if stream.read_exact(&mut len_buf).await.is_err() {
                break;
            }
            let len = u32::from_be_bytes(len_buf) as usize;
            let mut body = vec![0u8; len];
            if stream.read_exact(&mut body).await.is_err() {
                break;
            }
            let ptype = body[0];
            let payload = &body[1..];
            let response = match ptype {
                SSH_FXP_INIT => encode_sftp_packet(SSH_FXP_VERSION, &3u32.to_be_bytes()),
                SSH_FXP_OPEN => {
                    let mut cur = 0usize;
                    let req_id = read_u32(payload, &mut cur).unwrap_or(0);
                    let path_bytes = read_ssh_bytes(payload, &mut cur).unwrap_or(b"");
                    let mut out = Vec::new();
                    out.extend_from_slice(&req_id.to_be_bytes());
                    put_ssh_str(&mut out, path_bytes);
                    encode_sftp_packet(SSH_FXP_HANDLE, &out)
                }
                SSH_FXP_FSTAT => {
                    let mut cur = 0usize;
                    let req_id = read_u32(payload, &mut cur).unwrap_or(0);
                    let handle = read_ssh_bytes(payload, &mut cur).unwrap_or(b"");
                    let size = if handle.ends_with(b"huge200mb.bin") {
                        HUGE_TOTAL
                    } else {
                        SMALL_BYTES.len() as u64
                    };
                    let mut out = Vec::new();
                    out.extend_from_slice(&req_id.to_be_bytes());
                    out.extend_from_slice(&SSH_FILEXFER_ATTR_SIZE.to_be_bytes());
                    out.extend_from_slice(&size.to_be_bytes());
                    encode_sftp_packet(SSH_FXP_ATTRS, &out)
                }
                SSH_FXP_READ => {
                    let mut cur = 0usize;
                    let req_id = read_u32(payload, &mut cur).unwrap_or(0);
                    let handle = read_ssh_bytes(payload, &mut cur).unwrap_or(b"");
                    let offset = read_u64(payload, &mut cur).unwrap_or(0);
                    let req_len = read_u32(payload, &mut cur).unwrap_or(0) as u64;
                    let is_huge = handle.ends_with(b"huge200mb.bin");
                    let total = if is_huge {
                        HUGE_TOTAL
                    } else {
                        SMALL_BYTES.len() as u64
                    };
                    if offset >= total {
                        let mut out = Vec::new();
                        out.extend_from_slice(&req_id.to_be_bytes());
                        out.extend_from_slice(&SSH_FX_EOF.to_be_bytes());
                        put_ssh_str(&mut out, b"EOF");
                        put_ssh_str(&mut out, b"en");
                        encode_sftp_packet(SSH_FXP_STATUS, &out)
                    } else {
                        let take_n = req_len.min(total - offset) as usize;
                        let chunk: Vec<u8> = if is_huge {
                            (0..take_n)
                                .map(|i| ((offset + i as u64) % 251) as u8)
                                .collect()
                        } else {
                            SMALL_BYTES[offset as usize..offset as usize + take_n].to_vec()
                        };
                        let mut out = Vec::new();
                        out.extend_from_slice(&req_id.to_be_bytes());
                        put_ssh_str(&mut out, &chunk);
                        encode_sftp_packet(SSH_FXP_DATA, &out)
                    }
                }
                SSH_FXP_CLOSE => {
                    let mut cur = 0usize;
                    let req_id = read_u32(payload, &mut cur).unwrap_or(0);
                    let mut out = Vec::new();
                    out.extend_from_slice(&req_id.to_be_bytes());
                    out.extend_from_slice(&SSH_FX_OK.to_be_bytes());
                    put_ssh_str(&mut out, b"OK");
                    put_ssh_str(&mut out, b"en");
                    encode_sftp_packet(SSH_FXP_STATUS, &out)
                }
                _ => {
                    let mut out = Vec::new();
                    out.extend_from_slice(&0u32.to_be_bytes());
                    out.extend_from_slice(&8u32.to_be_bytes()); // OP_UNSUPPORTED
                    put_ssh_str(&mut out, b"unsupported");
                    put_ssh_str(&mut out, b"en");
                    encode_sftp_packet(SSH_FXP_STATUS, &out)
                }
            };
            if stream.write_all(&response).await.is_err() || stream.flush().await.is_err() {
                break;
            }
        }
    }

    #[async_trait]
    impl russh::server::Handler for MockTargetSftpHandler {
        type Error = russh::Error;

        async fn auth_password(
            &mut self,
            user: &str,
            password: &str,
        ) -> Result<russh::server::Auth, Self::Error> {
            if user == self.expected_user && self.expected_pass.as_deref() == Some(password) {
                Ok(russh::server::Auth::Accept)
            } else {
                Ok(russh::server::Auth::Reject {
                    proceed_with_methods: None,
                })
            }
        }

        async fn auth_publickey(
            &mut self,
            user: &str,
            public_key: &PublicKey,
        ) -> Result<russh::server::Auth, Self::Error> {
            if user == self.expected_user && self.allowed_pubkey.as_ref() == Some(public_key) {
                Ok(russh::server::Auth::Accept)
            } else {
                Ok(russh::server::Auth::Reject {
                    proceed_with_methods: None,
                })
            }
        }

        async fn channel_open_session(
            &mut self,
            channel: russh::Channel<russh::server::Msg>,
            _session: &mut russh::server::Session,
        ) -> Result<bool, Self::Error> {
            self.sftp_channel = Some(channel);
            Ok(true)
        }

        async fn subsystem_request(
            &mut self,
            channel: russh::ChannelId,
            name: &str,
            session: &mut russh::server::Session,
        ) -> Result<(), Self::Error> {
            if name == "sftp" {
                session.channel_success(channel)?;
                if let Some(ch) = self.sftp_channel.take() {
                    tokio::spawn(run_mock_sftp_v3_server(ch.into_stream()));
                }
            } else {
                session.channel_failure(channel)?;
            }
            Ok(())
        }
    }

    async fn spawn_mock_jump_server(
        host_key: russh_keys::PrivateKey,
        expected_user: &str,
        expected_pass: &str,
    ) -> (u16, String, Arc<std::sync::atomic::AtomicUsize>) {
        let fp = host_key
            .public_key()
            .fingerprint(HashAlg::Sha256)
            .to_string();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let tunnels_opened = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let tunnels_srv = Arc::clone(&tunnels_opened);
        let cfg = Arc::new(russh::server::Config {
            keys: vec![host_key],
            auth_rejection_time: Duration::from_millis(10),
            auth_rejection_time_initial: Some(Duration::from_millis(0)),
            ..Default::default()
        });
        let user_s = expected_user.to_string();
        let pass_s = expected_pass.to_string();

        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let cfg = Arc::clone(&cfg);
                let handler = MockJumpHandler {
                    expected_user: user_s.clone(),
                    expected_pass: pass_s.clone(),
                    tunnels_opened: Arc::clone(&tunnels_srv),
                };
                tokio::spawn(async move {
                    if let Ok(session) = russh::server::run_stream(cfg, socket, handler).await {
                        let _ = session.await;
                    }
                });
            }
        });
        (port, fp, tunnels_opened)
    }

    async fn spawn_mock_sftp_server(
        host_key: russh_keys::PrivateKey,
        expected_user: &str,
        expected_pass: Option<&str>,
        allowed_pubkey: Option<PublicKey>,
    ) -> (u16, String) {
        let fp = host_key
            .public_key()
            .fingerprint(HashAlg::Sha256)
            .to_string();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let cfg = Arc::new(russh::server::Config {
            keys: vec![host_key],
            auth_rejection_time: Duration::from_millis(10),
            auth_rejection_time_initial: Some(Duration::from_millis(0)),
            max_auth_attempts: 32,
            ..Default::default()
        });
        let user_s = expected_user.to_string();
        let pass_s = expected_pass.map(str::to_string);

        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let cfg = Arc::clone(&cfg);
                let handler = MockTargetSftpHandler {
                    expected_user: user_s.clone(),
                    expected_pass: pass_s.clone(),
                    allowed_pubkey: allowed_pubkey.clone(),
                    sftp_channel: None,
                };
                tokio::spawn(async move {
                    if let Ok(session) = russh::server::run_stream(cfg, socket, handler).await {
                        let _ = session.await;
                    }
                });
            }
        });
        (port, fp)
    }

    async fn serve_mock_ssh_agent<S>(mut stream: S, keys: Vec<russh_keys::PrivateKey>)
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        use russh_keys::signature::Signer as _;
        use russh_keys::ssh_encoding::{Decode as _, Encode as _};

        let mut key_blobs: Vec<(Vec<u8>, russh_keys::PrivateKey)> = Vec::with_capacity(keys.len());
        for k in keys {
            let mut blob = Vec::new();
            k.public_key().key_data().encode(&mut blob).unwrap();
            key_blobs.push((blob, k));
        }

        loop {
            let mut len_buf = [0u8; 4];
            if stream.read_exact(&mut len_buf).await.is_err() {
                break;
            }
            let len = u32::from_be_bytes(len_buf) as usize;
            let mut req = vec![0u8; len];
            if stream.read_exact(&mut req).await.is_err() {
                break;
            }
            let mut resp_body = Vec::new();
            match req.split_first() {
                Some((&11, _)) => {
                    // SSH_AGENTC_REQUEST_IDENTITIES -> SSH_AGENT_IDENTITIES_ANSWER (12)
                    resp_body.push(12u8);
                    (key_blobs.len() as u32).encode(&mut resp_body).unwrap();
                    for (blob, _) in &key_blobs {
                        blob.as_slice().encode(&mut resp_body).unwrap();
                        "".encode(&mut resp_body).unwrap();
                    }
                }
                Some((&13, mut cursor)) => {
                    // SSH_AGENTC_SIGN_REQUEST -> SSH_AGENT_SIGN_RESPONSE (14)
                    let key_blob = Vec::<u8>::decode(&mut cursor).unwrap_or_default();
                    let data = Vec::<u8>::decode(&mut cursor).unwrap_or_default();
                    if let Some((_, key)) = key_blobs.iter().find(|(b, _)| *b == key_blob) {
                        let sig = key.key_data().try_sign(&data).unwrap();
                        let mut sig_blob = Vec::new();
                        sig.encode(&mut sig_blob).unwrap();
                        resp_body.push(14u8);
                        sig_blob.as_slice().encode(&mut resp_body).unwrap();
                    } else {
                        resp_body.push(5u8); // SSH_AGENT_FAILURE
                    }
                }
                _ => {
                    resp_body.push(5u8);
                }
            }
            let resp_len = (resp_body.len() as u32).to_be_bytes();
            if stream.write_all(&resp_len).await.is_err()
                || stream.write_all(&resp_body).await.is_err()
                || stream.flush().await.is_err()
            {
                break;
            }
        }
    }

    #[test]
    fn sftp_multi_hop_proxy_jump_and_streaming_read_range_work_end_to_end() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();

        let (jump1_port, jump1_fp, jump1_hits, jump2_port, jump2_key, target_port, target_fp, kh_path) =
            rt.block_on(async {
                let jump1_key = make_test_ed25519_key(31);
                let jump2_key = make_test_ed25519_key(32);
                let target_key = make_test_ed25519_key(33);

                let (jump1_port, jump1_fp, jump1_hits) =
                    spawn_mock_jump_server(jump1_key, "bastion_a", "secret-pass").await;
                let (jump2_port, _jump2_fp, _jump2_hits) =
                    spawn_mock_jump_server(jump2_key.clone(), "bastion_b", "secret-pass").await;
                let (target_port, target_fp) =
                    spawn_mock_sftp_server(target_key, "target_user", Some("secret-pass"), None)
                        .await;

                // Put jump2 into known_hosts to prove jump hops verify via known_hosts too!
                let kh_path = std::env::temp_dir().join(format!(
                    "cleardiff-jump-kh-{}.txt",
                    uuid::Uuid::new_v4().simple()
                ));
                let kh_line = format!(
                    "[127.0.0.1]:{jump2_port} {}\n",
                    jump2_key.public_key().to_openssh().unwrap()
                );
                std::fs::write(&kh_path, kh_line).unwrap();

                (
                    jump1_port,
                    jump1_fp,
                    jump1_hits,
                    jump2_port,
                    jump2_key,
                    target_port,
                    target_fp,
                    kh_path,
                )
            });

        // 1. Multi-hop ProxyJump (jump1 pinned in host_fingerprint, jump2 verified via known_hosts!)
        let profile = RemoteProfile {
            id: "sftp-jump".into(),
            name: "2-Hop Bastion SFTP".into(),
            protocol: RemoteProtocol::Sftp,
            host: "127.0.0.1".into(),
            port: target_port,
            username: "target_user".into(),
            host_fingerprint: format!("127.0.0.1:{jump1_port}={jump1_fp};{target_fp}"),
            ssh_proxy_jump: format!("bastion_a@127.0.0.1:{jump1_port},bastion_b@127.0.0.1:{jump2_port}"),
            ssh_use_agent: true, // Also proves graceful fallback from agent -> password!
            ..Default::default()
        };
        let secret = RemoteSecret {
            password: "secret-pass".into(),
            ..Default::default()
        };
        let client = SftpClient::new(&profile, &secret)
            .unwrap()
            .with_known_hosts_path(kh_path.clone());

        // Read bounded slice from small file across 2-hop bastion tunnel
        let c1 = client.read_range("small.bin", 4, 5).unwrap();
        assert_eq!(c1.bytes, b"Range");
        assert_eq!(c1.total_size, Some(16));
        assert!(!c1.eof);

        let c2 = client.read_range("small.bin", 9, 64).unwrap();
        assert_eq!(c2.bytes, b"Payload");
        assert_eq!(c2.total_size, Some(16));
        assert!(c2.eof);

        // Read bounded slice at offset 150 MiB inside a 200 MiB file (>64 MB!) through 2-hop ProxyJump!
        let huge_off: u64 = 150 * 1024 * 1024;
        let c_huge = client.read_range("huge200mb.bin", huge_off, 128 * 1024).unwrap();
        assert_eq!(c_huge.bytes.len(), 128 * 1024);
        assert_eq!(c_huge.total_size, Some(200 * 1024 * 1024));
        assert!(!c_huge.eof);
        let expected_head: Vec<u8> = (0..32).map(|i| ((huge_off + i) % 251) as u8).collect();
        assert_eq!(&c_huge.bytes[..32], &expected_head[..]);
        assert!(
            jump1_hits.load(std::sync::atomic::Ordering::SeqCst) >= 3,
            "Traffic must tunnel through bastion jump1"
        );

        // 2. Untrusted bastion host key must be rejected with structured TOFU marker
        let untrusted_profile = RemoteProfile {
            host_fingerprint: target_fp,
            ..profile
        };
        let untrusted_client = SftpClient::new(&untrusted_profile, &secret)
            .unwrap()
            .with_known_hosts_path(kh_path.clone());
        let err = untrusted_client.read_range("small.bin", 0, 4).unwrap_err();
        assert!(
            err.contains("[CLEARDIFF_SFTP_UNTRUSTED_HOST|127.0.0.1|"),
            "unexpected bastion TOFU error: {err}"
        );

        drop(jump2_key);
        let _ = std::fs::remove_file(&kh_path);
        drop(rt);
    }

    #[test]
    fn ssh_agent_authenticates_matching_key_and_enforces_16_key_cap() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();

        rt.block_on(async {
            let server_key = make_test_ed25519_key(41);
            let client_keys: Vec<russh_keys::PrivateKey> =
                (1u8..=18u8).map(|i| make_test_ed25519_key(100 + i)).collect();

            // Case 1: Server accepts key #3 (index 2) — agent should authenticate cleanly
            let (port_ok, fp_ok) = spawn_mock_sftp_server(
                server_key.clone(),
                "agent_user",
                None,
                Some(client_keys[2].public_key().clone()),
            )
            .await;

            let (agent_client_io, agent_server_io) = tokio::io::duplex(64 * 1024);
            tokio::spawn(serve_mock_ssh_agent(
                agent_server_io,
                client_keys[..5].to_vec(),
            ));
            let mut agent = russh_keys::agent::client::AgentClient::connect(agent_client_io);

            let cfg = Arc::new(client::Config::default());
            let handler = TofuHostKeyHandler {
                host: "127.0.0.1".into(),
                port: port_ok,
                expected_fingerprint: fp_ok,
                known_hosts_path: None,
                decision: Arc::new(Mutex::new(None)),
            };
            let mut handle = client::connect(cfg.clone(), ("127.0.0.1", port_ok), handler)
                .await
                .unwrap();
            let outcome = authenticate_handle_with_agent(&mut handle, "agent_user", &mut agent).await;
            assert_eq!(outcome, AgentAuthOutcome::Authenticated);

            // Case 2: Server only accepts key #17 (index 16) out of 18 keys — 16-key cap must stop at 16!
            let (port_cap, fp_cap) = spawn_mock_sftp_server(
                server_key,
                "agent_user",
                None,
                Some(client_keys[16].public_key().clone()),
            )
            .await;

            let (agent_client_io2, agent_server_io2) = tokio::io::duplex(64 * 1024);
            tokio::spawn(serve_mock_ssh_agent(agent_server_io2, client_keys));
            let mut agent2 = russh_keys::agent::client::AgentClient::connect(agent_client_io2);

            let handler2 = TofuHostKeyHandler {
                host: "127.0.0.1".into(),
                port: port_cap,
                expected_fingerprint: fp_cap,
                known_hosts_path: None,
                decision: Arc::new(Mutex::new(None)),
            };
            let mut handle2 = client::connect(cfg, ("127.0.0.1", port_cap), handler2)
                .await
                .unwrap();
            let outcome2 =
                authenticate_handle_with_agent(&mut handle2, "agent_user", &mut agent2).await;
            assert_eq!(
                outcome2,
                AgentAuthOutcome::NoMatchingKey {
                    tried: MAX_SSH_AGENT_KEYS,
                    total: 18
                }
            );
        });
    }
}
