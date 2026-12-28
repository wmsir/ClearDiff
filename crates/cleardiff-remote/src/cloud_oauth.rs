//! Local loopback OAuth 2.0 PKCE (RFC 7636) authorization & silent token refresh
//! for all 5 ClearDiff cloud storage drives:
//! - OneDrive (Microsoft Identity Platform v2.0)
//! - Dropbox (OAuth 2.0 with offline refresh tokens)
//! - Google Drive (Google OAuth 2.0)
//! - Aliyun Drive (OpenAPI OAuth 2.0)
//! - Baidu Netdisk (OpenAPI OAuth 2.0)

use std::fmt;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::cloud::{is_loopback_url, validate_cloud_url};
use crate::types::{reject_control_chars, RemoteProtocol, RemoteSecret};
use crate::webdav::percent_encode_segment;

/// Default timeout (in seconds) waiting for the browser OAuth loopback redirect.
pub const DEFAULT_OAUTH_TIMEOUT_SECS: u64 = 180;
/// Proactive silent token refresh lead window (60 seconds before expiry).
pub const OAUTH_REFRESH_LEAD_MS: i64 = 60_000;

const MAX_OAUTH_TOKEN_JSON_BYTES: u64 = 1024 * 1024;
const MAX_OAUTH_ERR_BODY_BYTES: u64 = 64 * 1024;
const MAX_CALLBACK_REQ_LINE_BYTES: usize = 8192;
const MAX_SPURIOUS_LOOPBACK_REQUESTS: usize = 32;

/// RFC 7636 PKCE verifier/challenge pair plus CSRF protection `state` nonce.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PkcePair {
    pub code_verifier: String,
    pub code_challenge: String,
    pub code_challenge_method: String,
    pub state: String,
}

/// Provider-specific OAuth 2.0 authorization & token endpoint metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudOAuthEndpoints {
    pub authorize_url: String,
    pub token_url: String,
    pub default_scopes: Vec<String>,
}

fn default_bearer_token_type() -> String {
    "Bearer".to_string()
}

/// Token payload returned by OAuth 2.0 code exchange or refresh token renewal.
/// Custom `Debug` redacts `access_token` and `refresh_token`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudOAuthTokenSet {
    pub access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<i64>,
    #[serde(default = "default_bearer_token_type")]
    pub token_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
}

impl CloudOAuthTokenSet {
    /// Applies this token set onto a [`RemoteSecret`] without wiping an existing `refresh_token`
    /// when the provider did not rotate it.
    pub fn apply_to_secret(&self, secret: &mut RemoteSecret) {
        secret.access_token = self.access_token.clone();
        if let Some(rt) = self
            .refresh_token
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            secret.refresh_token = rt.to_string();
        }
        if self.expires_at_ms.is_some() {
            secret.token_expires_at_ms = self.expires_at_ms;
        }
    }
}

impl fmt::Debug for CloudOAuthTokenSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CloudOAuthTokenSet")
            .field(
                "access_token",
                &if self.access_token.is_empty() {
                    ""
                } else {
                    "[REDACTED]"
                },
            )
            .field(
                "refresh_token",
                &self
                    .refresh_token
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .map(|_| "[REDACTED]"),
            )
            .field("expires_at_ms", &self.expires_at_ms)
            .field("token_type", &self.token_type)
            .field("scope", &self.scope)
            .finish()
    }
}

/// Input parameters for [`start_cloud_oauth_loopback_flow`].
/// Custom `Debug` redacts `client_secret`.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudOAuthStartRequest {
    #[serde(alias = "protocol")]
    pub provider: RemoteProtocol,
    pub client_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
    #[serde(default)]
    pub scopes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authorize_endpoint_override: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_endpoint_override: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callback_path: Option<String>,
}

impl fmt::Debug for CloudOAuthStartRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CloudOAuthStartRequest")
            .field("provider", &self.provider)
            .field("client_id", &self.client_id)
            .field(
                "client_secret",
                &self
                    .client_secret
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .map(|_| "[REDACTED]"),
            )
            .field("scopes", &self.scopes)
            .field("timeout_secs", &self.timeout_secs)
            .field(
                "authorize_endpoint_override",
                &self.authorize_endpoint_override,
            )
            .field("token_endpoint_override", &self.token_endpoint_override)
            .field("callback_path", &self.callback_path)
            .finish()
    }
}

/// Returns current Unix timestamp in milliseconds.
pub(crate) fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Constant-time byte-slice comparison for OAuth `state` verification.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = (a.len() ^ b.len()) as u64;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= u64::from(x ^ y);
    }
    diff == 0
}

/// Computes the RFC 7636 `S256` code challenge (`BASE64URL-ENCODE(SHA256(ASCII(verifier)))`).
pub fn compute_pkce_s256_challenge(code_verifier: &str) -> String {
    let digest = Sha256::digest(code_verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

fn csprng_sha256_block(domain: &[u8]) -> [u8; 32] {
    let u1 = Uuid::new_v4();
    let u2 = Uuid::new_v4();
    let mut hasher = Sha256::new();
    hasher.update(domain);
    hasher.update(u1.as_bytes());
    hasher.update(u2.as_bytes());
    hasher.finalize().into()
}

/// Generates a fresh RFC 7636 PKCE (`S256`) verifier/challenge pair and a 256-bit random `state`.
pub fn generate_pkce_pair() -> PkcePair {
    let b1 = csprng_sha256_block(b"cleardiff-pkce-v1");
    let b2 = csprng_sha256_block(b"cleardiff-pkce-v2");
    let mut verifier_raw = [0u8; 48];
    verifier_raw[..32].copy_from_slice(&b1);
    verifier_raw[32..].copy_from_slice(&b2[..16]);

    let code_verifier = URL_SAFE_NO_PAD.encode(verifier_raw);
    let code_challenge = compute_pkce_s256_challenge(&code_verifier);
    let state_raw = csprng_sha256_block(b"cleardiff-oauth-state");
    let state = URL_SAFE_NO_PAD.encode(state_raw);

    PkcePair {
        code_verifier,
        code_challenge,
        code_challenge_method: "S256".to_string(),
        state,
    }
}

/// Returns default OAuth 2.0 authorize URL, token URL, and scopes for each supported cloud drive.
pub fn default_cloud_oauth_endpoints(
    provider: RemoteProtocol,
) -> Result<CloudOAuthEndpoints, String> {
    match provider {
        RemoteProtocol::OneDrive => Ok(CloudOAuthEndpoints {
            authorize_url: "https://login.microsoftonline.com/common/oauth2/v2.0/authorize".into(),
            token_url: "https://login.microsoftonline.com/common/oauth2/v2.0/token".into(),
            default_scopes: vec![
                "Files.ReadWrite.All".into(),
                "offline_access".into(),
                "User.Read".into(),
            ],
        }),
        RemoteProtocol::Dropbox => Ok(CloudOAuthEndpoints {
            authorize_url: "https://www.dropbox.com/oauth2/authorize".into(),
            token_url: "https://api.dropboxapi.com/oauth2/token".into(),
            default_scopes: vec![
                "files.metadata.read".into(),
                "files.content.read".into(),
                "files.content.write".into(),
            ],
        }),
        RemoteProtocol::GoogleDrive => Ok(CloudOAuthEndpoints {
            authorize_url: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            token_url: "https://oauth2.googleapis.com/token".into(),
            default_scopes: vec!["https://www.googleapis.com/auth/drive".into()],
        }),
        RemoteProtocol::AliyunDrive => Ok(CloudOAuthEndpoints {
            authorize_url: "https://openapi.alipan.com/oauth/authorize".into(),
            token_url: "https://openapi.alipan.com/oauth/access_token".into(),
            default_scopes: vec![
                "user:base".into(),
                "file:all:read".into(),
                "file:all:write".into(),
            ],
        }),
        RemoteProtocol::BaiduNetdisk => Ok(CloudOAuthEndpoints {
            authorize_url: "https://openapi.baidu.com/oauth/2.0/authorize".into(),
            token_url: "https://openapi.baidu.com/oauth/2.0/token".into(),
            default_scopes: vec!["basic".into(), "netdisk".into()],
        }),
        other => Err(format!(
            "协议 {} 不支持云盘 OAuth 2.0 授权 / Protocol {} does not support cloud OAuth 2.0",
            other.label(),
            other.label()
        )),
    }
}

fn build_authorize_url_with_base(
    provider: RemoteProtocol,
    authorize_base: &str,
    client_id: &str,
    redirect_uri: &str,
    scopes: &[String],
    code_challenge: &str,
    state: &str,
) -> Result<String, String> {
    let defaults = default_cloud_oauth_endpoints(provider)?;
    let cid = client_id.trim();
    let redir = redirect_uri.trim();
    let challenge = code_challenge.trim();
    let st = state.trim();

    if cid.is_empty() {
        return Err("OAuth client_id 不能为空 / OAuth client_id cannot be empty".into());
    }
    if redir.is_empty() {
        return Err("OAuth redirect_uri 不能为空 / OAuth redirect_uri cannot be empty".into());
    }
    if challenge.is_empty() {
        return Err("PKCE code_challenge 不能为空 / PKCE code_challenge cannot be empty".into());
    }
    if st.is_empty() {
        return Err("OAuth state 不能为空 / OAuth state cannot be empty".into());
    }
    reject_control_chars(authorize_base, "OAuth authorize_url")?;
    reject_control_chars(cid, "OAuth client_id")?;
    reject_control_chars(redir, "OAuth redirect_uri")?;
    reject_control_chars(challenge, "OAuth code_challenge")?;
    reject_control_chars(st, "OAuth state")?;

    let eff_scopes: Vec<&str> = if scopes.is_empty() {
        defaults.default_scopes.iter().map(String::as_str).collect()
    } else {
        scopes
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect()
    };
    for sc in &eff_scopes {
        reject_control_chars(sc, "OAuth scope")?;
    }
    let scope_sep = match provider {
        RemoteProtocol::AliyunDrive => ",",
        _ => " ",
    };
    let scope_joined = eff_scopes.join(scope_sep);

    let mut params: Vec<(&str, &str)> = vec![
        ("response_type", "code"),
        ("client_id", cid),
        ("redirect_uri", redir),
    ];
    if !scope_joined.is_empty() {
        params.push(("scope", &scope_joined));
    }
    params.push(("state", st));
    params.push(("code_challenge", challenge));
    params.push(("code_challenge_method", "S256"));

    match provider {
        RemoteProtocol::Dropbox => {
            params.push(("token_access_type", "offline"));
        }
        RemoteProtocol::GoogleDrive => {
            params.push(("access_type", "offline"));
            params.push(("prompt", "consent"));
        }
        RemoteProtocol::OneDrive
        | RemoteProtocol::AliyunDrive
        | RemoteProtocol::BaiduNetdisk => {}
        _ => {}
    }

    let query = params
        .iter()
        .map(|(k, v)| format!("{k}={}", percent_encode_segment(v)))
        .collect::<Vec<_>>()
        .join("&");
    let joiner = if authorize_base.contains('?') { '&' } else { '?' };
    Ok(format!("{authorize_base}{joiner}{query}"))
}

/// Builds the exact OAuth 2.0 PKCE (`S256`) authorization URL for any of the 5 cloud drive providers.
pub fn build_cloud_oauth_authorize_url(
    provider: RemoteProtocol,
    client_id: &str,
    redirect_uri: &str,
    scopes: &[String],
    code_challenge: &str,
    state: &str,
) -> Result<String, String> {
    let endpoints = default_cloud_oauth_endpoints(provider)?;
    build_authorize_url_with_base(
        provider,
        &endpoints.authorize_url,
        client_id,
        redirect_uri,
        scopes,
        code_challenge,
        state,
    )
}

fn build_oauth_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .redirects(0)
        .timeout_connect(Duration::from_secs(12))
        .timeout_read(Duration::from_secs(30))
        .timeout_write(Duration::from_secs(30))
        .user_agent("ClearDiff-OAuth/1.9")
        .build()
}

fn resolve_token_endpoint(
    provider: RemoteProtocol,
    token_endpoint_override: Option<&str>,
) -> Result<String, String> {
    let endpoints = default_cloud_oauth_endpoints(provider)?;
    let url = match token_endpoint_override.map(str::trim).filter(|s| !s.is_empty()) {
        Some(custom) => custom.to_string(),
        None => endpoints.token_url,
    };
    let allow_loopback = is_loopback_url(&url);
    validate_cloud_url(&url, allow_loopback)?;
    Ok(url)
}

fn read_oauth_response_json(
    resp: ureq::Response,
    label: &str,
) -> Result<Value, String> {
    let mut buf = Vec::new();
    resp.into_reader()
        .take(MAX_OAUTH_TOKEN_JSON_BYTES.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| format!("读取 {label} 响应失败: {e}"))?;
    if buf.len() as u64 > MAX_OAUTH_TOKEN_JSON_BYTES {
        return Err(format!("{label} 响应体积超出 1 MB 限制"));
    }
    serde_json::from_slice(&buf).map_err(|e| format!("解析 {label} JSON 失败: {e}"))
}

fn format_oauth_http_error(err: ureq::Error, label: &str) -> String {
    match err {
        ureq::Error::Status(status, resp) => {
            let mut body = Vec::new();
            let _ = resp
                .into_reader()
                .take(MAX_OAUTH_ERR_BODY_BYTES)
                .read_to_end(&mut body);
            if let Ok(val) = serde_json::from_slice::<Value>(&body) {
                let code = val
                    .get("error")
                    .or_else(|| val.get("code"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let desc = val
                    .get("error_description")
                    .or_else(|| val.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if !code.is_empty() || !desc.is_empty() {
                    return format!("{label} 失败 (HTTP {status}: {code} {desc})");
                }
            }
            format!("{label} 失败 (HTTP {status})")
        }
        other => format!("{label} 请求失败: {other}"),
    }
}

fn parse_oauth_token_set(
    val: &Value,
    fallback_refresh_token: Option<&str>,
    label: &str,
) -> Result<CloudOAuthTokenSet, String> {
    if let Some(err_code) = val
        .get("error")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        let desc = val
            .get("error_description")
            .or_else(|| val.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("");
        return Err(format!("{label} 返回错误 ({err_code}): {desc}"));
    }

    let access_token = val
        .get("access_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("{label} 响应缺少 access_token"))?;
    reject_control_chars(access_token, "OAuth access_token")?;

    let returned_refresh = val
        .get("refresh_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(rt) = returned_refresh {
        reject_control_chars(rt, "OAuth refresh_token")?;
    }
    let refresh_token = returned_refresh
        .map(ToString::to_string)
        .or_else(|| {
            fallback_refresh_token
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
        });

    let expires_at_ms = if let Some(explicit_ms) = val.get("expires_at_ms").and_then(Value::as_i64)
    {
        Some(explicit_ms)
    } else {
        val.get("expires_in")
            .and_then(|v| {
                v.as_i64()
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
            })
            .filter(|&secs| secs > 0)
            .map(|secs| now_epoch_ms().saturating_add(secs.saturating_mul(1000)))
    };

    let token_type = val
        .get("token_type")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Bearer")
        .to_string();

    let scope = val
        .get("scope")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    Ok(CloudOAuthTokenSet {
        access_token: access_token.to_string(),
        refresh_token,
        expires_at_ms,
        token_type,
        scope,
    })
}

fn post_oauth_token_request(
    provider: RemoteProtocol,
    token_url: &str,
    fields: &[(&str, &str)],
    label: &str,
) -> Result<Value, String> {
    let agent = build_oauth_agent();
    let resp = if provider == RemoteProtocol::AliyunDrive {
        let mut obj = serde_json::Map::new();
        for &(k, v) in fields {
            obj.insert(k.to_string(), Value::String(v.to_string()));
        }
        let body = serde_json::to_string(&Value::Object(obj)).map_err(|e| e.to_string())?;
        agent
            .post(token_url)
            .set("Accept", "application/json")
            .set("Content-Type", "application/json")
            .send_string(&body)
            .map_err(|e| format_oauth_http_error(e, label))?
    } else {
        agent
            .post(token_url)
            .set("Accept", "application/json")
            .send_form(fields)
            .map_err(|e| format_oauth_http_error(e, label))?
    };
    read_oauth_response_json(resp, label)
}

/// Exchanges an OAuth 2.0 authorization `code` + PKCE `code_verifier` for an access/refresh token set.
pub fn exchange_cloud_oauth_code(
    provider: RemoteProtocol,
    client_id: &str,
    client_secret: Option<&str>,
    code: &str,
    redirect_uri: &str,
    code_verifier: &str,
    token_endpoint_override: Option<&str>,
) -> Result<CloudOAuthTokenSet, String> {
    let cid = client_id.trim();
    let auth_code = code.trim();
    let redir = redirect_uri.trim();
    let verifier = code_verifier.trim();
    if cid.is_empty() {
        return Err("OAuth client_id 不能为空 / OAuth client_id cannot be empty".into());
    }
    if auth_code.is_empty() {
        return Err("OAuth 授权码 (code) 不能为空 / OAuth authorization code cannot be empty".into());
    }
    if redir.is_empty() {
        return Err("OAuth redirect_uri 不能为空 / OAuth redirect_uri cannot be empty".into());
    }
    if verifier.is_empty() {
        return Err("PKCE code_verifier 不能为空 / PKCE code_verifier cannot be empty".into());
    }
    reject_control_chars(cid, "OAuth client_id")?;
    reject_control_chars(auth_code, "OAuth code")?;
    reject_control_chars(redir, "OAuth redirect_uri")?;
    reject_control_chars(verifier, "OAuth code_verifier")?;
    let secret_opt = client_secret.map(str::trim).filter(|s| !s.is_empty());
    if let Some(sec) = secret_opt {
        reject_control_chars(sec, "OAuth client_secret")?;
    }

    let token_url = resolve_token_endpoint(provider, token_endpoint_override)?;
    let mut fields: Vec<(&str, &str)> = vec![
        ("grant_type", "authorization_code"),
        ("client_id", cid),
        ("code", auth_code),
        ("redirect_uri", redir),
        ("code_verifier", verifier),
    ];
    if let Some(sec) = secret_opt {
        fields.push(("client_secret", sec));
    }

    let label = format!("{} OAuth 令牌换取", provider.label());
    let val = post_oauth_token_request(provider, &token_url, &fields, &label)?;
    parse_oauth_token_set(&val, None, &label)
}

/// Refreshes an expired or near-expiry OAuth 2.0 access token using `refresh_token`.
pub fn refresh_cloud_oauth_token(
    provider: RemoteProtocol,
    client_id: &str,
    client_secret: Option<&str>,
    refresh_token: &str,
    token_endpoint_override: Option<&str>,
) -> Result<CloudOAuthTokenSet, String> {
    let cid = client_id.trim();
    let rt = refresh_token.trim();
    if cid.is_empty() {
        return Err("OAuth client_id 不能为空 / OAuth client_id cannot be empty".into());
    }
    if rt.is_empty() {
        return Err("OAuth refresh_token 不能为空 / OAuth refresh_token cannot be empty".into());
    }
    reject_control_chars(cid, "OAuth client_id")?;
    reject_control_chars(rt, "OAuth refresh_token")?;
    let secret_opt = client_secret.map(str::trim).filter(|s| !s.is_empty());
    if let Some(sec) = secret_opt {
        reject_control_chars(sec, "OAuth client_secret")?;
    }

    let token_url = resolve_token_endpoint(provider, token_endpoint_override)?;
    let mut fields: Vec<(&str, &str)> = vec![
        ("grant_type", "refresh_token"),
        ("client_id", cid),
        ("refresh_token", rt),
    ];
    if let Some(sec) = secret_opt {
        fields.push(("client_secret", sec));
    }

    let label = format!("{} OAuth 静默刷新", provider.label());
    let val = post_oauth_token_request(provider, &token_url, &fields, &label)?;
    parse_oauth_token_set(&val, Some(rt), &label)
}

fn form_url_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Ok(hex), true) = (
                std::str::from_utf8(&bytes[i + 1..i + 3]),
                bytes[i + 1].is_ascii_hexdigit() && bytes[i + 2].is_ascii_hexdigit(),
            ) {
                if let Ok(v) = u8::from_str_radix(hex, 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
            }
            out.push(bytes[i]);
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_query_params(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| match pair.split_once('=') {
            Some((k, v)) => (form_url_decode(k), form_url_decode(v)),
            None => (form_url_decode(pair), String::new()),
        })
        .collect()
}

fn escape_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn render_callback_html(ok: bool, provider_label: &str, detail: &str) -> String {
    let safe_provider = escape_html(provider_label);
    let safe_detail = escape_html(detail);
    let (title, badge_bg, badge_text, heading, subtitle) = if ok {
        (
            "ClearDiff 云盘授权成功",
            "#10b981",
            "授权成功 / Authorized",
            format!("{safe_provider} 授权已完成"),
            "您现在可以安全关闭此页面并返回 ClearDiff。 / You may close this tab and return to ClearDiff.",
        )
    } else {
        (
            "ClearDiff 云盘授权未完成",
            "#ef4444",
            "授权失败 / Authorization Failed",
            format!("{safe_provider} 授权未能完成"),
            "请返回 ClearDiff 重试授权流程。 / Please return to ClearDiff and retry authorization.",
        )
    };
    let detail_block = if safe_detail.is_empty() {
        String::new()
    } else {
        format!(r#"<p class="detail">{safe_detail}</p>"#)
    };
    format!(
        r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title}</title>
<style>
  body {{ font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", "Microsoft YaHei", sans-serif; background: #0f172a; color: #e2e8f0; display: flex; align-items: center; justify-content: center; min-height: 100vh; margin: 0; padding: 24px; }}
  .card {{ max-width: 480px; width: 100%; background: #1e293b; border: 1px solid #334155; border-radius: 14px; padding: 28px; box-shadow: 0 20px 50px rgba(0, 0, 0, 0.35); }}
  .badge {{ display: inline-block; padding: 4px 10px; border-radius: 999px; font-size: 12px; font-weight: 600; background: {badge_bg}; color: #ffffff; margin-bottom: 14px; }}
  h1 {{ margin: 0 0 10px; font-size: 20px; line-height: 1.4; color: #f8fafc; }}
  p {{ margin: 0 0 10px; font-size: 14px; line-height: 1.6; color: #cbd5e1; }}
  .detail {{ margin-top: 12px; padding: 10px 12px; border-radius: 8px; background: #0f172a; color: #f87171; font-size: 13px; word-break: break-word; }}
</style>
</head>
<body>
  <div class="card">
    <div class="badge">{badge_text}</div>
    <h1>{heading}</h1>
    <p>{subtitle}</p>
    {detail_block}
  </div>
</body>
</html>"#
    )
}

fn write_http_response(
    stream: &mut TcpStream,
    status_line: &str,
    content_type: &str,
    body: &str,
) {
    let resp = format!(
        "HTTP/1.1 {status_line}\r\n\
Content-Type: {content_type}\r\n\
Content-Length: {}\r\n\
Cache-Control: no-store\r\n\
Pragma: no-cache\r\n\
X-Content-Type-Options: nosniff\r\n\
Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\n\
Connection: close\r\n\r\n\
{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
    let _ = stream.shutdown(Shutdown::Write);
}

enum CallbackOutcome {
    Ignore,
    Authorized(String),
    Rejected(String),
}

fn handle_loopback_connection(
    mut stream: TcpStream,
    expected_path: &str,
    expected_state: &str,
    provider_label: &str,
) -> CallbackOutcome {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let Ok(cloned) = stream.try_clone() else {
        return CallbackOutcome::Ignore;
    };
    let mut reader = BufReader::new(cloned.take((MAX_CALLBACK_REQ_LINE_BYTES * 2) as u64));
    let mut req_line = String::new();
    if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
        return CallbackOutcome::Ignore;
    }
    if req_line.len() > MAX_CALLBACK_REQ_LINE_BYTES {
        write_http_response(
            &mut stream,
            "414 URI Too Long",
            "text/plain; charset=utf-8",
            "Request URI too long",
        );
        return CallbackOutcome::Ignore;
    }
    // Drain request headers cleanly so browser clients do not receive TCP RST.
    for _ in 0..64 {
        let mut hdr = String::new();
        match reader.read_line(&mut hdr) {
            Ok(0) | Err(_) => break,
            Ok(_) if hdr == "\r\n" || hdr == "\n" => break,
            Ok(_) => {}
        }
    }

    let parts: Vec<&str> = req_line.split_whitespace().collect();
    if parts.len() < 2 {
        write_http_response(
            &mut stream,
            "400 Bad Request",
            "text/plain; charset=utf-8",
            "Malformed HTTP request",
        );
        return CallbackOutcome::Ignore;
    }
    let method = parts[0];
    let target = parts[1];
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p, q),
        None => (target, ""),
    };

    if path != expected_path {
        write_http_response(
            &mut stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            "Not Found",
        );
        return CallbackOutcome::Ignore;
    }
    if method != "GET" {
        write_http_response(
            &mut stream,
            "405 Method Not Allowed",
            "text/plain; charset=utf-8",
            "Method Not Allowed",
        );
        return CallbackOutcome::Ignore;
    }

    let params = parse_query_params(query);
    let get_param = |key: &str| -> Option<&str> {
        params
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    };

    let received_state = get_param("state").unwrap_or("");
    if !constant_time_eq(received_state.as_bytes(), expected_state.as_bytes()) {
        let msg = "OAuth 状态校验失败 (state 不匹配) / OAuth state mismatch";
        let html = render_callback_html(false, provider_label, msg);
        write_http_response(
            &mut stream,
            "400 Bad Request",
            "text/html; charset=utf-8",
            &html,
        );
        return CallbackOutcome::Rejected(msg.to_string());
    }

    if let Some(err_code) = get_param("error").filter(|s| !s.is_empty()) {
        let desc = get_param("error_description").unwrap_or("");
        let msg = if desc.is_empty() {
            format!("云盘拒绝了授权请求 ({err_code}) / Authorization denied ({err_code})")
        } else {
            format!("云盘拒绝了授权请求 ({err_code}: {desc})")
        };
        let html = render_callback_html(false, provider_label, &msg);
        write_http_response(
            &mut stream,
            "400 Bad Request",
            "text/html; charset=utf-8",
            &html,
        );
        return CallbackOutcome::Rejected(msg);
    }

    let Some(code) = get_param("code").map(str::trim).filter(|s| !s.is_empty()) else {
        let msg = "回调缺少授权码 (code) / Missing authorization code in callback";
        let html = render_callback_html(false, provider_label, msg);
        write_http_response(
            &mut stream,
            "400 Bad Request",
            "text/html; charset=utf-8",
            &html,
        );
        return CallbackOutcome::Rejected(msg.to_string());
    };

    let html = render_callback_html(true, provider_label, "");
    write_http_response(&mut stream, "200 OK", "text/html; charset=utf-8", &html);
    CallbackOutcome::Authorized(code.to_string())
}

fn wait_for_loopback_code(
    listener: &TcpListener,
    expected_path: &str,
    expected_state: &str,
    provider_label: &str,
    timeout: Duration,
) -> Result<String, String> {
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("配置本地回调监听失败: {e}"))?;
    let deadline = Instant::now() + timeout;
    let mut spurious = 0usize;

    loop {
        match listener.accept() {
            Ok((stream, _peer)) => {
                match handle_loopback_connection(
                    stream,
                    expected_path,
                    expected_state,
                    provider_label,
                ) {
                    CallbackOutcome::Authorized(code) => return Ok(code),
                    CallbackOutcome::Rejected(err) => return Err(err),
                    CallbackOutcome::Ignore => {
                        spurious += 1;
                        if spurious >= MAX_SPURIOUS_LOOPBACK_REQUESTS {
                            return Err(
                                "本地 OAuth 回调收到过多无效请求 / Too many invalid loopback requests"
                                    .into(),
                            );
                        }
                    }
                }
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return Err(format!(
                        "{provider_label} OAuth 授权回调超时（{} 秒）/ OAuth callback timed out ({}s)",
                        timeout.as_secs(),
                        timeout.as_secs()
                    ));
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(e) => return Err(format!("接收本地 OAuth 回调连接失败: {e}")),
        }
    }
}

fn normalize_callback_path(raw: Option<&str>) -> Result<String, String> {
    let path = raw.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("/callback");
    reject_control_chars(path, "OAuth callback_path")?;
    if !path.starts_with('/') || path.contains(['?', '#', ' ']) {
        return Err(format!(
            "非法的 OAuth 回调路径 (必须以 / 开头且不含查询串): {path}"
        ));
    }
    Ok(path.to_string())
}

/// Runs a full local loopback OAuth 2.0 PKCE (`S256`) flow:
/// 1. Binds strictly to `127.0.0.1:0`
/// 2. Generates PKCE verifier/challenge and random `state`
/// 3. Builds provider authorization URL and invokes `on_authorize_url(&url)`
/// 4. Waits for `GET /callback?code=...&state=...` with constant-time state verification
/// 5. Exchanges the code + verifier at the provider token endpoint for a [`CloudOAuthTokenSet`].
pub fn start_cloud_oauth_loopback_flow<F>(
    req: CloudOAuthStartRequest,
    on_authorize_url: F,
) -> Result<CloudOAuthTokenSet, String>
where
    F: FnOnce(&str) -> Result<(), String>,
{
    let endpoints = default_cloud_oauth_endpoints(req.provider)?;
    let callback_path = normalize_callback_path(req.callback_path.as_deref())?;

    let authorize_base = match req
        .authorize_endpoint_override
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(custom) => {
            validate_cloud_url(custom, is_loopback_url(custom))?;
            custom.to_string()
        }
        None => endpoints.authorize_url,
    };

    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("无法绑定本地 OAuth 回调端口 (127.0.0.1:0): {e}"))?;
    let local_addr = listener
        .local_addr()
        .map_err(|e| format!("读取本地 OAuth 监听地址失败: {e}"))?;
    let redirect_uri = format!("http://127.0.0.1:{}{callback_path}", local_addr.port());

    let pkce = generate_pkce_pair();
    let authorize_url = build_authorize_url_with_base(
        req.provider,
        &authorize_base,
        &req.client_id,
        &redirect_uri,
        &req.scopes,
        &pkce.code_challenge,
        &pkce.state,
    )?;

    on_authorize_url(&authorize_url)?;

    let timeout_secs = req
        .timeout_secs
        .unwrap_or(DEFAULT_OAUTH_TIMEOUT_SECS)
        .clamp(1, 600);
    let code = wait_for_loopback_code(
        &listener,
        &callback_path,
        &pkce.state,
        req.provider.label(),
        Duration::from_secs(timeout_secs),
    )?;

    exchange_cloud_oauth_code(
        req.provider,
        &req.client_id,
        req.client_secret.as_deref(),
        &code,
        &redirect_uri,
        &pkce.code_verifier,
        req.token_endpoint_override.as_deref(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    type CapturedTokenPayload = Arc<Mutex<Option<(String, String)>>>;

    fn spawn_mock_token_server(
        response_json: Value,
        max_reqs: usize,
    ) -> (String, CapturedTokenPayload) {
        let captured: CapturedTokenPayload = Arc::new(Mutex::new(None));
        let cap_srv = Arc::clone(&captured);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let body_str = serde_json::to_string(&response_json).unwrap();

        std::thread::spawn(move || {
            for stream in listener.incoming().take(max_reqs).flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                if reader.read_line(&mut first).is_err() {
                    continue;
                }
                let mut content_len = 0usize;
                let mut content_type = String::new();
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" || h == "\n" {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':') {
                        if k.eq_ignore_ascii_case("Content-Length") {
                            content_len = v.trim().parse().unwrap_or(0);
                        } else if k.eq_ignore_ascii_case("Content-Type") {
                            content_type = v.trim().to_string();
                        }
                    }
                }
                let mut body = vec![0u8; content_len];
                if content_len > 0 {
                    let _ = reader.read_exact(&mut body);
                }
                *cap_srv.lock().unwrap() =
                    Some((content_type, String::from_utf8_lossy(&body).into_owned()));

                let mut sock = stream;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body_str.len(),
                    body_str
                );
                let _ = sock.write_all(resp.as_bytes());
                let _ = sock.flush();
                let _ = sock.shutdown(Shutdown::Write);
            }
        });

        (format!("http://{addr}/oauth/token"), captured)
    }

    fn extract_query_param(url: &str, name: &str) -> Option<String> {
        let (_, query) = url.split_once('?')?;
        parse_query_params(query)
            .into_iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v)
    }

    #[test]
    fn pkce_generation_matches_rfc7636_and_produces_unique_values() {
        // RFC 7636 Appendix B test vector
        assert_eq!(
            compute_pkce_s256_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );

        let a = generate_pkce_pair();
        let b = generate_pkce_pair();
        assert_eq!(a.code_challenge_method, "S256");
        assert!((43..=128).contains(&a.code_verifier.len()));
        assert_eq!(a.code_challenge, compute_pkce_s256_challenge(&a.code_verifier));
        assert_ne!(a.code_verifier, b.code_verifier);
        assert_ne!(a.state, b.state);
        assert!(constant_time_eq(a.state.as_bytes(), a.state.as_bytes()));
        assert!(!constant_time_eq(a.state.as_bytes(), b.state.as_bytes()));
        assert!(!constant_time_eq(b"short", b"longer"));
    }

    #[test]
    fn builds_exact_authorize_urls_for_all_five_cloud_providers() {
        let pkce = generate_pkce_pair();
        let redir = "http://127.0.0.1:45678/callback";

        let cases = [
            (
                RemoteProtocol::OneDrive,
                "https://login.microsoftonline.com/common/oauth2/v2.0/authorize?",
                None,
            ),
            (
                RemoteProtocol::Dropbox,
                "https://www.dropbox.com/oauth2/authorize?",
                Some(("token_access_type", "offline")),
            ),
            (
                RemoteProtocol::GoogleDrive,
                "https://accounts.google.com/o/oauth2/v2/auth?",
                Some(("access_type", "offline")),
            ),
            (
                RemoteProtocol::AliyunDrive,
                "https://openapi.alipan.com/oauth/authorize?",
                None,
            ),
            (
                RemoteProtocol::BaiduNetdisk,
                "https://openapi.baidu.com/oauth/2.0/authorize?",
                None,
            ),
        ];

        for (proto, expected_prefix, extra) in cases {
            let url = build_cloud_oauth_authorize_url(
                proto,
                "my-client-id",
                redir,
                &[],
                &pkce.code_challenge,
                &pkce.state,
            )
            .unwrap();
            assert!(
                url.starts_with(expected_prefix),
                "{proto:?} URL mismatch: {url}"
            );
            assert_eq!(
                extract_query_param(&url, "client_id").as_deref(),
                Some("my-client-id")
            );
            assert_eq!(
                extract_query_param(&url, "redirect_uri").as_deref(),
                Some(redir)
            );
            assert_eq!(
                extract_query_param(&url, "code_challenge").as_deref(),
                Some(pkce.code_challenge.as_str())
            );
            assert_eq!(
                extract_query_param(&url, "code_challenge_method").as_deref(),
                Some("S256")
            );
            assert_eq!(
                extract_query_param(&url, "state").as_deref(),
                Some(pkce.state.as_str())
            );
            if let Some((k, v)) = extra {
                assert_eq!(extract_query_param(&url, k).as_deref(), Some(v));
            }
        }

        // Non-cloud protocol must be rejected
        assert!(build_cloud_oauth_authorize_url(
            RemoteProtocol::Sftp,
            "cid",
            redir,
            &[],
            &pkce.code_challenge,
            &pkce.state,
        )
        .is_err());
    }

    #[test]
    fn loopback_flow_verifies_state_exchanges_code_and_ignores_favicon() {
        let (token_url, captured) = spawn_mock_token_server(
            json!({
                "access_token": "tok-live-123",
                "refresh_token": "ref-live-456",
                "expires_in": 3600,
                "token_type": "Bearer",
                "scope": "Files.ReadWrite.All offline_access"
            }),
            1,
        );

        let req = CloudOAuthStartRequest {
            provider: RemoteProtocol::OneDrive,
            client_id: "od-client-1".into(),
            client_secret: None,
            scopes: vec![],
            timeout_secs: Some(5),
            authorize_endpoint_override: None,
            token_endpoint_override: Some(token_url),
            callback_path: None,
        };

        let browser_handle = Arc::new(Mutex::new(None));
        let browser_slot = Arc::clone(&browser_handle);

        let token_set = start_cloud_oauth_loopback_flow(req, |auth_url| {
            let redirect_uri = extract_query_param(auth_url, "redirect_uri").unwrap();
            let state = extract_query_param(auth_url, "state").unwrap();
            let origin = redirect_uri.strip_suffix("/callback").unwrap().to_string();
            let jh = std::thread::spawn(move || {
                // First hit /favicon.ico to verify spurious requests are cleanly ignored
                let _ = ureq::get(&format!("{origin}/favicon.ico")).call();
                // Then deliver the legitimate OAuth callback
                let cb_url = format!("{redirect_uri}?code=auth-code-999&state={state}");
                let resp = ureq::get(&cb_url).call().unwrap();
                assert_eq!(resp.status(), 200);
                let body = resp.into_string().unwrap();
                assert!(body.contains("ClearDiff"));
            });
            *browser_slot.lock().unwrap() = Some(jh);
            Ok(())
        })
        .unwrap();

        if let Some(jh) = browser_handle.lock().unwrap().take() {
            jh.join().unwrap();
        }

        assert_eq!(token_set.access_token, "tok-live-123");
        assert_eq!(token_set.refresh_token.as_deref(), Some("ref-live-456"));
        assert_eq!(token_set.token_type, "Bearer");
        assert!(token_set.expires_at_ms.unwrap() > now_epoch_ms());

        let (_, sent_body) = captured.lock().unwrap().clone().unwrap();
        assert!(sent_body.contains("grant_type=authorization_code"));
        assert!(sent_body.contains("code=auth-code-999"));
        assert!(sent_body.contains("code_verifier="));

        // Redacted Debug check
        let dbg = format!("{token_set:?}");
        assert!(!dbg.contains("tok-live-123"));
        assert!(!dbg.contains("ref-live-456"));
        assert!(dbg.contains("[REDACTED]"));
    }

    #[test]
    fn loopback_flow_rejects_mismatched_state_with_http_400() {
        let req = CloudOAuthStartRequest {
            provider: RemoteProtocol::GoogleDrive,
            client_id: "gd-client".into(),
            client_secret: None,
            scopes: vec![],
            timeout_secs: Some(5),
            authorize_endpoint_override: None,
            token_endpoint_override: Some("http://127.0.0.1:9/never-called".into()),
            callback_path: None,
        };

        let status_seen = Arc::new(Mutex::new(0u16));
        let status_cb = Arc::clone(&status_seen);
        let client_handle = Arc::new(Mutex::new(None));
        let handle_slot = Arc::clone(&client_handle);

        let err = start_cloud_oauth_loopback_flow(req, |auth_url| {
            let redirect_uri = extract_query_param(auth_url, "redirect_uri").unwrap();
            let jh = std::thread::spawn(move || {
                let bad_cb = format!("{redirect_uri}?code=stolen-code&state=WRONG_STATE_ATTACK");
                let res = ureq::get(&bad_cb).call();
                if let Err(ureq::Error::Status(code, _)) = res {
                    *status_cb.lock().unwrap() = code;
                }
            });
            *handle_slot.lock().unwrap() = Some(jh);
            Ok(())
        })
        .unwrap_err();

        if let Some(jh) = client_handle.lock().unwrap().take() {
            jh.join().unwrap();
        }
        assert!(err.contains("state"), "expected state mismatch error: {err}");
        assert_eq!(*status_seen.lock().unwrap(), 400);
    }

    #[test]
    fn refresh_cloud_oauth_token_works_for_form_and_aliyun_json_providers() {
        // 1. Standard form-encoded provider (Dropbox) preserving refresh_token if unrotated
        let (dbx_url, dbx_cap) = spawn_mock_token_server(
            json!({
                "access_token": "dbx-new-access",
                "expires_in": 14400,
                "token_type": "bearer"
            }),
            1,
        );
        let dbx_set = refresh_cloud_oauth_token(
            RemoteProtocol::Dropbox,
            "dbx-cid",
            Some("dbx-sec"),
            "dbx-keep-refresh",
            Some(&dbx_url),
        )
        .unwrap();
        assert_eq!(dbx_set.access_token, "dbx-new-access");
        assert_eq!(dbx_set.refresh_token.as_deref(), Some("dbx-keep-refresh"));
        let (_, dbx_body) = dbx_cap.lock().unwrap().clone().unwrap();
        assert!(dbx_body.contains("grant_type=refresh_token"));
        assert!(dbx_body.contains("refresh_token=dbx-keep-refresh"));

        // 2. Aliyun Drive uses JSON body
        let (ali_url, ali_cap) = spawn_mock_token_server(
            json!({
                "access_token": "ali-new-access",
                "refresh_token": "ali-rotated-refresh",
                "expires_in": 7200,
                "token_type": "Bearer"
            }),
            1,
        );
        let ali_set = refresh_cloud_oauth_token(
            RemoteProtocol::AliyunDrive,
            "ali-cid",
            Some("ali-sec"),
            "ali-old-refresh",
            Some(&ali_url),
        )
        .unwrap();
        assert_eq!(ali_set.access_token, "ali-new-access");
        assert_eq!(
            ali_set.refresh_token.as_deref(),
            Some("ali-rotated-refresh")
        );
        let (ali_ct, ali_body) = ali_cap.lock().unwrap().clone().unwrap();
        assert!(ali_ct.contains("application/json"));
        let parsed: Value = serde_json::from_str(&ali_body).unwrap();
        assert_eq!(parsed["grant_type"], "refresh_token");
        assert_eq!(parsed["refresh_token"], "ali-old-refresh");
    }
}
