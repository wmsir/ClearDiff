//! Cloud storage adapters for ClearDiff:
//! - **OneDrive** (Microsoft Graph v1.0)
//! - **Dropbox** (Dropbox API v2 RPC + Content endpoints)
//! - **Google Drive** (Drive API v3)
//! - **Aliyun Drive** (OpenAPI Bearer mode + WebDAV bridge mode)
//! - **Baidu Netdisk** (OpenAPI xpan mode + WebDAV bridge mode)
//!
//! All HTTP calls use `ureq` with TLS, `redirects(0)`, connect/read/write timeouts,
//! strict response-body caps, ASCII control-character rejection, and SSRF validation
//! on both configured endpoints and any server-supplied redirect / download / upload URLs.

use std::collections::{HashSet, VecDeque};
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Mutex;
use std::time::Duration;

use chrono::DateTime;
use serde_json::{json, Value};

use crate::cloud_oauth::{
    now_epoch_ms, refresh_cloud_oauth_token, CloudOAuthTokenSet, OAUTH_REFRESH_LEAD_MS,
};
use crate::types::{
    is_safe_remote_child_name, join_remote_paths, normalize_remote_rel_path, reject_control_chars,
    RemoteBackend, RemoteEntry, RemoteProfile, RemoteProtocol, RemoteSecret, RemoteTestResult,
    DEFAULT_MAX_REMOTE_DEPTH, MAX_REMOTE_ENTRIES, MAX_REMOTE_FILE_BYTES,
};
use crate::webdav::{percent_encode_segment, WebDavClient};

const MAX_CLOUD_JSON_BYTES: u64 = 8 * 1024 * 1024;
const MAX_CLOUD_PAGES: usize = 200;
const ONEDRIVE_SIMPLE_UPLOAD_LIMIT: usize = 4 * 1024 * 1024;
const ONEDRIVE_UPLOAD_CHUNK_BYTES: usize = 3_276_800; // 320 KiB * 10 (Graph chunk multiple)
const BAIDU_BLOCK_SIZE: usize = 4 * 1024 * 1024;

type CloudEntryRow = (String, bool, u64, i64);
type CloudIdEntryRow = (String, String, bool, u64, i64);
type GDriveQueryPage = (Vec<CloudIdEntryRow>, Option<String>);
type BaiduEntryRow = (u64, String, bool, u64, i64);

// ---------------------------------------------------------------------------
// Security & SSRF URL validation
// ---------------------------------------------------------------------------

fn is_forbidden_ipv4(ip: Ipv4Addr, allow_loopback: bool) -> bool {
    let o = ip.octets();
    // Always block link-local / cloud metadata (169.254.0.0/16), unspecified (0.0.0.0/8),
    // multicast (224.0.0.0/4), broadcast, and reserved ranges.
    if o[0] == 0
        || (o[0] == 169 && o[1] == 254)
        || ip.is_multicast()
        || ip.is_broadcast()
        || o[0] >= 240
    {
        return true;
    }
    if ip.is_loopback() {
        return !allow_loopback;
    }
    if !allow_loopback && (ip.is_private() || (o[0] == 100 && (o[1] & 0b1100_0000) == 64)) {
        // RFC1918 private + CGNAT 100.64.0.0/10
        return true;
    }
    false
}

fn is_forbidden_ipv6(ip: Ipv6Addr, allow_loopback: bool) -> bool {
    let segs = ip.segments();
    // Unspecified (::), link-local (fe80::/10), multicast (ff00::/8)
    if ip.is_unspecified() || (segs[0] & 0xffc0) == 0xfe80 || ip.is_multicast() {
        return true;
    }
    // Check IPv4-mapped (::ffff:a.b.c.d) or IPv4-compatible (::a.b.c.d)
    if segs[0..5] == [0, 0, 0, 0, 0] && (segs[5] == 0xffff || segs[5] == 0) && segs[6..8] != [0, 1] {
        let v4 = Ipv4Addr::new(
            (segs[6] >> 8) as u8,
            (segs[6] & 0xff) as u8,
            (segs[7] >> 8) as u8,
            (segs[7] & 0xff) as u8,
        );
        return is_forbidden_ipv4(v4, allow_loopback);
    }
    if ip.is_loopback() {
        return !allow_loopback;
    }
    // Unique Local Addresses (fc00::/7) including AWS IPv6 metadata fd00:ec2::254
    !allow_loopback && (segs[0] & 0xfe00) == 0xfc00
}

fn extract_url_scheme_and_host(url: &str) -> Result<(&str, String), String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err("云端接口地址不能为空 / Cloud endpoint URL cannot be empty".into());
    }
    reject_control_chars(trimmed, "Cloud URL")?;
    if trimmed.chars().any(char::is_whitespace) {
        return Err("云端接口地址不能包含空白字符 / Cloud URL cannot contain whitespace".into());
    }
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return Err(format!("无效的云端 URL 协议头 / Invalid URL scheme: {trimmed}"));
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() {
        return Err("云端 URL 缺少主机名 / Cloud URL missing host".into());
    }
    if authority.contains('@') {
        return Err(
            "拒绝包含用户信息 (@) 的云端 URL / Cloud URL with userinfo (@) is rejected".into(),
        );
    }
    let host_raw = if let Some(after_open) = authority.strip_prefix('[') {
        let Some((ipv6, _)) = after_open.split_once(']') else {
            return Err("云端 URL 的 IPv6 主机格式无效 / Invalid IPv6 host in URL".into());
        };
        ipv6
    } else {
        authority.split(':').next().unwrap_or("")
    };
    if host_raw.is_empty() {
        return Err("云端 URL 缺少主机名 / Cloud URL missing host".into());
    }
    Ok((scheme, host_raw.to_ascii_lowercase()))
}

/// Returns `true` strictly when `url` points to an explicit loopback host (`127.0.0.1`,
/// `localhost`, or `[::1]`) — used to permit local mock servers during automated tests
/// without weakening SSRF protection for external cloud APIs.
pub fn is_loopback_url(url: &str) -> bool {
    let Ok((_, host)) = extract_url_scheme_and_host(url) else {
        return false;
    };
    host == "localhost" || host == "127.0.0.1" || host == "::1"
}

/// Validates a cloud API or pre-signed redirect URL against control-char injection,
/// insecure schemes, userinfo spoofing, cloud metadata IPs, and private/SSRF targets.
pub fn validate_cloud_url(url: &str, allow_loopback: bool) -> Result<(), String> {
    let (scheme, host) = extract_url_scheme_and_host(url)?;
    let is_loopback_host = host == "localhost" || host == "127.0.0.1" || host == "::1";

    match scheme.to_ascii_lowercase().as_str() {
        "https" => {}
        "http" if allow_loopback && is_loopback_host => {}
        _ => {
            return Err(format!(
                "仅允许安全的 HTTPS 云端地址 / Only HTTPS cloud URLs are permitted: {url}"
            ));
        }
    }

    // Always block cloud metadata hostnames
    if host == "metadata.google.internal"
        || host == "metadata.goog"
        || host == "metadata.azure.internal"
        || host == "instance-data"
        || host.ends_with(".internal")
    {
        return Err(format!(
            "安全拦截：拒绝访问内部元数据地址 / Blocked internal metadata host: {host}"
        ));
    }

    if !allow_loopback
        && (host == "localhost"
            || host.ends_with(".localhost")
            || host.ends_with(".local")
            || host.ends_with(".lan")
            || host.ends_with(".home.arpa"))
    {
        return Err(format!(
            "安全拦截：拒绝访问本地/内网主机 / Blocked local/private host: {host}"
        ));
    }

    if let Ok(ip) = host.parse::<IpAddr>() {
        let forbidden = match ip {
            IpAddr::V4(v4) => is_forbidden_ipv4(v4, allow_loopback),
            IpAddr::V6(v6) => is_forbidden_ipv6(v6, allow_loopback),
        };
        if forbidden {
            return Err(format!(
                "安全拦截：拒绝访问受限 IP 地址 / Blocked restricted IP address: {host}"
            ));
        }
    }

    Ok(())
}

fn build_cloud_agent(user_agent: &str) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .redirects(0)
        .timeout_connect(Duration::from_secs(12))
        .timeout_read(Duration::from_secs(30))
        .timeout_write(Duration::from_secs(30))
        .user_agent(user_agent)
        .build()
}

fn read_bounded_bytes(resp: ureq::Response, limit: u64, label: &str) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    resp.into_reader()
        .take(limit.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| format!("读取 {label} 响应失败: {e}"))?;
    if buf.len() as u64 > limit {
        return Err(format!(
            "{label} 响应体积超出安全上限 ({} MB)",
            limit / (1024 * 1024)
        ));
    }
    Ok(buf)
}

fn read_bounded_json(resp: ureq::Response, label: &str) -> Result<Value, String> {
    let bytes = read_bounded_bytes(resp, MAX_CLOUD_JSON_BYTES, label)?;
    if bytes.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&bytes)
        .map_err(|e| format!("解析 {label} JSON 响应失败: {e}"))
}

enum CloudOpError {
    Unauthorized(String),
    Other(String),
}

impl CloudOpError {
    fn into_message(self) -> String {
        match self {
            Self::Unauthorized(m) | Self::Other(m) => m,
        }
    }
}

fn map_ureq_cloud_err(err: ureq::Error, context: &str) -> CloudOpError {
    match err {
        ureq::Error::Status(401, _) => {
            CloudOpError::Unauthorized(format!("{context}: HTTP 401 Unauthorized"))
        }
        other => CloudOpError::Other(format!("{context}: {other}")),
    }
}

struct CloudTokenState {
    access_token: String,
    refresh_token: String,
    expires_at_ms: Option<i64>,
}

struct CloudTokenManager {
    provider: RemoteProtocol,
    client_id: String,
    client_secret: Option<String>,
    token_endpoint_override: Option<String>,
    state: Mutex<CloudTokenState>,
}

impl CloudTokenManager {
    fn new(
        profile: &RemoteProfile,
        secret: &RemoteSecret,
        provider_name: &str,
    ) -> Result<Self, String> {
        let access_token = secret.effective_access_token().to_string();
        let refresh_token = secret.refresh_token.trim().to_string();
        let client_id = if !secret.oauth_client_id.trim().is_empty() {
            secret.oauth_client_id.trim().to_string()
        } else {
            profile.oauth_client_id.trim().to_string()
        };
        let client_secret = {
            let trimmed = secret.oauth_client_secret.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        };
        let token_endpoint_override = {
            let trimmed = secret.oauth_token_endpoint.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        };

        if access_token.is_empty() && (refresh_token.is_empty() || client_id.is_empty()) {
            return Err(format!(
                "{provider_name} 访问令牌 (Access Token) 不能为空 / {provider_name} access token is required"
            ));
        }
        reject_control_chars(&access_token, &format!("{provider_name} access_token"))?;
        reject_control_chars(&refresh_token, &format!("{provider_name} refresh_token"))?;
        reject_control_chars(&client_id, &format!("{provider_name} oauth_client_id"))?;
        if let Some(ref sec) = client_secret {
            reject_control_chars(sec, &format!("{provider_name} oauth_client_secret"))?;
        }
        if let Some(ref ep) = token_endpoint_override {
            reject_control_chars(ep, &format!("{provider_name} oauth_token_endpoint"))?;
        }

        Ok(Self {
            provider: profile.protocol,
            client_id,
            client_secret,
            token_endpoint_override,
            state: Mutex::new(CloudTokenState {
                access_token,
                refresh_token,
                expires_at_ms: secret.token_expires_at_ms,
            }),
        })
    }

    fn current_access_token(&self) -> Result<String, String> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| "云盘令牌状态锁异常 / Cloud token lock poisoned".to_string())?;
        let can_refresh = !guard.refresh_token.is_empty() && !self.client_id.is_empty();
        let expiring_soon = guard.access_token.is_empty()
            || guard
                .expires_at_ms
                .is_some_and(|exp| exp <= now_epoch_ms().saturating_add(OAUTH_REFRESH_LEAD_MS));

        if can_refresh && expiring_soon {
            let renewed = refresh_cloud_oauth_token(
                self.provider,
                &self.client_id,
                self.client_secret.as_deref(),
                &guard.refresh_token,
                self.token_endpoint_override.as_deref(),
            )?;
            guard.access_token = renewed.access_token;
            if let Some(rt) = renewed.refresh_token.filter(|s| !s.is_empty()) {
                guard.refresh_token = rt;
            }
            guard.expires_at_ms = renewed.expires_at_ms;
        }
        if guard.access_token.is_empty() {
            return Err("云盘访问令牌为空 / Cloud access token is empty".into());
        }
        Ok(guard.access_token.clone())
    }

    fn refresh_after_unauthorized(&self, failed_token: &str) -> Result<Option<String>, String> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| "云盘令牌状态锁异常 / Cloud token lock poisoned".to_string())?;
        if !guard.access_token.is_empty() && guard.access_token != failed_token {
            return Ok(Some(guard.access_token.clone()));
        }
        if guard.refresh_token.is_empty() || self.client_id.is_empty() {
            return Ok(None);
        }
        let renewed = refresh_cloud_oauth_token(
            self.provider,
            &self.client_id,
            self.client_secret.as_deref(),
            &guard.refresh_token,
            self.token_endpoint_override.as_deref(),
        )?;
        guard.access_token = renewed.access_token;
        if let Some(rt) = renewed.refresh_token.filter(|s| !s.is_empty()) {
            guard.refresh_token = rt;
        }
        guard.expires_at_ms = renewed.expires_at_ms;
        Ok(Some(guard.access_token.clone()))
    }

    fn with_token<T, F>(&self, mut op: F) -> Result<T, String>
    where
        F: FnMut(&str) -> Result<T, CloudOpError>,
    {
        let token = self.current_access_token()?;
        match op(&token) {
            Ok(v) => Ok(v),
            Err(CloudOpError::Other(msg)) => Err(msg),
            Err(CloudOpError::Unauthorized(orig)) => {
                match self.refresh_after_unauthorized(&token) {
                    Ok(Some(new_token)) => op(&new_token).map_err(CloudOpError::into_message),
                    Ok(None) => Err(orig),
                    Err(refresh_err) => Err(format!(
                        "{orig} (自动刷新令牌失败 / auto-refresh failed: {refresh_err})"
                    )),
                }
            }
        }
    }

    fn snapshot(&self) -> CloudOAuthTokenSet {
        match self.state.lock() {
            Ok(guard) => CloudOAuthTokenSet {
                access_token: guard.access_token.clone(),
                refresh_token: if guard.refresh_token.is_empty() {
                    None
                } else {
                    Some(guard.refresh_token.clone())
                },
                expires_at_ms: guard.expires_at_ms,
                token_type: "Bearer".to_string(),
                scope: None,
            },
            Err(_) => CloudOAuthTokenSet {
                access_token: String::new(),
                refresh_token: None,
                expires_at_ms: None,
                token_type: "Bearer".to_string(),
                scope: None,
            },
        }
    }
}

fn download_with_single_redirect_op(
    agent: &ureq::Agent,
    mut req: ureq::Request,
    offset: u64,
    allow_loopback: bool,
    label: &str,
) -> Result<Vec<u8>, CloudOpError> {
    let range_header = if offset > 0 {
        Some(format!("bytes={offset}-"))
    } else {
        None
    };
    if let Some(ref rh) = range_header {
        req = req.set("Range", rh);
    }

    let first_resp = match req.call() {
        Ok(r) => r,
        Err(ureq::Error::Status(416, _)) => return Ok(Vec::new()),
        Err(e) => return Err(map_ureq_cloud_err(e, &format!("{label} 下载失败"))),
    };

    let final_resp = if matches!(first_resp.status(), 301 | 302 | 303 | 307 | 308) {
        let loc = first_resp
            .header("location")
            .ok_or_else(|| CloudOpError::Other(format!("{label} 重定向缺少 Location 头")))?
            .to_string();
        validate_cloud_url(&loc, allow_loopback).map_err(CloudOpError::Other)?;
        // Never forward Bearer Authorization headers across redirects to pre-signed CDN URLs.
        let mut redir_req = agent.get(&loc);
        if let Some(ref rh) = range_header {
            redir_req = redir_req.set("Range", rh);
        }
        match redir_req.call() {
            Ok(r) => r,
            Err(ureq::Error::Status(416, _)) => return Ok(Vec::new()),
            Err(e) => return Err(CloudOpError::Other(format!("{label} 重定向下载失败: {e}"))),
        }
    } else {
        first_resp
    };

    let status = final_resp.status();
    if !(200..300).contains(&status) {
        return Err(CloudOpError::Other(format!(
            "{label} 下载返回异常状态码 {status}"
        )));
    }
    let buf =
        read_bounded_bytes(final_resp, MAX_REMOTE_FILE_BYTES, label).map_err(CloudOpError::Other)?;
    if offset == 0 || status == 206 {
        Ok(buf)
    } else {
        let Ok(off) = usize::try_from(offset) else {
            return Ok(Vec::new());
        };
        if off >= buf.len() {
            Ok(Vec::new())
        } else {
            Ok(buf[off..].to_vec())
        }
    }
}

fn download_with_single_redirect(
    agent: &ureq::Agent,
    req: ureq::Request,
    offset: u64,
    allow_loopback: bool,
    label: &str,
) -> Result<Vec<u8>, String> {
    download_with_single_redirect_op(agent, req, offset, allow_loopback, label)
        .map_err(CloudOpError::into_message)
}

fn parse_rfc3339_ms(raw: Option<&str>) -> i64 {
    raw.and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.timestamp_millis())
        .unwrap_or(0)
}

fn resolve_api_base(profile: &RemoteProfile, default_base: &str) -> Result<(String, bool), String> {
    let custom = if !profile.api_endpoint.trim().is_empty() {
        profile.api_endpoint.trim()
    } else if !profile.host.trim().is_empty() {
        profile.host.trim()
    } else {
        ""
    };
    let raw = if custom.is_empty() {
        default_base.to_string()
    } else if custom.starts_with("http://") || custom.starts_with("https://") {
        custom.trim_end_matches('/').to_string()
    } else {
        let scheme = if profile.use_tls { "https" } else { "http" };
        format!("{scheme}://{}", custom.trim_end_matches('/'))
    };
    let allow_loopback = is_loopback_url(&raw);
    validate_cloud_url(&raw, allow_loopback)?;
    Ok((raw, allow_loopback))
}

fn encode_url_path_segments(rel: &str) -> String {
    normalize_remote_rel_path(rel)
        .split('/')
        .filter(|s| !s.is_empty())
        .map(percent_encode_segment)
        .collect::<Vec<_>>()
        .join("/")
}

/// Encodes JSON for the `Dropbox-API-Arg` HTTP header, escaping all non-ASCII Unicode code
/// points to `\uXXXX` (including UTF-16 surrogate pairs) as required by the Dropbox API v2 spec.
pub fn encode_dropbox_api_arg(val: &Value) -> Result<String, String> {
    let raw = serde_json::to_string(val).map_err(|e| format!("序列化 Dropbox 参数失败: {e}"))?;
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii() && (ch as u32) >= 0x20 && (ch as u32) != 0x7f {
            out.push(ch);
        } else {
            let mut buf = [0u16; 2];
            for unit in ch.encode_utf16(&mut buf) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    Ok(out)
}

/// Pure-Rust RFC 1321 MD5 lowercase hex helper used for Baidu Netdisk OpenAPI `block_list`.
pub(crate) fn md5_hex(data: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];

    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    let mut a0: u32 = 0x6745_2301;
    let mut b0: u32 = 0xefcd_ab89;
    let mut c0: u32 = 0x98ba_dcfe;
    let mut d0: u32 = 0x1032_5476;

    for chunk in msg.as_chunks::<64>().0 {
        let mut m = [0u32; 16];
        for (i, word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            m[i] = u32::from_le_bytes(*word);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for (i, (&k_val, &s_val)) in K.iter().zip(S.iter()).enumerate() {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let temp = f.wrapping_add(a).wrapping_add(k_val).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(temp.rotate_left(s_val));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut out = String::with_capacity(32);
    for word in [a0, b0, c0, d0] {
        for byte in word.to_le_bytes() {
            out.push_str(&format!("{byte:02x}"));
        }
    }
    out
}

/// Unified entry point constructing the appropriate cloud adapter for any cloud `RemoteProtocol`.
pub fn connect_cloud(
    profile: &RemoteProfile,
    secret: &RemoteSecret,
) -> Result<Box<dyn RemoteBackend>, String> {
    match profile.protocol {
        RemoteProtocol::OneDrive => Ok(Box::new(OneDriveClient::new(profile, secret)?)),
        RemoteProtocol::Dropbox => Ok(Box::new(DropboxClient::new(profile, secret)?)),
        RemoteProtocol::GoogleDrive => Ok(Box::new(GoogleDriveClient::new(profile, secret)?)),
        RemoteProtocol::AliyunDrive => Ok(Box::new(AliyunDriveClient::new(profile, secret)?)),
        RemoteProtocol::BaiduNetdisk => Ok(Box::new(BaiduNetdiskClient::new(profile, secret)?)),
        other => Err(format!(
            "协议 {} 不是云盘协议 / Protocol {} is not a cloud storage adapter",
            other.label(),
            other.label()
        )),
    }
}

// ---------------------------------------------------------------------------
// 1. OneDrive (Microsoft Graph v1.0)
// ---------------------------------------------------------------------------

pub struct OneDriveClient {
    api_base: String,
    drive_prefix: String,
    base_path: String,
    auth: CloudTokenManager,
    allow_loopback: bool,
    agent: ureq::Agent,
}

impl OneDriveClient {
    pub fn new(profile: &RemoteProfile, secret: &RemoteSecret) -> Result<Self, String> {
        let auth = CloudTokenManager::new(profile, secret, "OneDrive")?;
        let (api_base, allow_loopback) =
            resolve_api_base(profile, "https://graph.microsoft.com/v1.0")?;
        reject_control_chars(&profile.drive_id, "OneDrive drive_id")?;
        reject_control_chars(&profile.base_path, "OneDrive base_path")?;
        let drive_id = profile.drive_id.trim();
        let drive_prefix = if drive_id.is_empty() {
            "/me/drive/root".to_string()
        } else {
            format!("/drives/{}/root", percent_encode_segment(drive_id))
        };
        Ok(Self {
            api_base,
            drive_prefix,
            base_path: normalize_remote_rel_path(&profile.base_path),
            auth,
            allow_loopback,
            agent: build_cloud_agent("ClearDiff-OneDrive/1.9"),
        })
    }

    /// Returns the client's current OAuth token state (including any silently refreshed tokens).
    pub fn current_oauth_tokens(&self) -> CloudOAuthTokenSet {
        self.auth.snapshot()
    }

    fn children_url(&self, full_rel: &str, top: Option<usize>) -> String {
        let enc = encode_url_path_segments(full_rel);
        let base = if enc.is_empty() {
            format!("{}{}/children", self.api_base, self.drive_prefix)
        } else {
            format!("{}{}:/{enc}:/children", self.api_base, self.drive_prefix)
        };
        if let Some(n) = top {
            format!("{base}?$top={n}")
        } else {
            base
        }
    }

    fn item_url(&self, full_rel: &str) -> Result<String, String> {
        let enc = encode_url_path_segments(full_rel);
        if enc.is_empty() {
            return Err("OneDrive 目标文件路径不能为空 / OneDrive file path cannot be empty".into());
        }
        Ok(format!("{}{}:/{enc}", self.api_base, self.drive_prefix))
    }

    fn content_url(&self, full_rel: &str) -> Result<String, String> {
        let enc = encode_url_path_segments(full_rel);
        if enc.is_empty() {
            return Err("OneDrive 目标文件路径不能为空 / OneDrive file path cannot be empty".into());
        }
        Ok(format!(
            "{}{}:/{enc}:/content",
            self.api_base, self.drive_prefix
        ))
    }

    fn list_children_once(
        &self,
        full_rel: &str,
        top: Option<usize>,
    ) -> Result<Vec<CloudEntryRow>, String> {
        let mut next_url = Some(self.children_url(full_rel, top));
        let mut seen_urls: HashSet<String> = HashSet::new();
        let mut out = Vec::new();
        let mut pages = 0usize;

        while let Some(url) = next_url.take() {
            if pages >= MAX_CLOUD_PAGES || !seen_urls.insert(url.clone()) {
                break;
            }
            validate_cloud_url(&url, self.allow_loopback)?;
            pages += 1;
            let json = self.auth.with_token(|token| {
                let auth_hdr = format!("Bearer {token}");
                let resp = self
                    .agent
                    .get(&url)
                    .set("Authorization", &auth_hdr)
                    .call()
                    .map_err(|e| map_ureq_cloud_err(e, "OneDrive 目录列表请求失败"))?;
                read_bounded_json(resp, "OneDrive").map_err(CloudOpError::Other)
            })?;
            if let Some(items) = json.get("value").and_then(Value::as_array) {
                for item in items {
                    let Some(name) = item.get("name").and_then(Value::as_str) else {
                        continue;
                    };
                    if !is_safe_remote_child_name(name) {
                        continue;
                    }
                    let is_dir = item.get("folder").is_some();
                    let size = if is_dir {
                        0
                    } else {
                        item.get("size").and_then(Value::as_u64).unwrap_or(0)
                    };
                    let modified_ms =
                        parse_rfc3339_ms(item.get("lastModifiedDateTime").and_then(Value::as_str));
                    out.push((name.to_string(), is_dir, size, modified_ms));
                    if out.len() >= MAX_REMOTE_ENTRIES {
                        return Ok(out);
                    }
                }
            }
            if top.is_some() {
                break;
            }
            next_url = json
                .get("@odata.nextLink")
                .and_then(Value::as_str)
                .map(ToString::to_string);
        }
        Ok(out)
    }

    fn upload_large_session(&self, full_rel: &str, data: &[u8]) -> Result<(), String> {
        let enc = encode_url_path_segments(full_rel);
        let session_url = format!(
            "{}{}:/{enc}:/createUploadSession",
            self.api_base, self.drive_prefix
        );
        let payload = serde_json::to_string(&json!({
            "item": { "@microsoft.graph.conflictBehavior": "replace" }
        }))
        .map_err(|e| e.to_string())?;
        let val = self.auth.with_token(|token| {
            let auth_hdr = format!("Bearer {token}");
            let resp = self
                .agent
                .post(&session_url)
                .set("Authorization", &auth_hdr)
                .set("Content-Type", "application/json")
                .send_string(&payload)
                .map_err(|e| map_ureq_cloud_err(e, "OneDrive 创建分片上传会话失败"))?;
            read_bounded_json(resp, "OneDrive createUploadSession").map_err(CloudOpError::Other)
        })?;
        let upload_url = val
            .get("uploadUrl")
            .and_then(Value::as_str)
            .ok_or_else(|| "OneDrive 上传会话未返回 uploadUrl".to_string())?;
        validate_cloud_url(upload_url, self.allow_loopback)?;

        let total = data.len();
        let mut offset = 0usize;
        while offset < total {
            let end = (offset + ONEDRIVE_UPLOAD_CHUNK_BYTES).min(total);
            let chunk = &data[offset..end];
            let range = format!("bytes {offset}-{}/{total}", end - 1);
            // Upload session URLs are pre-authenticated; do NOT attach Bearer token.
            self.agent
                .put(upload_url)
                .set("Content-Type", "application/octet-stream")
                .set("Content-Range", &range)
                .send_bytes(chunk)
                .map_err(|e| format!("OneDrive 分片上传失败 ({range}): {e}"))?;
            offset = end;
        }
        Ok(())
    }
}

impl RemoteBackend for OneDriveClient {
    fn test_connection(&self, sub_path: &str) -> Result<RemoteTestResult, String> {
        reject_control_chars(sub_path, "OneDrive path")?;
        let target = join_remote_paths(&self.base_path, sub_path);
        let items = self.list_children_once(&target, Some(20))?;
        Ok(RemoteTestResult {
            ok: true,
            protocol: RemoteProtocol::OneDrive,
            summary: format!("OneDrive 连接成功（当前目录 {} 项）", items.len()),
            sample_entries: items.len(),
        })
    }

    fn list_recursive(
        &self,
        sub_path: &str,
        max_depth: Option<usize>,
    ) -> Result<Vec<RemoteEntry>, String> {
        reject_control_chars(sub_path, "OneDrive path")?;
        let root_full = join_remote_paths(&self.base_path, sub_path);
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
            let query_path = join_remote_paths(&root_full, &rel_dir);
            let children = self.list_children_once(&query_path, None)?;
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

    fn read_bytes(&self, full_rel_path: &str) -> Result<Vec<u8>, String> {
        self.read_bytes_from(full_rel_path, 0)
    }

    fn read_bytes_from(&self, full_rel_path: &str, offset: u64) -> Result<Vec<u8>, String> {
        reject_control_chars(full_rel_path, "OneDrive path")?;
        let full = join_remote_paths(&self.base_path, full_rel_path);
        let url = self.content_url(&full)?;
        self.auth.with_token(|token| {
            let auth_hdr = format!("Bearer {token}");
            let req = self.agent.get(&url).set("Authorization", &auth_hdr);
            download_with_single_redirect_op(
                &self.agent,
                req,
                offset,
                self.allow_loopback,
                "OneDrive",
            )
        })
    }

    fn write_bytes(&self, full_rel_path: &str, data: &[u8]) -> Result<(), String> {
        reject_control_chars(full_rel_path, "OneDrive path")?;
        let full = join_remote_paths(&self.base_path, full_rel_path);
        if data.len() > ONEDRIVE_SIMPLE_UPLOAD_LIMIT {
            return self.upload_large_session(&full, data);
        }
        let url = self.content_url(&full)?;
        self.auth.with_token(|token| {
            let auth_hdr = format!("Bearer {token}");
            self.agent
                .put(&url)
                .set("Authorization", &auth_hdr)
                .set("Content-Type", "application/octet-stream")
                .send_bytes(data)
                .map_err(|e| map_ureq_cloud_err(e, &format!("OneDrive 上传失败 ({full})")))?;
            Ok(())
        })
    }

    fn create_dir(&self, full_rel_path: &str) -> Result<(), String> {
        reject_control_chars(full_rel_path, "OneDrive path")?;
        let full = join_remote_paths(&self.base_path, full_rel_path);
        if full.is_empty() {
            return Ok(());
        }
        let mut acc = String::new();
        for seg in full.split('/') {
            let parent_url = self.children_url(&acc, None);
            let body = serde_json::to_string(&json!({
                "name": seg,
                "folder": {},
                "@microsoft.graph.conflictBehavior": "fail"
            }))
            .map_err(|e| e.to_string())?;
            self.auth.with_token(|token| {
                let auth_hdr = format!("Bearer {token}");
                match self
                    .agent
                    .post(&parent_url)
                    .set("Authorization", &auth_hdr)
                    .set("Content-Type", "application/json")
                    .send_string(&body)
                {
                    Ok(_) | Err(ureq::Error::Status(409, _)) => Ok(()),
                    Err(e) => Err(map_ureq_cloud_err(
                        e,
                        &format!("OneDrive 创建目录失败 ({seg})"),
                    )),
                }
            })?;
            acc = if acc.is_empty() {
                seg.to_string()
            } else {
                format!("{acc}/{seg}")
            };
        }
        Ok(())
    }

    fn delete_path(&self, full_rel_path: &str, _is_dir: bool) -> Result<(), String> {
        reject_control_chars(full_rel_path, "OneDrive path")?;
        let full = join_remote_paths(&self.base_path, full_rel_path);
        let url = self.item_url(&full)?;
        self.auth.with_token(|token| {
            let auth_hdr = format!("Bearer {token}");
            self.agent
                .delete(&url)
                .set("Authorization", &auth_hdr)
                .call()
                .map_err(|e| map_ureq_cloud_err(e, &format!("OneDrive 删除失败 ({full})")))?;
            Ok(())
        })
    }

    fn supports_byte_resume(&self) -> bool {
        true
    }

    fn rename_entry(&self, old_path: &str, new_path: &str) -> Result<(), String> {
        reject_control_chars(old_path, "OneDrive old_path")?;
        reject_control_chars(new_path, "OneDrive new_path")?;
        let old_full = join_remote_paths(&self.base_path, old_path);
        let new_full = join_remote_paths(&self.base_path, new_path);
        if old_full.is_empty() || new_full.is_empty() {
            return Err("OneDrive 重命名路径不能为空 / OneDrive rename paths cannot be empty".into());
        }
        if old_full == new_full {
            return Ok(());
        }
        let url = self.item_url(&old_full)?;
        let (old_parent, _) = old_full.rsplit_once('/').unwrap_or(("", old_full.as_str()));
        let (new_parent, new_name) = new_full.rsplit_once('/').unwrap_or(("", new_full.as_str()));
        let mut body = json!({ "name": new_name });
        if old_parent != new_parent {
            let parent_ref = if new_parent.is_empty() {
                "/drive/root:".to_string()
            } else {
                format!("/drive/root:/{new_parent}")
            };
            body["parentReference"] = json!({ "path": parent_ref });
        }
        let payload = serde_json::to_string(&body).map_err(|e| e.to_string())?;
        self.auth.with_token(|token| {
            let auth_hdr = format!("Bearer {token}");
            self.agent
                .request("PATCH", &url)
                .set("Authorization", &auth_hdr)
                .set("Content-Type", "application/json")
                .send_string(&payload)
                .map_err(|e| {
                    map_ureq_cloud_err(
                        e,
                        &format!("OneDrive 重命名失败 ({old_full} -> {new_full})"),
                    )
                })?;
            Ok(())
        })
    }

    fn set_mtime(&self, _path: &str, _unix_secs: i64) -> Result<(), String> {
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// 2. Dropbox (API v2)
// ---------------------------------------------------------------------------

pub struct DropboxClient {
    rpc_base: String,
    content_base: String,
    base_path: String,
    auth: CloudTokenManager,
    allow_loopback: bool,
    agent: ureq::Agent,
}

impl DropboxClient {
    pub fn new(profile: &RemoteProfile, secret: &RemoteSecret) -> Result<Self, String> {
        let auth = CloudTokenManager::new(profile, secret, "Dropbox")?;
        reject_control_chars(&profile.base_path, "Dropbox base_path")?;

        let has_custom = !profile.api_endpoint.trim().is_empty() || !profile.host.trim().is_empty();
        let (rpc_base, content_base, allow_loopback) = if has_custom {
            let (base, allow_lb) = resolve_api_base(profile, "https://api.dropboxapi.com/2")?;
            let api_v2 = if base.ends_with("/2") {
                base
            } else {
                format!("{base}/2")
            };
            (api_v2.clone(), api_v2, allow_lb)
        } else {
            (
                "https://api.dropboxapi.com/2".to_string(),
                "https://content.dropboxapi.com/2".to_string(),
                false,
            )
        };

        Ok(Self {
            rpc_base,
            content_base,
            base_path: normalize_remote_rel_path(&profile.base_path),
            auth,
            allow_loopback,
            agent: build_cloud_agent("ClearDiff-Dropbox/1.9"),
        })
    }

    /// Returns the client's current OAuth token state (including any silently refreshed tokens).
    pub fn current_oauth_tokens(&self) -> CloudOAuthTokenSet {
        self.auth.snapshot()
    }

    fn dropbox_path(&self, rel: &str) -> String {
        let joined = join_remote_paths(&self.base_path, rel);
        if joined.is_empty() {
            String::new()
        } else {
            format!("/{joined}")
        }
    }

    fn rpc_post(&self, endpoint: &str, body: &Value, label: &str) -> Result<Value, String> {
        let url = format!("{}/{endpoint}", self.rpc_base);
        validate_cloud_url(&url, self.allow_loopback)?;
        let payload = serde_json::to_string(body).map_err(|e| e.to_string())?;
        self.auth.with_token(|token| {
            let auth_hdr = format!("Bearer {token}");
            let resp = self
                .agent
                .post(&url)
                .set("Authorization", &auth_hdr)
                .set("Content-Type", "application/json")
                .send_string(&payload)
                .map_err(|e| map_ureq_cloud_err(e, &format!("Dropbox {label} 失败")))?;
            read_bounded_json(resp, &format!("Dropbox {label}")).map_err(CloudOpError::Other)
        })
    }
}

impl RemoteBackend for DropboxClient {
    fn test_connection(&self, sub_path: &str) -> Result<RemoteTestResult, String> {
        reject_control_chars(sub_path, "Dropbox path")?;
        let path = self.dropbox_path(sub_path);
        let val = self.rpc_post(
            "files/list_folder",
            &json!({
                "path": path,
                "recursive": false,
                "include_deleted": false,
                "limit": 20
            }),
            "list_folder",
        )?;
        let count = val
            .get("entries")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
        Ok(RemoteTestResult {
            ok: true,
            protocol: RemoteProtocol::Dropbox,
            summary: format!("Dropbox 连接成功（当前目录 {count} 项）"),
            sample_entries: count,
        })
    }

    fn list_recursive(
        &self,
        sub_path: &str,
        max_depth: Option<usize>,
    ) -> Result<Vec<RemoteEntry>, String> {
        reject_control_chars(sub_path, "Dropbox path")?;
        let root_dbx = self.dropbox_path(sub_path);
        let root_prefix_lower = root_dbx.to_ascii_lowercase();
        let eff_max_depth = max_depth
            .map(|m| m.min(DEFAULT_MAX_REMOTE_DEPTH))
            .unwrap_or(DEFAULT_MAX_REMOTE_DEPTH);

        let mut page = self.rpc_post(
            "files/list_folder",
            &json!({
                "path": root_dbx,
                "recursive": true,
                "include_deleted": false,
                "limit": 1000
            }),
            "list_folder",
        )?;

        let mut out = Vec::new();
        let mut seen_cursors: HashSet<String> = HashSet::new();
        let mut pages = 0usize;

        loop {
            pages += 1;
            if let Some(entries) = page.get("entries").and_then(Value::as_array) {
                for item in entries {
                    if out.len() >= MAX_REMOTE_ENTRIES {
                        break;
                    }
                    let tag = item.get(".tag").and_then(Value::as_str).unwrap_or("");
                    if tag != "file" && tag != "folder" {
                        continue;
                    }
                    let display = item
                        .get("path_display")
                        .or_else(|| item.get("path_lower"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let lower = display.to_ascii_lowercase();
                    let rel_raw = if !root_prefix_lower.is_empty()
                        && lower.starts_with(&root_prefix_lower)
                    {
                        &display[root_prefix_lower.len()..]
                    } else {
                        display
                    };
                    let rel = normalize_remote_rel_path(rel_raw);
                    if rel.is_empty() {
                        continue;
                    }
                    if rel.matches('/').count() > eff_max_depth {
                        continue;
                    }
                    let is_dir = tag == "folder";
                    let size = if is_dir {
                        0
                    } else {
                        item.get("size").and_then(Value::as_u64).unwrap_or(0)
                    };
                    let modified_ms =
                        parse_rfc3339_ms(item.get("server_modified").and_then(Value::as_str));
                    out.push(RemoteEntry {
                        rel_path: rel,
                        is_dir,
                        size,
                        modified_ms,
                    });
                }
            }
            if out.len() >= MAX_REMOTE_ENTRIES || pages >= MAX_CLOUD_PAGES {
                break;
            }
            let has_more = page
                .get("has_more")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let cursor = page.get("cursor").and_then(Value::as_str).unwrap_or("");
            if !has_more || cursor.is_empty() || !seen_cursors.insert(cursor.to_string()) {
                break;
            }
            page = self.rpc_post(
                "files/list_folder/continue",
                &json!({ "cursor": cursor }),
                "list_folder/continue",
            )?;
        }
        Ok(out)
    }

    fn read_bytes(&self, full_rel_path: &str) -> Result<Vec<u8>, String> {
        self.read_bytes_from(full_rel_path, 0)
    }

    fn read_bytes_from(&self, full_rel_path: &str, offset: u64) -> Result<Vec<u8>, String> {
        reject_control_chars(full_rel_path, "Dropbox path")?;
        let path = self.dropbox_path(full_rel_path);
        if path.is_empty() {
            return Err("Dropbox 下载路径不能为空 / Dropbox file path cannot be empty".into());
        }
        let url = format!("{}/files/download", self.content_base);
        validate_cloud_url(&url, self.allow_loopback)?;
        let api_arg = encode_dropbox_api_arg(&json!({ "path": path }))?;
        self.auth.with_token(|token| {
            let auth_hdr = format!("Bearer {token}");
            let req = self
                .agent
                .post(&url)
                .set("Authorization", &auth_hdr)
                .set("Dropbox-API-Arg", &api_arg);
            download_with_single_redirect_op(
                &self.agent,
                req,
                offset,
                self.allow_loopback,
                "Dropbox",
            )
        })
    }

    fn write_bytes(&self, full_rel_path: &str, data: &[u8]) -> Result<(), String> {
        reject_control_chars(full_rel_path, "Dropbox path")?;
        let path = self.dropbox_path(full_rel_path);
        if path.is_empty() {
            return Err("Dropbox 上传路径不能为空 / Dropbox file path cannot be empty".into());
        }
        let url = format!("{}/files/upload", self.content_base);
        validate_cloud_url(&url, self.allow_loopback)?;
        let api_arg = encode_dropbox_api_arg(&json!({
            "path": path,
            "mode": "overwrite",
            "autorename": false,
            "mute": true
        }))?;
        self.auth.with_token(|token| {
            let auth_hdr = format!("Bearer {token}");
            self.agent
                .post(&url)
                .set("Authorization", &auth_hdr)
                .set("Content-Type", "application/octet-stream")
                .set("Dropbox-API-Arg", &api_arg)
                .send_bytes(data)
                .map_err(|e| map_ureq_cloud_err(e, &format!("Dropbox 上传失败 ({path})")))?;
            Ok(())
        })
    }

    fn create_dir(&self, full_rel_path: &str) -> Result<(), String> {
        reject_control_chars(full_rel_path, "Dropbox path")?;
        let path = self.dropbox_path(full_rel_path);
        if path.is_empty() {
            return Ok(());
        }
        let url = format!("{}/files/create_folder_v2", self.rpc_base);
        validate_cloud_url(&url, self.allow_loopback)?;
        let payload = serde_json::to_string(&json!({
            "path": path,
            "autorename": false
        }))
        .map_err(|e| e.to_string())?;
        self.auth.with_token(|token| {
            let auth_hdr = format!("Bearer {token}");
            match self
                .agent
                .post(&url)
                .set("Authorization", &auth_hdr)
                .set("Content-Type", "application/json")
                .send_string(&payload)
            {
                Ok(_) | Err(ureq::Error::Status(409, _)) => Ok(()),
                Err(e) => Err(map_ureq_cloud_err(
                    e,
                    &format!("Dropbox 创建目录失败 ({path})"),
                )),
            }
        })
    }

    fn delete_path(&self, full_rel_path: &str, _is_dir: bool) -> Result<(), String> {
        reject_control_chars(full_rel_path, "Dropbox path")?;
        let path = self.dropbox_path(full_rel_path);
        if path.is_empty() {
            return Err("Dropbox 删除路径不能为空 / Dropbox delete path cannot be empty".into());
        }
        let _ = self.rpc_post("files/delete_v2", &json!({ "path": path }), "delete_v2")?;
        Ok(())
    }

    fn supports_byte_resume(&self) -> bool {
        true
    }

    fn rename_entry(&self, old_path: &str, new_path: &str) -> Result<(), String> {
        reject_control_chars(old_path, "Dropbox old_path")?;
        reject_control_chars(new_path, "Dropbox new_path")?;
        let from_path = self.dropbox_path(old_path);
        let to_path = self.dropbox_path(new_path);
        if from_path.is_empty() || to_path.is_empty() {
            return Err("Dropbox 重命名路径不能为空 / Dropbox rename paths cannot be empty".into());
        }
        if from_path == to_path {
            return Ok(());
        }
        let _ = self.rpc_post(
            "files/move_v2",
            &json!({
                "from_path": from_path,
                "to_path": to_path,
                "autorename": false,
                "allow_ownership_transfer": false
            }),
            "move_v2",
        )?;
        Ok(())
    }

    fn set_mtime(&self, _path: &str, _unix_secs: i64) -> Result<(), String> {
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// 3. Google Drive (Drive API v3)
// ---------------------------------------------------------------------------

const GDRIVE_FOLDER_MIME: &str = "application/vnd.google-apps.folder";

pub struct GoogleDriveClient {
    api_base: String,
    root_folder_id: String,
    base_path: String,
    auth: CloudTokenManager,
    allow_loopback: bool,
    agent: ureq::Agent,
}

fn escape_gdrive_query(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\'', "\\'")
}

impl GoogleDriveClient {
    pub fn new(profile: &RemoteProfile, secret: &RemoteSecret) -> Result<Self, String> {
        let auth = CloudTokenManager::new(profile, secret, "Google Drive")?;
        let (api_base, allow_loopback) =
            resolve_api_base(profile, "https://www.googleapis.com")?;
        reject_control_chars(&profile.drive_id, "Google Drive root/drive_id")?;
        reject_control_chars(&profile.base_path, "Google Drive base_path")?;
        let root_folder_id = if profile.drive_id.trim().is_empty() {
            "root".to_string()
        } else {
            profile.drive_id.trim().to_string()
        };
        Ok(Self {
            api_base,
            root_folder_id,
            base_path: normalize_remote_rel_path(&profile.base_path),
            auth,
            allow_loopback,
            agent: build_cloud_agent("ClearDiff-GoogleDrive/1.9"),
        })
    }

    /// Returns the client's current OAuth token state (including any silently refreshed tokens).
    pub fn current_oauth_tokens(&self) -> CloudOAuthTokenSet {
        self.auth.snapshot()
    }

    fn query_files(
        &self,
        q: &str,
        page_size: usize,
        page_token: Option<&str>,
    ) -> Result<GDriveQueryPage, String> {
        let url = format!("{}/drive/v3/files", self.api_base);
        validate_cloud_url(&url, self.allow_loopback)?;
        let ps = page_size.to_string();
        let val = self.auth.with_token(|token| {
            let auth_hdr = format!("Bearer {token}");
            let mut req = self
                .agent
                .get(&url)
                .set("Authorization", &auth_hdr)
                .query("q", q)
                .query(
                    "fields",
                    "nextPageToken,files(id,name,mimeType,size,modifiedTime)",
                )
                .query("pageSize", &ps)
                .query("supportsAllDrives", "true")
                .query("includeItemsFromAllDrives", "true");
            if let Some(tok) = page_token {
                req = req.query("pageToken", tok);
            }
            let resp = req
                .call()
                .map_err(|e| map_ureq_cloud_err(e, "Google Drive 查询文件失败"))?;
            read_bounded_json(resp, "Google Drive").map_err(CloudOpError::Other)
        })?;
        let mut out = Vec::new();
        if let Some(files) = val.get("files").and_then(Value::as_array) {
            for item in files {
                let Some(id) = item.get("id").and_then(Value::as_str) else {
                    continue;
                };
                let Some(name) = item.get("name").and_then(Value::as_str) else {
                    continue;
                };
                if !is_safe_remote_child_name(name) {
                    continue;
                }
                let mime = item.get("mimeType").and_then(Value::as_str).unwrap_or("");
                let is_dir = mime == GDRIVE_FOLDER_MIME;
                let size = if is_dir {
                    0
                } else {
                    item.get("size")
                        .and_then(|v| {
                            v.as_u64()
                                .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
                        })
                        .unwrap_or(0)
                };
                let modified_ms =
                    parse_rfc3339_ms(item.get("modifiedTime").and_then(Value::as_str));
                out.push((id.to_string(), name.to_string(), is_dir, size, modified_ms));
            }
        }
        let next = val
            .get("nextPageToken")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        Ok((out, next))
    }

    fn find_child(&self, parent_id: &str, name: &str) -> Result<Option<(String, bool)>, String> {
        let q = format!(
            "'{}' in parents and name = '{}' and trashed = false",
            escape_gdrive_query(parent_id),
            escape_gdrive_query(name)
        );
        let (items, _) = self.query_files(&q, 10, None)?;
        Ok(items.into_iter().next().map(|(id, _, is_dir, _, _)| (id, is_dir)))
    }

    fn resolve_path(&self, full_rel: &str) -> Result<Option<(String, bool)>, String> {
        let clean = normalize_remote_rel_path(full_rel);
        if clean.is_empty() {
            return Ok(Some((self.root_folder_id.clone(), true)));
        }
        let mut cur_id = self.root_folder_id.clone();
        let mut cur_is_dir = true;
        for seg in clean.split('/') {
            let Some((next_id, is_dir)) = self.find_child(&cur_id, seg)? else {
                return Ok(None);
            };
            cur_id = next_id;
            cur_is_dir = is_dir;
        }
        Ok(Some((cur_id, cur_is_dir)))
    }

    fn ensure_folder_path(&self, full_rel: &str) -> Result<String, String> {
        let clean = normalize_remote_rel_path(full_rel);
        let mut cur_id = self.root_folder_id.clone();
        if clean.is_empty() {
            return Ok(cur_id);
        }
        let create_url = format!("{}/drive/v3/files", self.api_base);
        validate_cloud_url(&create_url, self.allow_loopback)?;
        for seg in clean.split('/') {
            if let Some((existing_id, is_dir)) = self.find_child(&cur_id, seg)? {
                if !is_dir {
                    return Err(format!("Google Drive 路径组件不是文件夹: {seg}"));
                }
                cur_id = existing_id;
                continue;
            }
            let payload = serde_json::to_string(&json!({
                "name": seg,
                "mimeType": GDRIVE_FOLDER_MIME,
                "parents": [cur_id]
            }))
            .map_err(|e| e.to_string())?;
            let val = self.auth.with_token(|token| {
                let auth_hdr = format!("Bearer {token}");
                let resp = self
                    .agent
                    .post(&create_url)
                    .set("Authorization", &auth_hdr)
                    .set("Content-Type", "application/json")
                    .query("supportsAllDrives", "true")
                    .send_string(&payload)
                    .map_err(|e| {
                        map_ureq_cloud_err(e, &format!("Google Drive 创建文件夹失败 ({seg})"))
                    })?;
                read_bounded_json(resp, "Google Drive create folder").map_err(CloudOpError::Other)
            })?;
            cur_id = val
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("Google Drive 创建目录未返回 id ({seg})"))?
                .to_string();
        }
        Ok(cur_id)
    }
}

impl RemoteBackend for GoogleDriveClient {
    fn test_connection(&self, sub_path: &str) -> Result<RemoteTestResult, String> {
        reject_control_chars(sub_path, "Google Drive path")?;
        let full = join_remote_paths(&self.base_path, sub_path);
        let (folder_id, _) = self
            .resolve_path(&full)?
            .ok_or_else(|| format!("Google Drive 目录不存在: {full}"))?;
        let q = format!("'{}' in parents and trashed = false", escape_gdrive_query(&folder_id));
        let (items, _) = self.query_files(&q, 20, None)?;
        Ok(RemoteTestResult {
            ok: true,
            protocol: RemoteProtocol::GoogleDrive,
            summary: format!("Google Drive 连接成功（当前目录 {} 项）", items.len()),
            sample_entries: items.len(),
        })
    }

    fn list_recursive(
        &self,
        sub_path: &str,
        max_depth: Option<usize>,
    ) -> Result<Vec<RemoteEntry>, String> {
        reject_control_chars(sub_path, "Google Drive path")?;
        let full = join_remote_paths(&self.base_path, sub_path);
        let (root_id, _) = self
            .resolve_path(&full)?
            .ok_or_else(|| format!("Google Drive 目录不存在: {full}"))?;
        let eff_max_depth = max_depth
            .map(|m| m.min(DEFAULT_MAX_REMOTE_DEPTH))
            .unwrap_or(DEFAULT_MAX_REMOTE_DEPTH);

        let mut results = Vec::new();
        let mut queue: VecDeque<(String, String, usize)> = VecDeque::new();
        let mut visited_ids: HashSet<String> = HashSet::new();
        visited_ids.insert(root_id.clone());
        queue.push_back((root_id, String::new(), 0));

        while let Some((folder_id, rel_dir, depth)) = queue.pop_front() {
            if depth > eff_max_depth {
                continue;
            }
            let q = format!("'{}' in parents and trashed = false", escape_gdrive_query(&folder_id));
            let mut page_token: Option<String> = None;
            let mut seen_tokens: HashSet<String> = HashSet::new();
            let mut pages = 0usize;
            loop {
                if pages >= MAX_CLOUD_PAGES {
                    break;
                }
                pages += 1;
                let (items, next) = self.query_files(&q, 500, page_token.as_deref())?;
                for (id, name, is_dir, size, modified_ms) in items {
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
                    if is_dir && depth < eff_max_depth && visited_ids.insert(id.clone()) {
                        queue.push_back((id, child_rel, depth + 1));
                    }
                }
                if results.len() >= MAX_REMOTE_ENTRIES {
                    break;
                }
                match next {
                    Some(tok) if seen_tokens.insert(tok.clone()) => page_token = Some(tok),
                    _ => break,
                }
            }
            if results.len() >= MAX_REMOTE_ENTRIES {
                break;
            }
        }
        Ok(results)
    }

    fn read_bytes(&self, full_rel_path: &str) -> Result<Vec<u8>, String> {
        self.read_bytes_from(full_rel_path, 0)
    }

    fn read_bytes_from(&self, full_rel_path: &str, offset: u64) -> Result<Vec<u8>, String> {
        reject_control_chars(full_rel_path, "Google Drive path")?;
        let full = join_remote_paths(&self.base_path, full_rel_path);
        let (file_id, is_dir) = self
            .resolve_path(&full)?
            .ok_or_else(|| format!("Google Drive 文件不存在: {full}"))?;
        if is_dir {
            return Err(format!("Google Drive 目标是文件夹而非文件: {full}"));
        }
        let url = format!(
            "{}/drive/v3/files/{}?alt=media&supportsAllDrives=true",
            self.api_base,
            percent_encode_segment(&file_id)
        );
        validate_cloud_url(&url, self.allow_loopback)?;
        self.auth.with_token(|token| {
            let auth_hdr = format!("Bearer {token}");
            let req = self.agent.get(&url).set("Authorization", &auth_hdr);
            download_with_single_redirect_op(
                &self.agent,
                req,
                offset,
                self.allow_loopback,
                "Google Drive",
            )
        })
    }

    fn write_bytes(&self, full_rel_path: &str, data: &[u8]) -> Result<(), String> {
        reject_control_chars(full_rel_path, "Google Drive path")?;
        let full = join_remote_paths(&self.base_path, full_rel_path);
        if full.is_empty() {
            return Err("Google Drive 上传路径不能为空 / Google Drive file path cannot be empty".into());
        }
        let (parent_rel, file_name) = match full.rsplit_once('/') {
            Some((p, n)) => (p, n),
            None => ("", full.as_str()),
        };
        let parent_id = self.ensure_folder_path(parent_rel)?;

        if let Some((existing_id, is_dir)) = self.find_child(&parent_id, file_name)? {
            if is_dir {
                return Err(format!("Google Drive 同名文件夹已存在: {full}"));
            }
            let url = format!(
                "{}/upload/drive/v3/files/{}?uploadType=media&supportsAllDrives=true",
                self.api_base,
                percent_encode_segment(&existing_id)
            );
            validate_cloud_url(&url, self.allow_loopback)?;
            return self.auth.with_token(|token| {
                let auth_hdr = format!("Bearer {token}");
                self.agent
                    .request("PATCH", &url)
                    .set("Authorization", &auth_hdr)
                    .set("Content-Type", "application/octet-stream")
                    .send_bytes(data)
                    .map_err(|e| {
                        map_ureq_cloud_err(e, &format!("Google Drive 更新文件失败 ({full})"))
                    })?;
                Ok(())
            });
        }

        // Create new file via standard Drive API v3 multipart/related upload
        let boundary = format!("cleardiff_gd_{}", uuid::Uuid::new_v4().simple());
        let meta_json = serde_json::to_string(&json!({
            "name": file_name,
            "parents": [parent_id]
        }))
        .map_err(|e| e.to_string())?;
        let mut body = Vec::with_capacity(meta_json.len() + data.len() + 256);
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(b"Content-Type: application/json; charset=UTF-8\r\n\r\n");
        body.extend_from_slice(meta_json.as_bytes());
        body.extend_from_slice(format!("\r\n--{boundary}\r\n").as_bytes());
        body.extend_from_slice(b"Content-Type: application/octet-stream\r\n\r\n");
        body.extend_from_slice(data);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

        let url = format!(
            "{}/upload/drive/v3/files?uploadType=multipart&supportsAllDrives=true",
            self.api_base
        );
        validate_cloud_url(&url, self.allow_loopback)?;
        let content_type = format!("multipart/related; boundary={boundary}");
        self.auth.with_token(|token| {
            let auth_hdr = format!("Bearer {token}");
            self.agent
                .post(&url)
                .set("Authorization", &auth_hdr)
                .set("Content-Type", &content_type)
                .send_bytes(&body)
                .map_err(|e| {
                    map_ureq_cloud_err(e, &format!("Google Drive 上传新文件失败 ({full})"))
                })?;
            Ok(())
        })
    }

    fn create_dir(&self, full_rel_path: &str) -> Result<(), String> {
        reject_control_chars(full_rel_path, "Google Drive path")?;
        let full = join_remote_paths(&self.base_path, full_rel_path);
        let _ = self.ensure_folder_path(&full)?;
        Ok(())
    }

    fn delete_path(&self, full_rel_path: &str, _is_dir: bool) -> Result<(), String> {
        reject_control_chars(full_rel_path, "Google Drive path")?;
        let full = join_remote_paths(&self.base_path, full_rel_path);
        let (item_id, _) = self
            .resolve_path(&full)?
            .ok_or_else(|| format!("Google Drive 目标不存在: {full}"))?;
        let url = format!(
            "{}/drive/v3/files/{}?supportsAllDrives=true",
            self.api_base,
            percent_encode_segment(&item_id)
        );
        validate_cloud_url(&url, self.allow_loopback)?;
        self.auth.with_token(|token| {
            let auth_hdr = format!("Bearer {token}");
            self.agent
                .delete(&url)
                .set("Authorization", &auth_hdr)
                .call()
                .map_err(|e| map_ureq_cloud_err(e, &format!("Google Drive 删除失败 ({full})")))?;
            Ok(())
        })
    }

    fn supports_byte_resume(&self) -> bool {
        true
    }

    fn rename_entry(&self, old_path: &str, new_path: &str) -> Result<(), String> {
        reject_control_chars(old_path, "Google Drive old_path")?;
        reject_control_chars(new_path, "Google Drive new_path")?;
        let old_full = join_remote_paths(&self.base_path, old_path);
        let new_full = join_remote_paths(&self.base_path, new_path);
        if old_full.is_empty() || new_full.is_empty() {
            return Err(
                "Google Drive 重命名路径不能为空 / Google Drive rename paths cannot be empty".into(),
            );
        }
        if old_full == new_full {
            return Ok(());
        }
        let (item_id, _) = self
            .resolve_path(&old_full)?
            .ok_or_else(|| format!("Google Drive 源文件不存在: {old_full}"))?;
        let (old_parent, _) = old_full.rsplit_once('/').unwrap_or(("", old_full.as_str()));
        let (new_parent, new_name) = new_full.rsplit_once('/').unwrap_or(("", new_full.as_str()));

        let url = format!(
            "{}/drive/v3/files/{}",
            self.api_base,
            percent_encode_segment(&item_id)
        );
        validate_cloud_url(&url, self.allow_loopback)?;
        let add_parent_id = if old_parent != new_parent {
            Some(self.ensure_folder_path(new_parent)?)
        } else {
            None
        };
        let remove_parent_id = if old_parent != new_parent {
            self.resolve_path(old_parent)?.map(|(pid, _)| pid)
        } else {
            None
        };
        let payload = serde_json::to_string(&json!({ "name": new_name }))
            .map_err(|e| e.to_string())?;
        self.auth.with_token(|token| {
            let auth_hdr = format!("Bearer {token}");
            let mut req = self
                .agent
                .request("PATCH", &url)
                .set("Authorization", &auth_hdr)
                .set("Content-Type", "application/json")
                .query("supportsAllDrives", "true");
            if let Some(ref add_pid) = add_parent_id {
                req = req.query("addParents", add_pid);
            }
            if let Some(ref rem_pid) = remove_parent_id {
                req = req.query("removeParents", rem_pid);
            }
            req.send_string(&payload).map_err(|e| {
                map_ureq_cloud_err(
                    e,
                    &format!("Google Drive 重命名失败 ({old_full} -> {new_full})"),
                )
            })?;
            Ok(())
        })
    }

    fn set_mtime(&self, _path: &str, _unix_secs: i64) -> Result<(), String> {
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// 4. Aliyun Drive (OpenAPI Bearer mode + WebDAV Bridge mode)
// ---------------------------------------------------------------------------

fn should_use_webdav_bridge(
    profile: &RemoteProfile,
    secret: &RemoteSecret,
    official_hosts: &[&str],
) -> bool {
    let endpoint = if !profile.api_endpoint.trim().is_empty() {
        profile.api_endpoint.trim()
    } else {
        profile.host.trim()
    };
    if endpoint.is_empty() {
        return false;
    }
    let lower = endpoint.to_ascii_lowercase();
    if lower.contains("/dav") || lower.contains("webdav") {
        return true;
    }
    secret.access_token.trim().is_empty()
        && (!profile.username.trim().is_empty() || !secret.password.is_empty())
        && !official_hosts.iter().any(|h| lower.contains(h))
}

fn make_webdav_bridge_client(
    profile: &RemoteProfile,
    secret: &RemoteSecret,
) -> Result<WebDavClient, String> {
    let mut bridge = profile.clone();
    bridge.protocol = RemoteProtocol::Webdav;
    if !bridge.api_endpoint.trim().is_empty() {
        bridge.host = bridge.api_endpoint.trim().to_string();
    }
    WebDavClient::new(&bridge, secret)
}

struct AliyunOpenApi {
    api_base: String,
    base_path: String,
    auth: CloudTokenManager,
    drive_id: Mutex<Option<String>>,
    allow_loopback: bool,
    agent: ureq::Agent,
}

impl AliyunOpenApi {
    fn post(&self, path: &str, body: &Value, label: &str) -> Result<Value, String> {
        let url = format!("{}{path}", self.api_base);
        validate_cloud_url(&url, self.allow_loopback)?;
        let payload = serde_json::to_string(body).map_err(|e| e.to_string())?;
        self.auth.with_token(|token| {
            let auth_hdr = format!("Bearer {token}");
            let resp = self
                .agent
                .post(&url)
                .set("Authorization", &auth_hdr)
                .set("Content-Type", "application/json")
                .send_string(&payload)
                .map_err(|e| map_ureq_cloud_err(e, &format!("阿里云盘 {label} 失败")))?;
            read_bounded_json(resp, &format!("Aliyun Drive {label}")).map_err(CloudOpError::Other)
        })
    }

    fn resolve_drive_id(&self) -> Result<String, String> {
        if let Ok(guard) = self.drive_id.lock() {
            if let Some(ref id) = *guard {
                return Ok(id.clone());
            }
        }
        let val = self.post("/adrive/v1.0/user/getDriveInfo", &json!({}), "getDriveInfo")?;
        let id = val
            .get("default_drive_id")
            .or_else(|| val.get("resource_drive_id"))
            .or_else(|| val.get("backup_drive_id"))
            .and_then(Value::as_str)
            .ok_or_else(|| "阿里云盘未返回 default_drive_id，请手动配置 driveId".to_string())?
            .to_string();
        if let Ok(mut guard) = self.drive_id.lock() {
            *guard = Some(id.clone());
        }
        Ok(id)
    }

    fn list_children_by_id(
        &self,
        drive_id: &str,
        parent_file_id: &str,
        limit: usize,
        single_page: bool,
    ) -> Result<Vec<CloudIdEntryRow>, String> {
        let mut marker = String::new();
        let mut seen_markers: HashSet<String> = HashSet::new();
        let mut out = Vec::new();
        let mut pages = 0usize;

        loop {
            if pages >= MAX_CLOUD_PAGES {
                break;
            }
            pages += 1;
            let mut body = json!({
                "drive_id": drive_id,
                "parent_file_id": parent_file_id,
                "limit": limit
            });
            if !marker.is_empty() {
                body["marker"] = Value::String(marker.clone());
            }
            let val = self.post("/adrive/v1.0/openFile/list", &body, "openFile/list")?;
            if let Some(items) = val.get("items").and_then(Value::as_array) {
                for item in items {
                    let Some(fid) = item.get("file_id").and_then(Value::as_str) else {
                        continue;
                    };
                    let Some(name) = item.get("name").and_then(Value::as_str) else {
                        continue;
                    };
                    if !is_safe_remote_child_name(name) {
                        continue;
                    }
                    let is_dir = item.get("type").and_then(Value::as_str) == Some("folder");
                    let size = if is_dir {
                        0
                    } else {
                        item.get("size").and_then(Value::as_u64).unwrap_or(0)
                    };
                    let modified_ms =
                        parse_rfc3339_ms(item.get("updated_at").and_then(Value::as_str));
                    out.push((fid.to_string(), name.to_string(), is_dir, size, modified_ms));
                    if out.len() >= MAX_REMOTE_ENTRIES {
                        return Ok(out);
                    }
                }
            }
            if single_page {
                break;
            }
            let next = val
                .get("next_marker")
                .and_then(Value::as_str)
                .unwrap_or("");
            if next.is_empty() || !seen_markers.insert(next.to_string()) {
                break;
            }
            marker = next.to_string();
        }
        Ok(out)
    }

    fn resolve_file_id(
        &self,
        drive_id: &str,
        full_rel: &str,
    ) -> Result<Option<(String, bool)>, String> {
        let clean = normalize_remote_rel_path(full_rel);
        if clean.is_empty() {
            return Ok(Some(("root".to_string(), true)));
        }
        let mut cur_id = "root".to_string();
        let mut cur_is_dir = true;
        for seg in clean.split('/') {
            let children = self.list_children_by_id(drive_id, &cur_id, 100, false)?;
            let Some((fid, _, is_dir, _, _)) = children.into_iter().find(|(_, n, _, _, _)| n == seg)
            else {
                return Ok(None);
            };
            cur_id = fid;
            cur_is_dir = is_dir;
        }
        Ok(Some((cur_id, cur_is_dir)))
    }

    fn ensure_folder_id(&self, drive_id: &str, full_rel: &str) -> Result<String, String> {
        let clean = normalize_remote_rel_path(full_rel);
        let mut cur_id = "root".to_string();
        if clean.is_empty() {
            return Ok(cur_id);
        }
        for seg in clean.split('/') {
            let children = self.list_children_by_id(drive_id, &cur_id, 100, false)?;
            if let Some((fid, _, is_dir, _, _)) =
                children.into_iter().find(|(_, n, _, _, _)| n == seg)
            {
                if !is_dir {
                    return Err(format!("阿里云盘路径组件不是目录: {seg}"));
                }
                cur_id = fid;
                continue;
            }
            let created = self.post(
                "/adrive/v1.0/openFile/create",
                &json!({
                    "drive_id": drive_id,
                    "parent_file_id": cur_id,
                    "name": seg,
                    "type": "folder",
                    "check_name_mode": "refuse"
                }),
                "openFile/create",
            )?;
            cur_id = created
                .get("file_id")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("阿里云盘创建目录未返回 file_id ({seg})"))?
                .to_string();
        }
        Ok(cur_id)
    }
}

enum AliyunMode {
    WebDavBridge(Box<WebDavClient>),
    OpenApi(Box<AliyunOpenApi>),
}

pub struct AliyunDriveClient {
    mode: AliyunMode,
}

impl AliyunDriveClient {
    pub fn new(profile: &RemoteProfile, secret: &RemoteSecret) -> Result<Self, String> {
        if should_use_webdav_bridge(
            profile,
            secret,
            &["openapi.alipan.com", "openapi.aliyundrive.com"],
        ) {
            let dav = make_webdav_bridge_client(profile, secret)?;
            return Ok(Self {
                mode: AliyunMode::WebDavBridge(Box::new(dav)),
            });
        }
        let auth = CloudTokenManager::new(profile, secret, "Aliyun Drive")?;
        let (api_base, allow_loopback) =
            resolve_api_base(profile, "https://openapi.alipan.com")?;
        reject_control_chars(&profile.drive_id, "Aliyun Drive drive_id")?;
        reject_control_chars(&profile.base_path, "Aliyun Drive base_path")?;
        let initial_drive_id = if profile.drive_id.trim().is_empty() {
            None
        } else {
            Some(profile.drive_id.trim().to_string())
        };
        Ok(Self {
            mode: AliyunMode::OpenApi(Box::new(AliyunOpenApi {
                api_base,
                base_path: normalize_remote_rel_path(&profile.base_path),
                auth,
                drive_id: Mutex::new(initial_drive_id),
                allow_loopback,
                agent: build_cloud_agent("ClearDiff-AliyunDrive/1.9"),
            })),
        })
    }

    /// Returns the client's current OAuth token state when operating in OpenAPI mode.
    pub fn current_oauth_tokens(&self) -> Option<CloudOAuthTokenSet> {
        match &self.mode {
            AliyunMode::OpenApi(api) => Some(api.auth.snapshot()),
            AliyunMode::WebDavBridge(_) => None,
        }
    }
}

impl RemoteBackend for AliyunDriveClient {
    fn test_connection(&self, sub_path: &str) -> Result<RemoteTestResult, String> {
        match &self.mode {
            AliyunMode::WebDavBridge(dav) => {
                let mut res = dav.test_connection(sub_path)?;
                res.protocol = RemoteProtocol::AliyunDrive;
                res.summary = format!(
                    "阿里云盘 (WebDAV 桥接) 连接成功（当前目录 {} 项）",
                    res.sample_entries
                );
                Ok(res)
            }
            AliyunMode::OpenApi(api) => {
                reject_control_chars(sub_path, "Aliyun Drive path")?;
                let did = api.resolve_drive_id()?;
                let full = join_remote_paths(&api.base_path, sub_path);
                let (folder_id, _) = api
                    .resolve_file_id(&did, &full)?
                    .ok_or_else(|| format!("阿里云盘目录不存在: {full}"))?;
                let items = api.list_children_by_id(&did, &folder_id, 20, true)?;
                Ok(RemoteTestResult {
                    ok: true,
                    protocol: RemoteProtocol::AliyunDrive,
                    summary: format!("阿里云盘连接成功（当前目录 {} 项）", items.len()),
                    sample_entries: items.len(),
                })
            }
        }
    }

    fn list_recursive(
        &self,
        sub_path: &str,
        max_depth: Option<usize>,
    ) -> Result<Vec<RemoteEntry>, String> {
        match &self.mode {
            AliyunMode::WebDavBridge(dav) => dav.list_recursive(sub_path, max_depth),
            AliyunMode::OpenApi(api) => {
                reject_control_chars(sub_path, "Aliyun Drive path")?;
                let did = api.resolve_drive_id()?;
                let full = join_remote_paths(&api.base_path, sub_path);
                let (root_id, _) = api
                    .resolve_file_id(&did, &full)?
                    .ok_or_else(|| format!("阿里云盘目录不存在: {full}"))?;
                let eff_max_depth = max_depth
                    .map(|m| m.min(DEFAULT_MAX_REMOTE_DEPTH))
                    .unwrap_or(DEFAULT_MAX_REMOTE_DEPTH);

                let mut out = Vec::new();
                let mut queue: VecDeque<(String, String, usize)> = VecDeque::new();
                let mut visited: HashSet<String> = HashSet::new();
                visited.insert(root_id.clone());
                queue.push_back((root_id, String::new(), 0));

                while let Some((fid, rel_dir, depth)) = queue.pop_front() {
                    if depth > eff_max_depth {
                        continue;
                    }
                    let children = api.list_children_by_id(&did, &fid, 100, false)?;
                    for (child_id, name, is_dir, size, modified_ms) in children {
                        if out.len() >= MAX_REMOTE_ENTRIES {
                            break;
                        }
                        let child_rel = if rel_dir.is_empty() {
                            name
                        } else {
                            format!("{rel_dir}/{name}")
                        };
                        out.push(RemoteEntry {
                            rel_path: child_rel.clone(),
                            is_dir,
                            size,
                            modified_ms,
                        });
                        if is_dir && depth < eff_max_depth && visited.insert(child_id.clone()) {
                            queue.push_back((child_id, child_rel, depth + 1));
                        }
                    }
                    if out.len() >= MAX_REMOTE_ENTRIES {
                        break;
                    }
                }
                Ok(out)
            }
        }
    }

    fn read_bytes(&self, full_rel_path: &str) -> Result<Vec<u8>, String> {
        self.read_bytes_from(full_rel_path, 0)
    }

    fn read_bytes_from(&self, full_rel_path: &str, offset: u64) -> Result<Vec<u8>, String> {
        match &self.mode {
            AliyunMode::WebDavBridge(dav) => dav.read_bytes_from(full_rel_path, offset),
            AliyunMode::OpenApi(api) => {
                reject_control_chars(full_rel_path, "Aliyun Drive path")?;
                let did = api.resolve_drive_id()?;
                let full = join_remote_paths(&api.base_path, full_rel_path);
                let (fid, is_dir) = api
                    .resolve_file_id(&did, &full)?
                    .ok_or_else(|| format!("阿里云盘文件不存在: {full}"))?;
                if is_dir {
                    return Err(format!("阿里云盘目标是目录而非文件: {full}"));
                }
                let val = api.post(
                    "/adrive/v1.0/openFile/getDownloadUrl",
                    &json!({ "drive_id": did, "file_id": fid }),
                    "getDownloadUrl",
                )?;
                let dl_url = val
                    .get("url")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "阿里云盘未返回有效下载地址".to_string())?;
                validate_cloud_url(dl_url, api.allow_loopback)?;
                let req = api.agent.get(dl_url);
                download_with_single_redirect(
                    &api.agent,
                    req,
                    offset,
                    api.allow_loopback,
                    "Aliyun Drive",
                )
            }
        }
    }

    fn write_bytes(&self, full_rel_path: &str, data: &[u8]) -> Result<(), String> {
        match &self.mode {
            AliyunMode::WebDavBridge(dav) => dav.write_bytes(full_rel_path, data),
            AliyunMode::OpenApi(api) => {
                reject_control_chars(full_rel_path, "Aliyun Drive path")?;
                let did = api.resolve_drive_id()?;
                let full = join_remote_paths(&api.base_path, full_rel_path);
                if full.is_empty() {
                    return Err("阿里云盘上传路径不能为空".into());
                }
                let (parent_rel, file_name) = match full.rsplit_once('/') {
                    Some((p, n)) => (p, n),
                    None => ("", full.as_str()),
                };
                let parent_id = api.ensure_folder_id(&did, parent_rel)?;
                if let Some((old_id, false)) = api.resolve_file_id(&did, &full)? {
                    let _ = api.post(
                        "/adrive/v1.0/openFile/delete",
                        &json!({ "drive_id": did, "file_id": old_id }),
                        "openFile/delete",
                    );
                }
                let created = api.post(
                    "/adrive/v1.0/openFile/create",
                    &json!({
                        "drive_id": did,
                        "parent_file_id": parent_id,
                        "name": file_name,
                        "type": "file",
                        "check_name_mode": "overwrite",
                        "size": data.len(),
                        "part_info_list": [{ "part_number": 1 }]
                    }),
                    "openFile/create",
                )?;
                let file_id = created
                    .get("file_id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "阿里云盘创建上传任务未返回 file_id".to_string())?;
                let upload_id = created
                    .get("upload_id")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if let Some(upload_url) = created
                    .get("part_info_list")
                    .and_then(Value::as_array)
                    .and_then(|arr| arr.first())
                    .and_then(|p| p.get("upload_url"))
                    .and_then(Value::as_str)
                {
                    validate_cloud_url(upload_url, api.allow_loopback)?;
                    api.agent
                        .put(upload_url)
                        .set("Content-Type", "application/octet-stream")
                        .send_bytes(data)
                        .map_err(|e| format!("阿里云盘上传数据分片失败: {e}"))?;
                }
                if !upload_id.is_empty() {
                    let _ = api.post(
                        "/adrive/v1.0/openFile/complete",
                        &json!({
                            "drive_id": did,
                            "file_id": file_id,
                            "upload_id": upload_id
                        }),
                        "openFile/complete",
                    )?;
                }
                Ok(())
            }
        }
    }

    fn create_dir(&self, full_rel_path: &str) -> Result<(), String> {
        match &self.mode {
            AliyunMode::WebDavBridge(dav) => dav.create_dir(full_rel_path),
            AliyunMode::OpenApi(api) => {
                reject_control_chars(full_rel_path, "Aliyun Drive path")?;
                let did = api.resolve_drive_id()?;
                let full = join_remote_paths(&api.base_path, full_rel_path);
                let _ = api.ensure_folder_id(&did, &full)?;
                Ok(())
            }
        }
    }

    fn delete_path(&self, full_rel_path: &str, is_dir: bool) -> Result<(), String> {
        match &self.mode {
            AliyunMode::WebDavBridge(dav) => dav.delete_path(full_rel_path, is_dir),
            AliyunMode::OpenApi(api) => {
                reject_control_chars(full_rel_path, "Aliyun Drive path")?;
                let did = api.resolve_drive_id()?;
                let full = join_remote_paths(&api.base_path, full_rel_path);
                let (fid, _) = api
                    .resolve_file_id(&did, &full)?
                    .ok_or_else(|| format!("阿里云盘目标不存在: {full}"))?;
                let _ = api.post(
                    "/adrive/v1.0/openFile/delete",
                    &json!({ "drive_id": did, "file_id": fid }),
                    "openFile/delete",
                )?;
                Ok(())
            }
        }
    }

    fn supports_byte_resume(&self) -> bool {
        true
    }

    fn rename_entry(&self, old_path: &str, new_path: &str) -> Result<(), String> {
        match &self.mode {
            AliyunMode::WebDavBridge(dav) => dav.rename_entry(old_path, new_path),
            AliyunMode::OpenApi(api) => {
                reject_control_chars(old_path, "Aliyun Drive old_path")?;
                reject_control_chars(new_path, "Aliyun Drive new_path")?;
                let did = api.resolve_drive_id()?;
                let old_full = join_remote_paths(&api.base_path, old_path);
                let new_full = join_remote_paths(&api.base_path, new_path);
                if old_full.is_empty() || new_full.is_empty() {
                    return Err("阿里云盘重命名路径不能为空".into());
                }
                if old_full == new_full {
                    return Ok(());
                }
                let (fid, _) = api
                    .resolve_file_id(&did, &old_full)?
                    .ok_or_else(|| format!("阿里云盘源文件不存在: {old_full}"))?;
                let (old_parent, _) = old_full.rsplit_once('/').unwrap_or(("", old_full.as_str()));
                let (new_parent, new_name) =
                    new_full.rsplit_once('/').unwrap_or(("", new_full.as_str()));
                if old_parent == new_parent {
                    let _ = api.post(
                        "/adrive/v1.0/openFile/update",
                        &json!({
                            "drive_id": did,
                            "file_id": fid,
                            "name": new_name,
                            "check_name_mode": "refuse"
                        }),
                        "openFile/update",
                    )?;
                } else {
                    let to_parent_id = api.ensure_folder_id(&did, new_parent)?;
                    let _ = api.post(
                        "/adrive/v1.0/openFile/move",
                        &json!({
                            "drive_id": did,
                            "file_id": fid,
                            "to_parent_file_id": to_parent_id,
                            "new_name": new_name,
                            "check_name_mode": "refuse"
                        }),
                        "openFile/move",
                    )?;
                }
                Ok(())
            }
        }
    }

    fn set_mtime(&self, _path: &str, _unix_secs: i64) -> Result<(), String> {
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// 5. Baidu Netdisk (OpenAPI xpan mode + WebDAV Bridge mode)
// ---------------------------------------------------------------------------

struct BaiduOpenApi {
    api_base: String,
    upload_base: String,
    base_path: String,
    auth: CloudTokenManager,
    allow_loopback: bool,
    agent: ureq::Agent,
}

impl BaiduOpenApi {
    fn abs_path(&self, rel: &str) -> String {
        let joined = join_remote_paths(&self.base_path, rel);
        if joined.is_empty() {
            "/".to_string()
        } else {
            format!("/{joined}")
        }
    }

    fn check_errno_op(val: &Value, label: &str) -> Result<(), CloudOpError> {
        let errno = val.get("errno").and_then(Value::as_i64).unwrap_or(0);
        if errno != 0 {
            let msg = val
                .get("errmsg")
                .and_then(Value::as_str)
                .unwrap_or("API error");
            let formatted = format!("百度网盘 {label} 返回错误 (errno={errno}): {msg}");
            if errno == 111 {
                return Err(CloudOpError::Unauthorized(formatted));
            }
            return Err(CloudOpError::Other(formatted));
        }
        Ok(())
    }

    fn list_dir_once(
        &self,
        dir_abs: &str,
        limit: usize,
        single_page: bool,
    ) -> Result<Vec<BaiduEntryRow>, String> {
        let url = format!("{}/rest/2.0/xpan/file", self.api_base);
        validate_cloud_url(&url, self.allow_loopback)?;
        let mut start = 0usize;
        let mut out = Vec::new();
        let mut pages = 0usize;

        loop {
            if pages >= MAX_CLOUD_PAGES {
                break;
            }
            pages += 1;
            let start_s = start.to_string();
            let limit_s = limit.to_string();
            let val = self.auth.with_token(|token| {
                let resp = self
                    .agent
                    .get(&url)
                    .query("method", "list")
                    .query("dir", dir_abs)
                    .query("start", &start_s)
                    .query("limit", &limit_s)
                    .query("access_token", token)
                    .call()
                    .map_err(|e| map_ureq_cloud_err(e, "百度网盘目录列表请求失败"))?;
                let parsed =
                    read_bounded_json(resp, "Baidu Netdisk list").map_err(CloudOpError::Other)?;
                Self::check_errno_op(&parsed, "list")?;
                Ok(parsed)
            })?;
            let items = val
                .get("list")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let page_len = items.len();
            for item in items {
                let fs_id = item.get("fs_id").and_then(Value::as_u64).unwrap_or(0);
                let Some(name) = item.get("server_filename").and_then(Value::as_str) else {
                    continue;
                };
                if !is_safe_remote_child_name(name) {
                    continue;
                }
                let is_dir = item.get("isdir").and_then(Value::as_i64).unwrap_or(0) != 0;
                let size = if is_dir {
                    0
                } else {
                    item.get("size").and_then(Value::as_u64).unwrap_or(0)
                };
                let modified_ms = item
                    .get("server_mtime")
                    .and_then(Value::as_i64)
                    .map(|s| s.saturating_mul(1000))
                    .unwrap_or(0);
                out.push((fs_id, name.to_string(), is_dir, size, modified_ms));
                if out.len() >= MAX_REMOTE_ENTRIES {
                    return Ok(out);
                }
            }
            if single_page || page_len < limit {
                break;
            }
            start += page_len;
        }
        Ok(out)
    }
}

enum BaiduMode {
    WebDavBridge(Box<WebDavClient>),
    OpenApi(Box<BaiduOpenApi>),
}

pub struct BaiduNetdiskClient {
    mode: BaiduMode,
}

impl BaiduNetdiskClient {
    pub fn new(profile: &RemoteProfile, secret: &RemoteSecret) -> Result<Self, String> {
        if should_use_webdav_bridge(profile, secret, &["pan.baidu.com", "pcs.baidu.com"]) {
            let dav = make_webdav_bridge_client(profile, secret)?;
            return Ok(Self {
                mode: BaiduMode::WebDavBridge(Box::new(dav)),
            });
        }
        let auth = CloudTokenManager::new(profile, secret, "Baidu Netdisk")?;
        let has_custom = !profile.api_endpoint.trim().is_empty() || !profile.host.trim().is_empty();
        let (api_base, allow_loopback) = resolve_api_base(profile, "https://pan.baidu.com")?;
        let upload_base = if has_custom {
            api_base.clone()
        } else {
            "https://d.pcs.baidu.com".to_string()
        };
        reject_control_chars(&profile.base_path, "Baidu Netdisk base_path")?;
        Ok(Self {
            mode: BaiduMode::OpenApi(Box::new(BaiduOpenApi {
                api_base,
                upload_base,
                base_path: normalize_remote_rel_path(&profile.base_path),
                auth,
                allow_loopback,
                agent: build_cloud_agent("pan.baidu.com"),
            })),
        })
    }

    /// Returns the client's current OAuth token state when operating in OpenAPI mode.
    pub fn current_oauth_tokens(&self) -> Option<CloudOAuthTokenSet> {
        match &self.mode {
            BaiduMode::OpenApi(api) => Some(api.auth.snapshot()),
            BaiduMode::WebDavBridge(_) => None,
        }
    }
}

impl RemoteBackend for BaiduNetdiskClient {
    fn test_connection(&self, sub_path: &str) -> Result<RemoteTestResult, String> {
        match &self.mode {
            BaiduMode::WebDavBridge(dav) => {
                let mut res = dav.test_connection(sub_path)?;
                res.protocol = RemoteProtocol::BaiduNetdisk;
                res.summary = format!(
                    "百度网盘 (WebDAV 桥接) 连接成功（当前目录 {} 项）",
                    res.sample_entries
                );
                Ok(res)
            }
            BaiduMode::OpenApi(api) => {
                reject_control_chars(sub_path, "Baidu Netdisk path")?;
                let dir_abs = api.abs_path(sub_path);
                let items = api.list_dir_once(&dir_abs, 20, true)?;
                Ok(RemoteTestResult {
                    ok: true,
                    protocol: RemoteProtocol::BaiduNetdisk,
                    summary: format!("百度网盘连接成功（当前目录 {} 项）", items.len()),
                    sample_entries: items.len(),
                })
            }
        }
    }

    fn list_recursive(
        &self,
        sub_path: &str,
        max_depth: Option<usize>,
    ) -> Result<Vec<RemoteEntry>, String> {
        match &self.mode {
            BaiduMode::WebDavBridge(dav) => dav.list_recursive(sub_path, max_depth),
            BaiduMode::OpenApi(api) => {
                reject_control_chars(sub_path, "Baidu Netdisk path")?;
                let root_joined = join_remote_paths(&api.base_path, sub_path);
                let eff_max_depth = max_depth
                    .map(|m| m.min(DEFAULT_MAX_REMOTE_DEPTH))
                    .unwrap_or(DEFAULT_MAX_REMOTE_DEPTH);

                let mut out = Vec::new();
                let mut queue: VecDeque<(String, usize)> = VecDeque::new();
                let mut visited: HashSet<String> = HashSet::new();
                visited.insert(String::new());
                queue.push_back((String::new(), 0));

                while let Some((rel_dir, depth)) = queue.pop_front() {
                    if depth > eff_max_depth {
                        continue;
                    }
                    let joined = join_remote_paths(&root_joined, &rel_dir);
                    let abs_dir = if joined.is_empty() {
                        "/".to_string()
                    } else {
                        format!("/{joined}")
                    };
                    let children = api.list_dir_once(&abs_dir, 1000, false)?;
                    for (_, name, is_dir, size, modified_ms) in children {
                        if out.len() >= MAX_REMOTE_ENTRIES {
                            break;
                        }
                        let child_rel = if rel_dir.is_empty() {
                            name
                        } else {
                            format!("{rel_dir}/{name}")
                        };
                        out.push(RemoteEntry {
                            rel_path: child_rel.clone(),
                            is_dir,
                            size,
                            modified_ms,
                        });
                        if is_dir && depth < eff_max_depth && visited.insert(child_rel.clone()) {
                            queue.push_back((child_rel, depth + 1));
                        }
                    }
                    if out.len() >= MAX_REMOTE_ENTRIES {
                        break;
                    }
                }
                Ok(out)
            }
        }
    }

    fn read_bytes(&self, full_rel_path: &str) -> Result<Vec<u8>, String> {
        self.read_bytes_from(full_rel_path, 0)
    }

    fn read_bytes_from(&self, full_rel_path: &str, offset: u64) -> Result<Vec<u8>, String> {
        match &self.mode {
            BaiduMode::WebDavBridge(dav) => dav.read_bytes_from(full_rel_path, offset),
            BaiduMode::OpenApi(api) => {
                reject_control_chars(full_rel_path, "Baidu Netdisk path")?;
                let full = join_remote_paths(&api.base_path, full_rel_path);
                let (parent_rel, target_name) = match full.rsplit_once('/') {
                    Some((p, n)) => (p, n),
                    None => ("", full.as_str()),
                };
                if target_name.is_empty() {
                    return Err("百度网盘下载文件路径不能为空".into());
                }
                let parent_abs = if parent_rel.is_empty() {
                    "/".to_string()
                } else {
                    format!("/{parent_rel}")
                };
                let siblings = api.list_dir_once(&parent_abs, 1000, false)?;
                let (fs_id, _, is_dir, _, _) = siblings
                    .into_iter()
                    .find(|(_, n, _, _, _)| n == target_name)
                    .ok_or_else(|| format!("百度网盘文件不存在: /{full}"))?;
                if is_dir {
                    return Err(format!("百度网盘目标是目录而非文件: /{full}"));
                }

                let meta_url = format!("{}/rest/2.0/xpan/multimedia", api.api_base);
                validate_cloud_url(&meta_url, api.allow_loopback)?;
                let fsids_param = format!("[{fs_id}]");
                let val = api.auth.with_token(|token| {
                    let resp = api
                        .agent
                        .get(&meta_url)
                        .query("method", "filemetas")
                        .query("fsids", &fsids_param)
                        .query("dlink", "1")
                        .query("access_token", token)
                        .call()
                        .map_err(|e| map_ureq_cloud_err(e, "百度网盘获取下载链接失败"))?;
                    let parsed = read_bounded_json(resp, "Baidu Netdisk filemetas")
                        .map_err(CloudOpError::Other)?;
                    BaiduOpenApi::check_errno_op(&parsed, "filemetas")?;
                    Ok(parsed)
                })?;
                let dlink = val
                    .get("list")
                    .and_then(Value::as_array)
                    .and_then(|arr| arr.first())
                    .and_then(|item| item.get("dlink"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| "百度网盘未返回 dlink 下载地址".to_string())?;
                validate_cloud_url(dlink, api.allow_loopback)?;
                api.auth.with_token(|token| {
                    let req = api.agent.get(dlink).query("access_token", token);
                    download_with_single_redirect_op(
                        &api.agent,
                        req,
                        offset,
                        api.allow_loopback,
                        "Baidu Netdisk",
                    )
                })
            }
        }
    }

    fn write_bytes(&self, full_rel_path: &str, data: &[u8]) -> Result<(), String> {
        match &self.mode {
            BaiduMode::WebDavBridge(dav) => dav.write_bytes(full_rel_path, data),
            BaiduMode::OpenApi(api) => {
                reject_control_chars(full_rel_path, "Baidu Netdisk path")?;
                let abs_path = api.abs_path(full_rel_path);
                if abs_path == "/" {
                    return Err("百度网盘上传路径不能为空".into());
                }

                let chunks: Vec<&[u8]> = if data.is_empty() {
                    vec![data]
                } else {
                    data.chunks(BAIDU_BLOCK_SIZE).collect()
                };
                let block_hashes: Vec<String> = chunks.iter().map(|c| md5_hex(c)).collect();
                let block_list_json =
                    serde_json::to_string(&block_hashes).map_err(|e| e.to_string())?;
                let size_s = data.len().to_string();

                let pre_url = format!("{}/rest/2.0/xpan/file", api.api_base);
                validate_cloud_url(&pre_url, api.allow_loopback)?;
                let pre_val = api.auth.with_token(|token| {
                    let pre_resp = api
                        .agent
                        .post(&pre_url)
                        .query("method", "precreate")
                        .query("access_token", token)
                        .send_form(&[
                            ("path", abs_path.as_str()),
                            ("size", size_s.as_str()),
                            ("isdir", "0"),
                            ("autoinit", "1"),
                            ("rtype", "3"),
                            ("block_list", block_list_json.as_str()),
                        ])
                        .map_err(|e| map_ureq_cloud_err(e, "百度网盘预上传失败"))?;
                    let parsed = read_bounded_json(pre_resp, "Baidu Netdisk precreate")
                        .map_err(CloudOpError::Other)?;
                    BaiduOpenApi::check_errno_op(&parsed, "precreate")?;
                    Ok(parsed)
                })?;
                let upload_id = pre_val
                    .get("uploadid")
                    .and_then(Value::as_str)
                    .unwrap_or("");

                let up_url = format!("{}/rest/2.0/pcs/superfile2", api.upload_base);
                validate_cloud_url(&up_url, api.allow_loopback)?;
                for (part_seq, chunk) in chunks.iter().enumerate() {
                    let seq_s = part_seq.to_string();
                    api.auth.with_token(|token| {
                        api.agent
                            .post(&up_url)
                            .query("method", "upload")
                            .query("type", "tmpfile")
                            .query("path", &abs_path)
                            .query("uploadid", upload_id)
                            .query("partseq", &seq_s)
                            .query("access_token", token)
                            .set("Content-Type", "application/octet-stream")
                            .send_bytes(chunk)
                            .map_err(|e| {
                                map_ureq_cloud_err(e, &format!("百度网盘分片 #{part_seq} 上传失败"))
                            })?;
                        Ok(())
                    })?;
                }

                api.auth.with_token(|token| {
                    let create_resp = api
                        .agent
                        .post(&pre_url)
                        .query("method", "create")
                        .query("access_token", token)
                        .send_form(&[
                            ("path", abs_path.as_str()),
                            ("size", size_s.as_str()),
                            ("isdir", "0"),
                            ("rtype", "3"),
                            ("uploadid", upload_id),
                            ("block_list", block_list_json.as_str()),
                        ])
                        .map_err(|e| map_ureq_cloud_err(e, "百度网盘提交文件失败"))?;
                    let create_val = read_bounded_json(create_resp, "Baidu Netdisk create")
                        .map_err(CloudOpError::Other)?;
                    BaiduOpenApi::check_errno_op(&create_val, "create")
                })
            }
        }
    }

    fn create_dir(&self, full_rel_path: &str) -> Result<(), String> {
        match &self.mode {
            BaiduMode::WebDavBridge(dav) => dav.create_dir(full_rel_path),
            BaiduMode::OpenApi(api) => {
                reject_control_chars(full_rel_path, "Baidu Netdisk path")?;
                let abs_path = api.abs_path(full_rel_path);
                if abs_path == "/" {
                    return Ok(());
                }
                let url = format!("{}/rest/2.0/xpan/file", api.api_base);
                validate_cloud_url(&url, api.allow_loopback)?;
                api.auth.with_token(|token| {
                    let resp = api
                        .agent
                        .post(&url)
                        .query("method", "create")
                        .query("access_token", token)
                        .send_form(&[
                            ("path", abs_path.as_str()),
                            ("isdir", "1"),
                            ("rtype", "0"),
                        ])
                        .map_err(|e| map_ureq_cloud_err(e, "百度网盘创建目录失败"))?;
                    let val = read_bounded_json(resp, "Baidu Netdisk create_dir")
                        .map_err(CloudOpError::Other)?;
                    BaiduOpenApi::check_errno_op(&val, "create_dir")
                })
            }
        }
    }

    fn delete_path(&self, full_rel_path: &str, is_dir: bool) -> Result<(), String> {
        match &self.mode {
            BaiduMode::WebDavBridge(dav) => dav.delete_path(full_rel_path, is_dir),
            BaiduMode::OpenApi(api) => {
                reject_control_chars(full_rel_path, "Baidu Netdisk path")?;
                let abs_path = api.abs_path(full_rel_path);
                if abs_path == "/" {
                    return Err("拒绝删除百度网盘根目录".into());
                }
                let url = format!("{}/rest/2.0/xpan/file", api.api_base);
                validate_cloud_url(&url, api.allow_loopback)?;
                let filelist =
                    serde_json::to_string(&[&abs_path]).map_err(|e| e.to_string())?;
                api.auth.with_token(|token| {
                    let resp = api
                        .agent
                        .post(&url)
                        .query("method", "filemanager")
                        .query("opera", "delete")
                        .query("access_token", token)
                        .send_form(&[("async", "0"), ("filelist", filelist.as_str())])
                        .map_err(|e| map_ureq_cloud_err(e, "百度网盘删除失败"))?;
                    let val = read_bounded_json(resp, "Baidu Netdisk delete")
                        .map_err(CloudOpError::Other)?;
                    BaiduOpenApi::check_errno_op(&val, "delete")
                })
            }
        }
    }

    fn supports_byte_resume(&self) -> bool {
        true
    }

    fn rename_entry(&self, old_path: &str, new_path: &str) -> Result<(), String> {
        match &self.mode {
            BaiduMode::WebDavBridge(dav) => dav.rename_entry(old_path, new_path),
            BaiduMode::OpenApi(api) => {
                reject_control_chars(old_path, "Baidu Netdisk old_path")?;
                reject_control_chars(new_path, "Baidu Netdisk new_path")?;
                let old_abs = api.abs_path(old_path);
                let new_abs = api.abs_path(new_path);
                if old_abs == "/" || new_abs == "/" {
                    return Err("百度网盘重命名路径不能为空".into());
                }
                if old_abs == new_abs {
                    return Ok(());
                }
                let url = format!("{}/rest/2.0/xpan/file", api.api_base);
                validate_cloud_url(&url, api.allow_loopback)?;
                let (old_parent, _) = old_abs.rsplit_once('/').unwrap_or(("", old_abs.as_str()));
                let (new_parent, new_name) =
                    new_abs.rsplit_once('/').unwrap_or(("", new_abs.as_str()));
                let (opera, filelist_val) = if old_parent == new_parent {
                    (
                        "rename",
                        json!([{ "path": old_abs, "newname": new_name }]),
                    )
                } else {
                    let dest_dir = if new_parent.is_empty() {
                        "/"
                    } else {
                        new_parent
                    };
                    (
                        "move",
                        json!([{ "path": old_abs, "dest": dest_dir, "newname": new_name, "ondup": "overwrite" }]),
                    )
                };
                let filelist = serde_json::to_string(&filelist_val).map_err(|e| e.to_string())?;
                api.auth.with_token(|token| {
                    let resp = api
                        .agent
                        .post(&url)
                        .query("method", "filemanager")
                        .query("opera", opera)
                        .query("access_token", token)
                        .send_form(&[("async", "0"), ("filelist", filelist.as_str())])
                        .map_err(|e| map_ureq_cloud_err(e, "百度网盘重命名/移动失败"))?;
                    let val = read_bounded_json(resp, "Baidu Netdisk rename")
                        .map_err(CloudOpError::Other)?;
                    BaiduOpenApi::check_errno_op(&val, opera)
                })
            }
        }
    }

    fn set_mtime(&self, _path: &str, _unix_secs: i64) -> Result<(), String> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    #[test]
    fn validates_cloud_urls_and_blocks_ssrf_and_control_chars() {
        assert!(validate_cloud_url("https://graph.microsoft.com/v1.0/me/drive", false).is_ok());
        assert!(validate_cloud_url("https://api.dropboxapi.com/2/files/list_folder", false).is_ok());
        assert!(validate_cloud_url("http://127.0.0.1:8080/v1.0", true).is_ok());
        assert!(validate_cloud_url("http://127.0.0.1:8080/v1.0", false).is_err());

        for bad in [
            "http://graph.microsoft.com/v1.0",
            "https://169.254.169.254/latest/meta-data/",
            "https://metadata.google.internal/computeMetadata/v1/",
            "https://10.0.0.5/api",
            "https://192.168.1.10/api",
            "https://172.16.0.1/api",
            "https://100.64.0.1/api",
            "https://[::1]/api",
            "https://[::ffff:127.0.0.1]/api",
            "https://[fd00:ec2::254]/latest/meta-data",
            "https://user:pass@graph.microsoft.com/v1.0",
            "file:///etc/passwd",
            "https://graph.microsoft.com/v1.0\r\nX-Injected: 1",
        ] {
            assert!(
                validate_cloud_url(bad, false).is_err(),
                "expected SSRF/security rejection for {bad}"
            );
        }
        // Even with allow_loopback=true, cloud metadata IPs and non-loopback HTTP stay blocked
        assert!(validate_cloud_url("https://169.254.169.254/latest", true).is_err());
        assert!(validate_cloud_url("http://192.168.1.2/dav", true).is_err());
    }

    #[test]
    fn encodes_dropbox_api_arg_as_pure_ascii() {
        let arg = encode_dropbox_api_arg(&json!({ "path": "/文档/报告.txt" })).unwrap();
        assert!(arg.is_ascii());
        assert!(arg.contains("\\u6587\\u6863"));
        let decoded: Value = serde_json::from_str(&arg).unwrap();
        assert_eq!(decoded["path"], "/文档/报告.txt");
    }

    #[test]
    fn md5_hex_matches_rfc1321_test_vectors() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            md5_hex(b"message digest"),
            "f96b697d7cb7938d525a2f31aaf161d0"
        );
    }

    #[test]
    fn onedrive_client_lists_downloads_with_redirect_and_range_uploads_and_deletes() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://{addr}");
        let srv_base = base_url.clone();

        std::thread::spawn(move || {
            for stream in listener.incoming().take(7).flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                if reader.read_line(&mut first).is_err() {
                    continue;
                }
                let parts: Vec<&str> = first.split_whitespace().collect();
                if parts.len() < 2 {
                    continue;
                }
                let method = parts[0];
                let target = parts[1];
                let mut content_len = 0usize;
                let mut range_hdr = String::new();
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" || h == "\n" {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':') {
                        if k.eq_ignore_ascii_case("Content-Length") {
                            content_len = v.trim().parse().unwrap_or(0);
                        } else if k.eq_ignore_ascii_case("Range") {
                            range_hdr = v.trim().to_string();
                        }
                    }
                }
                if content_len > 0 {
                    let mut body = vec![0u8; content_len];
                    let _ = reader.read_exact(&mut body);
                }
                let mut sock = stream;
                if method == "GET" && target.contains("/children") {
                    let json = r#"{"value":[{"name":"hello.txt","size":11,"lastModifiedDateTime":"2026-12-13T10:00:00Z"}]}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        json.len(),
                        json
                    );
                    let _ = sock.write_all(resp.as_bytes());
                } else if method == "GET" && target.contains(":/content") {
                    let loc = format!("{srv_base}/cdn/hello.txt");
                    let resp = format!(
                        "HTTP/1.1 302 Found\r\nLocation: {loc}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    let _ = sock.write_all(resp.as_bytes());
                } else if method == "GET" && target == "/cdn/hello.txt" {
                    let payload = b"Hello World";
                    if range_hdr == "bytes=6-" {
                        let slice = &payload[6..];
                        let hdr = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            slice.len()
                        );
                        let _ = sock.write_all(hdr.as_bytes());
                        let _ = sock.write_all(slice);
                    } else {
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            payload.len()
                        );
                        let _ = sock.write_all(hdr.as_bytes());
                        let _ = sock.write_all(payload);
                    }
                } else if method == "PUT" || method == "PATCH" {
                    let _ = sock.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                    );
                } else if method == "DELETE" {
                    let _ = sock.write_all(
                        b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
            }
        });

        let profile = RemoteProfile {
            id: "od1".into(),
            name: "Mock OneDrive".into(),
            protocol: RemoteProtocol::OneDrive,
            api_endpoint: base_url,
            use_tls: false,
            ..Default::default()
        };
        let secret = RemoteSecret {
            access_token: "test-token".into(),
            ..Default::default()
        };
        let client = OneDriveClient::new(&profile, &secret).unwrap();

        let entries = client.list_recursive("", None).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].rel_path, "hello.txt");
        assert_eq!(entries[0].size, 11);

        assert_eq!(client.read_bytes_from("hello.txt", 6).unwrap(), b"World");
        client.write_bytes("new.txt", b"data").unwrap();
        client.rename_entry("new.txt", "renamed.txt").unwrap();
        client.delete_path("renamed.txt", false).unwrap();
    }

    #[test]
    fn dropbox_client_works_against_mock_server() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://{addr}");

        std::thread::spawn(move || {
            for stream in listener.incoming().take(5).flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                if reader.read_line(&mut first).is_err() {
                    continue;
                }
                let parts: Vec<&str> = first.split_whitespace().collect();
                if parts.len() < 2 {
                    continue;
                }
                let target = parts[1];
                let mut content_len = 0usize;
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" || h == "\n" {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':') {
                        if k.eq_ignore_ascii_case("Content-Length") {
                            content_len = v.trim().parse().unwrap_or(0);
                        }
                    }
                }
                if content_len > 0 {
                    let mut body = vec![0u8; content_len];
                    let _ = reader.read_exact(&mut body);
                }
                let mut sock = stream;
                if target.ends_with("/files/list_folder") {
                    let json = r#"{"entries":[{"path_display":"/sync/a.txt",".tag":"file","size":4,"server_modified":"2026-12-13T10:00:00Z"}],"has_more":false,"cursor":"c1"}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        json.len(),
                        json
                    );
                    let _ = sock.write_all(resp.as_bytes());
                } else if target.ends_with("/files/download") {
                    let _ = sock.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nabcd",
                    );
                } else {
                    let _ = sock.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                    );
                }
            }
        });

        let profile = RemoteProfile {
            id: "dbx1".into(),
            name: "Mock Dropbox".into(),
            protocol: RemoteProtocol::Dropbox,
            api_endpoint: base_url,
            base_path: "sync".into(),
            use_tls: false,
            ..Default::default()
        };
        let secret = RemoteSecret {
            access_token: "dbx-token".into(),
            ..Default::default()
        };
        let client = DropboxClient::new(&profile, &secret).unwrap();

        let entries = client.list_recursive("", None).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].rel_path, "a.txt");
        assert_eq!(client.read_bytes("a.txt").unwrap(), b"abcd");
        client.write_bytes("b.txt", b"xyz").unwrap();
        client.rename_entry("b.txt", "c.txt").unwrap();
        client.delete_path("c.txt", false).unwrap();
    }

    #[test]
    fn aliyun_and_baidu_webdav_bridge_detection_works() {
        let dav_profile = RemoteProfile {
            protocol: RemoteProtocol::AliyunDrive,
            api_endpoint: "http://127.0.0.1:5244/dav".into(),
            username: "admin".into(),
            use_tls: false,
            ..Default::default()
        };
        let secret = RemoteSecret {
            password: "secret".into(),
            ..Default::default()
        };
        assert!(should_use_webdav_bridge(
            &dav_profile,
            &secret,
            &["openapi.alipan.com"]
        ));

        let openapi_profile = RemoteProfile {
            protocol: RemoteProtocol::BaiduNetdisk,
            ..Default::default()
        };
        let token_secret = RemoteSecret {
            access_token: "baidu-token".into(),
            ..Default::default()
        };
        assert!(!should_use_webdav_bridge(
            &openapi_profile,
            &token_secret,
            &["pan.baidu.com"]
        ));
    }

    #[test]
    fn google_drive_client_lists_downloads_uploads_and_deletes_against_mock_server() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://{addr}");

        std::thread::spawn(move || {
            for stream in listener.incoming().take(8).flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                if reader.read_line(&mut first).is_err() {
                    continue;
                }
                let parts: Vec<&str> = first.split_whitespace().collect();
                if parts.len() < 2 {
                    continue;
                }
                let (method, target) = (parts[0], parts[1]);
                let mut clen = 0usize;
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" || h == "\n" {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':') {
                        if k.eq_ignore_ascii_case("Content-Length") {
                            clen = v.trim().parse().unwrap_or(0);
                        }
                    }
                }
                if clen > 0 {
                    let mut body = vec![0u8; clen];
                    let _ = reader.read_exact(&mut body);
                }
                let mut sock = stream;
                if method == "GET" && target.contains("alt=media") {
                    let _ = sock.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\nConnection: close\r\n\r\ngdrive-ok",
                    );
                } else if method == "GET" && target.contains("new.txt") {
                    let json = r#"{"files":[]}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        json.len(),
                        json
                    );
                    let _ = sock.write_all(resp.as_bytes());
                } else if method == "GET" && target.starts_with("/drive/v3/files") {
                    let json = r#"{"files":[{"id":"f1","name":"doc.txt","mimeType":"text/plain","size":"9","modifiedTime":"2026-12-13T10:00:00Z"}]}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        json.len(),
                        json
                    );
                    let _ = sock.write_all(resp.as_bytes());
                } else if method == "POST" {
                    let json = r#"{"id":"f2"}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        json.len(),
                        json
                    );
                    let _ = sock.write_all(resp.as_bytes());
                } else if method == "DELETE" {
                    let _ = sock.write_all(
                        b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
            }
        });

        let profile = RemoteProfile {
            id: "gd1".into(),
            name: "Mock Google Drive".into(),
            protocol: RemoteProtocol::GoogleDrive,
            api_endpoint: base_url,
            use_tls: false,
            ..Default::default()
        };
        let secret = RemoteSecret {
            access_token: "gd-token".into(),
            ..Default::default()
        };
        let client = GoogleDriveClient::new(&profile, &secret).unwrap();

        let entries = client.list_recursive("", None).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].rel_path, "doc.txt");
        assert_eq!(client.read_bytes("doc.txt").unwrap(), b"gdrive-ok");
        client.write_bytes("new.txt", b"hello").unwrap();
        client.delete_path("doc.txt", false).unwrap();
    }

    #[test]
    fn onedrive_silent_refresh_retries_once_on_http_401() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://{addr}");

        std::thread::spawn(move || {
            for stream in listener.incoming().take(4).flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                if reader.read_line(&mut first).is_err() {
                    continue;
                }
                let parts: Vec<&str> = first.split_whitespace().collect();
                if parts.len() < 2 {
                    continue;
                }
                let (method, target) = (parts[0], parts[1]);
                let mut content_len = 0usize;
                let mut auth_hdr = String::new();
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" || h == "\n" {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':') {
                        if k.eq_ignore_ascii_case("Content-Length") {
                            content_len = v.trim().parse().unwrap_or(0);
                        } else if k.eq_ignore_ascii_case("Authorization") {
                            auth_hdr = v.trim().to_string();
                        }
                    }
                }
                if content_len > 0 {
                    let mut body = vec![0u8; content_len];
                    let _ = reader.read_exact(&mut body);
                }
                let mut sock = stream;
                if method == "POST" && target == "/oauth/token" {
                    let json = r#"{"access_token":"fresh-od-token","refresh_token":"rotated-od-refresh","expires_in":3600,"token_type":"Bearer"}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        json.len(),
                        json
                    );
                    let _ = sock.write_all(resp.as_bytes());
                } else if auth_hdr != "Bearer fresh-od-token" {
                    let _ = sock.write_all(
                        b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                } else {
                    let json = r#"{"value":[{"name":"after_refresh.txt","size":5,"lastModifiedDateTime":"2026-12-28T10:00:00Z"}]}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        json.len(),
                        json
                    );
                    let _ = sock.write_all(resp.as_bytes());
                }
            }
        });

        let profile = RemoteProfile {
            id: "od-refresh".into(),
            name: "OneDrive AutoRefresh".into(),
            protocol: RemoteProtocol::OneDrive,
            api_endpoint: base_url.clone(),
            oauth_client_id: "od-client-id".into(),
            use_tls: false,
            ..Default::default()
        };
        let secret = RemoteSecret {
            access_token: "stale-od-token".into(),
            refresh_token: "initial-od-refresh".into(),
            oauth_token_endpoint: format!("{base_url}/oauth/token"),
            ..Default::default()
        };

        let client = OneDriveClient::new(&profile, &secret).unwrap();
        let entries = client.list_recursive("", None).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].rel_path, "after_refresh.txt");

        let snap = client.current_oauth_tokens();
        assert_eq!(snap.access_token, "fresh-od-token");
        assert_eq!(snap.refresh_token.as_deref(), Some("rotated-od-refresh"));
        assert!(snap.expires_at_ms.unwrap() > now_epoch_ms());
    }

    #[test]
    fn dropbox_proactive_silent_refresh_triggers_within_60s_of_expiry() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://{addr}");

        std::thread::spawn(move || {
            for stream in listener.incoming().take(3).flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                if reader.read_line(&mut first).is_err() {
                    continue;
                }
                let parts: Vec<&str> = first.split_whitespace().collect();
                if parts.len() < 2 {
                    continue;
                }
                let target = parts[1];
                let mut content_len = 0usize;
                let mut auth_hdr = String::new();
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" || h == "\n" {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':') {
                        if k.eq_ignore_ascii_case("Content-Length") {
                            content_len = v.trim().parse().unwrap_or(0);
                        } else if k.eq_ignore_ascii_case("Authorization") {
                            auth_hdr = v.trim().to_string();
                        }
                    }
                }
                if content_len > 0 {
                    let mut body = vec![0u8; content_len];
                    let _ = reader.read_exact(&mut body);
                }
                let mut sock = stream;
                if target == "/oauth2/token" {
                    let json = r#"{"access_token":"proactive-dbx-token","expires_in":7200,"token_type":"bearer"}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        json.len(),
                        json
                    );
                    let _ = sock.write_all(resp.as_bytes());
                } else if target.ends_with("/files/list_folder")
                    && auth_hdr == "Bearer proactive-dbx-token"
                {
                    let json = r#"{"entries":[{"path_display":"/proactive.txt",".tag":"file","size":3,"server_modified":"2026-12-28T10:00:00Z"}],"has_more":false}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        json.len(),
                        json
                    );
                    let _ = sock.write_all(resp.as_bytes());
                } else {
                    let _ = sock.write_all(
                        b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
            }
        });

        let profile = RemoteProfile {
            id: "dbx-proactive".into(),
            name: "Dropbox Proactive".into(),
            protocol: RemoteProtocol::Dropbox,
            api_endpoint: base_url.clone(),
            use_tls: false,
            ..Default::default()
        };
        let secret = RemoteSecret {
            access_token: "expiring-soon-token".into(),
            refresh_token: "dbx-ref-1".into(),
            token_expires_at_ms: Some(now_epoch_ms().saturating_add(15_000)),
            oauth_client_id: "dbx-cid-1".into(),
            oauth_client_secret: "dbx-secret-1".into(),
            oauth_token_endpoint: format!("{base_url}/oauth2/token"),
            ..Default::default()
        };

        let client = DropboxClient::new(&profile, &secret).unwrap();
        let res = client.test_connection("").unwrap();
        assert!(res.ok);
        assert_eq!(res.sample_entries, 1);
        assert_eq!(
            client.current_oauth_tokens().access_token,
            "proactive-dbx-token"
        );
    }

    #[test]
    fn baidu_silent_refresh_retries_on_errno_111() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://{addr}");

        std::thread::spawn(move || {
            for stream in listener.incoming().take(4).flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                if reader.read_line(&mut first).is_err() {
                    continue;
                }
                let parts: Vec<&str> = first.split_whitespace().collect();
                if parts.len() < 2 {
                    continue;
                }
                let (method, target) = (parts[0], parts[1]);
                let mut content_len = 0usize;
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" || h == "\n" {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':') {
                        if k.eq_ignore_ascii_case("Content-Length") {
                            content_len = v.trim().parse().unwrap_or(0);
                        }
                    }
                }
                if content_len > 0 {
                    let mut body = vec![0u8; content_len];
                    let _ = reader.read_exact(&mut body);
                }
                let mut sock = stream;
                if method == "POST" && target == "/oauth/2.0/token" {
                    let json = r#"{"access_token":"fresh-bd-token","refresh_token":"fresh-bd-ref","expires_in":2592000}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        json.len(),
                        json
                    );
                    let _ = sock.write_all(resp.as_bytes());
                } else if target.contains("access_token=fresh-bd-token") {
                    let json = r#"{"errno":0,"list":[{"fs_id":101,"server_filename":"synced.txt","isdir":0,"size":12,"server_mtime":1735380000}]}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        json.len(),
                        json
                    );
                    let _ = sock.write_all(resp.as_bytes());
                } else {
                    let json = r#"{"errno":111,"errmsg":"Access token expired"}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        json.len(),
                        json
                    );
                    let _ = sock.write_all(resp.as_bytes());
                }
            }
        });

        let profile = RemoteProfile {
            id: "bd-refresh".into(),
            name: "Baidu Refresh".into(),
            protocol: RemoteProtocol::BaiduNetdisk,
            api_endpoint: base_url.clone(),
            oauth_client_id: "bd-app-key".into(),
            use_tls: false,
            ..Default::default()
        };
        let secret = RemoteSecret {
            access_token: "expired-bd-token".into(),
            refresh_token: "old-bd-ref".into(),
            oauth_client_secret: "bd-secret-key".into(),
            oauth_token_endpoint: format!("{base_url}/oauth/2.0/token"),
            ..Default::default()
        };

        let client = BaiduNetdiskClient::new(&profile, &secret).unwrap();
        let entries = client.list_recursive("", None).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].rel_path, "synced.txt");
        assert_eq!(
            client.current_oauth_tokens().unwrap().access_token,
            "fresh-bd-token"
        );
    }
}
