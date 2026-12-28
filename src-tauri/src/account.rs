//! Native FWPT OneID 2.0 (PKCE S256) account auth, PIPL account deletion,
//! and authenticated feedback client for ClearDiff.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::credential_store::{self, CredentialStorageMode};

const AUTH_BASE: &str = "https://fwpt.cn/auth";
const FEEDBACK_BASE: &str = "https://fwpt.cn/api/v1/inquiry/feedback";
const CLIENT_ID: &str = "cleardiff-desktop";
const REDIRECT_URI: &str = "http://127.0.0.1:41890/callback";
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const ACCOUNT_KEYRING_SERVICE: &str = "cn.fwpt.cleardiff.oneid";
const ACCOUNT_KEYRING_KEY: &str = "session_v1";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredAccount {
    pub sub: String,
    pub name: String,
    pub email: String,
    pub role: String,
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountPublicView {
    pub logged_in: bool,
    pub sub: String,
    pub name: String,
    pub email: String,
    pub role: String,
    pub storage_mode: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackSubmitInput {
    pub category: String,
    pub rating: u8,
    pub title: String,
    pub content: String,
    pub contact: String,
    pub include_diagnostics: bool,
    pub diagnostics_summary: Option<Value>,
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn legacy_account_file_path(workspace_dir: &Path) -> PathBuf {
    workspace_dir.join("fwpt_account.json")
}

fn save_account(
    workspace_dir: &Path,
    portable: bool,
    acc: &StoredAccount,
) -> Result<CredentialStorageMode, String> {
    let raw = serde_json::to_string(acc).map_err(|e| e.to_string())?;
    let mode = credential_store::store_secret(
        ACCOUNT_KEYRING_SERVICE,
        ACCOUNT_KEYRING_KEY,
        &raw,
        workspace_dir,
        portable,
    )?;
    // Ensure no legacy plaintext token file ever remains on disk.
    credential_store::shred_and_remove_file(&legacy_account_file_path(workspace_dir));
    Ok(mode)
}

fn load_account(workspace_dir: &Path, portable: bool) -> Option<(StoredAccount, CredentialStorageMode)> {
    if let Some((raw, mode)) = credential_store::load_secret(
        ACCOUNT_KEYRING_SERVICE,
        ACCOUNT_KEYRING_KEY,
        workspace_dir,
        portable,
    ) {
        if let Ok(acc) = serde_json::from_str::<StoredAccount>(&raw) {
            // Also clean up any leftover legacy plaintext file if still present.
            credential_store::shred_and_remove_file(&legacy_account_file_path(workspace_dir));
            return Some((acc, mode));
        }
    }
    // Seamless one-time migration from legacy plaintext `fwpt_account.json` -> OS keyring / RAM vault,
    // immediately zeroing and deleting the plaintext file afterwards.
    let legacy = legacy_account_file_path(workspace_dir);
    if legacy.is_file() {
        let raw = fs::read_to_string(&legacy).ok()?;
        let acc = serde_json::from_str::<StoredAccount>(&raw).ok()?;
        let mode = save_account(workspace_dir, portable, &acc)
            .unwrap_or(if portable {
                CredentialStorageMode::MemoryPortable
            } else {
                CredentialStorageMode::EncryptedFallback
            });
        credential_store::shred_and_remove_file(&legacy);
        return Some((acc, mode));
    }
    None
}

fn clear_account(workspace_dir: &Path, portable: bool) {
    credential_store::delete_secret(
        ACCOUNT_KEYRING_SERVICE,
        ACCOUNT_KEYRING_KEY,
        workspace_dir,
        portable,
    );
    credential_store::shred_and_remove_file(&legacy_account_file_path(workspace_dir));
}

fn to_public(acc: Option<&StoredAccount>, mode: CredentialStorageMode) -> AccountPublicView {
    match acc {
        Some(a) if !a.access_token.is_empty() => AccountPublicView {
            logged_in: true,
            sub: a.sub.clone(),
            name: a.name.clone(),
            email: a.email.clone(),
            role: a.role.clone(),
            storage_mode: mode.as_str().into(),
        },
        _ => AccountPublicView {
            logged_in: false,
            sub: String::new(),
            name: String::new(),
            email: String::new(),
            role: String::new(),
            storage_mode: CredentialStorageMode::None.as_str().into(),
        },
    }
}

/// Pure-Rust RFC 4648 base64url (no padding) to avoid extra crate dependencies.
fn base64url_no_pad(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity((bytes.len() * 4).div_ceil(3));
    let mut i = 0;
    while i < bytes.len() {
        let b0 = bytes[i] as u32;
        let b1 = if i + 1 < bytes.len() {
            bytes[i + 1] as u32
        } else {
            0
        };
        let b2 = if i + 2 < bytes.len() {
            bytes[i + 2] as u32
        } else {
            0
        };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        if i + 1 < bytes.len() {
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        }
        if i + 2 < bytes.len() {
            out.push(TABLE[(n & 0x3f) as usize] as char);
        }
        i += 3;
    }
    out
}

/// Pure-Rust RFC 6234 SHA-256.
#[allow(unknown_lints, clippy::chunks_exact_to_as_chunks)]
fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    let mut out = [0u8; 32];
    for i in 0..8 {
        out[i * 4..(i + 1) * 4].copy_from_slice(&h[i].to_be_bytes());
    }
    out
}

fn make_pkce_pair() -> (String, String, String) {
    let raw = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let verifier = raw[..52].to_string();
    let challenge = base64url_no_pad(&sha256(verifier.as_bytes()));
    let state = Uuid::new_v4().simple().to_string();
    (verifier, challenge, state)
}

fn build_agent(follow_redirects: u32) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(20))
        .timeout_write(Duration::from_secs(15))
        .redirects(follow_redirects)
        .user_agent(&format!("ClearDiff/{APP_VERSION}"))
        .build()
}

fn extract_query_param(url_str: &str, key: &str) -> Option<String> {
    let query = url_str.split_once('?')?.1.split('#').next().unwrap_or("");
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key && !v.is_empty() {
                return Some(v.to_string());
            }
        }
    }
    None
}

fn read_bounded_resp_text(resp: ureq::Response) -> String {
    use std::io::Read as _;
    const MAX_ACCOUNT_RESP_BYTES: u64 = 512 * 1024;
    let mut buf = Vec::new();
    let _ = resp
        .into_reader()
        .take(MAX_ACCOUNT_RESP_BYTES)
        .read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

fn parse_ureq_json(res: Result<ureq::Response, ureq::Error>) -> Result<(u16, Value), String> {
    match res {
        Ok(resp) => {
            let status = resp.status();
            let txt = read_bounded_resp_text(resp);
            let val = serde_json::from_str::<Value>(&txt).unwrap_or_else(|_| json!({ "raw": txt }));
            Ok((status, val))
        }
        Err(ureq::Error::Status(status, resp)) => {
            let txt = read_bounded_resp_text(resp);
            let val = serde_json::from_str::<Value>(&txt).unwrap_or_else(|_| json!({ "raw": txt }));
            Ok((status, val))
        }
        Err(e) => Err(format!("网络连接失败: {e} / Network connection failed: {e}")),
    }
}

fn post_json_body(req: ureq::Request, body: &Value) -> Result<(u16, Value), String> {
    let raw = serde_json::to_string(body).map_err(|e| e.to_string())?;
    parse_ureq_json(
        req.set("Content-Type", "application/json")
            .send_string(&raw),
    )
}

fn direct_pkce_auth(
    workspace_dir: &Path,
    portable: bool,
    is_register: bool,
    payload_extra: Value,
) -> Result<AccountPublicView, String> {
    let (verifier, challenge, state) = make_pkce_pair();
    let agent = build_agent(0);

    let auth_url = format!(
        "{AUTH_BASE}/authorize?client_id={CLIENT_ID}&redirect_uri={}&response_type=code&scope=openid+profile+email+offline_access&code_challenge={challenge}&code_challenge_method=S256&state={state}&prompt=login",
        REDIRECT_URI.replace(':', "%3A").replace('/', "%2F"),
    );
    let auth_resp = agent
        .get(&auth_url)
        .call()
        .map_err(|e| format!("无法连接 FWPT 认证中心: {e} / Unable to reach FWPT auth server: {e}"))?;

    let mut csrf = String::new();
    for hdr in auth_resp.all("set-cookie") {
        for seg in hdr.split(';') {
            let s = seg.trim();
            if let Some(val) = s.strip_prefix("fwpt_auth_csrf=") {
                csrf = val.trim().to_string();
                break;
            }
        }
        if !csrf.is_empty() {
            break;
        }
    }
    if csrf.is_empty() {
        return Err(
            "未能获取认证会话令牌，请稍后重试 / Failed to obtain auth session token; please retry"
                .into(),
        );
    }

    let mut body = payload_extra;
    if let Some(obj) = body.as_object_mut() {
        obj.insert("client_id".into(), json!(CLIENT_ID));
        obj.insert("redirect_uri".into(), json!(REDIRECT_URI));
        obj.insert("state".into(), json!(state));
        obj.insert("code_challenge".into(), json!(challenge));
        obj.insert("scope".into(), json!("openid profile email offline_access"));
        obj.insert("csrf_token".into(), json!(csrf));
    }

    let submit_url = if is_register {
        format!("{AUTH_BASE}/register")
    } else {
        format!("{AUTH_BASE}/login")
    };
    let (st, val) = post_json_body(
        agent
            .post(&submit_url)
            .set("Cookie", &format!("fwpt_auth_csrf={csrf}")),
        &body,
    )?;
    if st != 200 || val.get("code").and_then(|v| v.as_i64()).unwrap_or(-1) != 0 {
        let msg = val
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("认证失败，请核对账号信息 / Authentication failed; check your credentials");
        return Err(msg.to_string());
    }
    let redir = val
        .get("redirect_to")
        .and_then(|v| v.as_str())
        .ok_or_else(|| {
            "认证服务未返回授权码 / Auth server did not return an authorization code".to_string()
        })?;
    if !redir.starts_with(REDIRECT_URI) {
        return Err("认证回调地址不匹配 / Unexpected OAuth2 redirect URI".to_string());
    }
    let returned_state = extract_query_param(redir, "state").ok_or_else(|| {
        "回调地址缺少安全状态参数 / OAuth2 state parameter missing from callback URL".to_string()
    })?;
    let state_eq = returned_state.len() == state.len()
        && returned_state
            .bytes()
            .zip(state.bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0;
    if !state_eq {
        return Err("认证状态校验失败 / OAuth2 state mismatch".to_string());
    }
    let code = extract_query_param(redir, "code").ok_or_else(|| {
        "回调地址缺少授权码 / Authorization code missing from callback URL".to_string()
    })?;

    let (t_st, tok_val) = post_json_body(
        agent.post(&format!("{AUTH_BASE}/token")),
        &json!({
            "grant_type": "authorization_code",
            "code": code,
            "client_id": CLIENT_ID,
            "redirect_uri": REDIRECT_URI,
            "code_verifier": verifier,
        }),
    )?;
    if t_st != 200 {
        let msg = tok_val
            .get("error_description")
            .or_else(|| tok_val.get("message"))
            .and_then(|v| v.as_str())
            .unwrap_or("签发登录令牌失败 / Failed to issue sign-in token");
        return Err(msg.to_string());
    }

    let access_token = tok_val
        .get("access_token")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let refresh_token = tok_val
        .get("refresh_token")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let expires_in = tok_val
        .get("expires_in")
        .and_then(|v| v.as_u64())
        .unwrap_or(900);
    let user = tok_val.get("user").cloned().unwrap_or_else(|| json!({}));

    let stored = StoredAccount {
        sub: user
            .get("sub")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .into(),
        name: user
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .into(),
        email: user
            .get("email")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .into(),
        role: user
            .get("role")
            .and_then(|v| v.as_str())
            .unwrap_or("USER")
            .into(),
        access_token,
        refresh_token,
        expires_at: now_epoch_secs().saturating_add(expires_in),
    };
    let mode = save_account(workspace_dir, portable, &stored)?;
    Ok(to_public(Some(&stored), mode))
}

fn ensure_valid_access_token(workspace_dir: &Path, portable: bool) -> Result<StoredAccount, String> {
    let (mut acc, _) = load_account(workspace_dir, portable).ok_or_else(|| {
        "请先登录 FWPT 通行证账号 / Please sign in to your FWPT OneID account first".to_string()
    })?;
    if now_epoch_secs().saturating_add(60) < acc.expires_at && !acc.access_token.is_empty() {
        return Ok(acc);
    }
    if acc.refresh_token.is_empty() {
        return Err(
            "登录会话已过期，请重新登录 FWPT 账号 / Session expired; please sign in again".into(),
        );
    }
    let agent = build_agent(0);
    let (st, val) = post_json_body(
        agent.post(&format!("{AUTH_BASE}/token")),
        &json!({
            "grant_type": "refresh_token",
            "client_id": CLIENT_ID,
            "refresh_token": acc.refresh_token,
        }),
    )?;
    if st != 200 {
        // Only clear persisted credentials on hard auth rejection (400/401); preserve session
        // across transient 429/5xx network or gateway hiccups.
        if st == 400 || st == 401 {
            clear_account(workspace_dir, portable);
            return Err(
                "登录会话已失效，请重新登录 FWPT 账号 / Session invalidated; please sign in again"
                    .into(),
            );
        }
        return Err(format!(
            "刷新登录令牌暂时失败 (HTTP {st})，请稍后重试 / Temporary token refresh error (HTTP {st})"
        ));
    }
    if let Some(at) = val.get("access_token").and_then(|v| v.as_str()) {
        acc.access_token = at.to_string();
    }
    if let Some(rt) = val.get("refresh_token").and_then(|v| v.as_str()) {
        acc.refresh_token = rt.to_string();
    }
    let exp = val
        .get("expires_in")
        .and_then(|v| v.as_u64())
        .unwrap_or(900);
    acc.expires_at = now_epoch_secs().saturating_add(exp);
    save_account(workspace_dir, portable, &acc)?;
    Ok(acc)
}

pub fn get_account_public(workspace_dir: &Path, portable: bool) -> AccountPublicView {
    match load_account(workspace_dir, portable) {
        Some((acc, mode)) => to_public(Some(&acc), mode),
        None => to_public(None, CredentialStorageMode::None),
    }
}

pub fn login_direct(
    workspace_dir: &Path,
    portable: bool,
    account: String,
    password: String,
) -> Result<AccountPublicView, String> {
    if account.trim().is_empty() || password.is_empty() {
        return Err("请输入账号与密码 / Please enter both account and password".into());
    }
    direct_pkce_auth(
        workspace_dir,
        portable,
        false,
        json!({ "account": account.trim(), "password": password }),
    )
}

pub fn register_direct(
    workspace_dir: &Path,
    portable: bool,
    username: String,
    password: String,
    email: String,
) -> Result<AccountPublicView, String> {
    if username.trim().len() < 3 || password.len() < 6 {
        return Err(
            "用户名至少 3 位，密码至少 6 位 / Username must be at least 3 characters and password at least 6"
                .into(),
        );
    }
    direct_pkce_auth(
        workspace_dir,
        portable,
        true,
        json!({
            "username": username.trim(),
            "password": password,
            "email": email.trim(),
        }),
    )
}

pub fn logout(workspace_dir: &Path, portable: bool) {
    clear_account(workspace_dir, portable);
}

pub fn delete_account(
    workspace_dir: &Path,
    portable: bool,
    password: String,
) -> Result<String, String> {
    if password.is_empty() {
        return Err(
            "请输入当前登录密码以确认注销 / Please enter your current password to confirm deletion"
                .into(),
        );
    }
    let acc = ensure_valid_access_token(workspace_dir, portable)?;
    let agent = build_agent(0);
    let (st, val) = post_json_body(
        agent
            .post(&format!("{AUTH_BASE}/delete-account"))
            .set("Authorization", &format!("Bearer {}", acc.access_token)),
        &json!({ "password": password, "confirm": "DELETE" }),
    )?;
    if st != 200 || val.get("code").and_then(|v| v.as_i64()).unwrap_or(-1) != 0 {
        let msg = val
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("注销账号失败，请核对当前密码 / Account deletion failed; check your password");
        return Err(msg.to_string());
    }
    clear_account(workspace_dir, portable);
    Ok(val
        .get("message")
        .and_then(|v| v.as_str())
        .unwrap_or("账号已永久注销 / Account permanently deleted")
        .to_string())
}

pub fn submit_feedback(
    workspace_dir: &Path,
    portable: bool,
    input: FeedbackSubmitInput,
) -> Result<Value, String> {
    let acc = ensure_valid_access_token(workspace_dir, portable)?;
    let content = input.content.trim();
    if content.chars().count() < 4 {
        return Err("反馈内容请至少填写 4 个字 / Please enter at least 4 characters of feedback".into());
    }
    let agent = build_agent(0);
    let payload = json!({
        "app_key": "cleardiff",
        "app_name": "明镜比对 ClearDiff",
        "category": input.category,
        "rating": input.rating.clamp(1, 5),
        "title": input.title.trim(),
        "content": content,
        "contact": input.contact.trim(),
        "app_version": APP_VERSION,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "channel": "desktop",
        "diagnostics": if input.include_diagnostics {
            input.diagnostics_summary.unwrap_or_else(|| json!({
                "app": "ClearDiff",
                "version": APP_VERSION,
                "os": std::env::consts::OS,
                "arch": std::env::consts::ARCH
            }))
        } else {
            json!("")
        }
    });
    let (st, val) = post_json_body(
        agent
            .post(&format!("{FEEDBACK_BASE}/submit"))
            .set("Authorization", &format!("Bearer {}", acc.access_token)),
        &payload,
    )?;
    if st != 200 || val.get("code").and_then(|v| v.as_str()) != Some("00000") {
        let msg = val
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("提交反馈失败，请检查登录状态后重试 / Failed to submit feedback; please check sign-in and retry");
        return Err(msg.to_string());
    }
    Ok(val)
}

pub fn list_my_feedbacks(workspace_dir: &Path, portable: bool) -> Result<Value, String> {
    let acc = ensure_valid_access_token(workspace_dir, portable)?;
    let agent = build_agent(0);
    let (st, val) = parse_ureq_json(
        agent
            .get(&format!("{FEEDBACK_BASE}/mine?app_key=cleardiff"))
            .set("Authorization", &format!("Bearer {}", acc.access_token))
            .set("Accept", "application/json")
            .call(),
    )?;
    if st != 200 || val.get("code").and_then(|v| v.as_str()) != Some("00000") {
        let msg = val
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("查询反馈列表失败 / Failed to fetch feedback history");
        return Err(msg.to_string());
    }
    Ok(val
        .get("data")
        .cloned()
        .unwrap_or_else(|| json!({ "items": [], "unread_count": 0 })))
}

pub fn mark_feedback_read(
    workspace_dir: &Path,
    portable: bool,
    feedback_id: Option<i64>,
    all: bool,
) -> Result<(), String> {
    let acc = ensure_valid_access_token(workspace_dir, portable)?;
    let agent = build_agent(0);
    let _ = post_json_body(
        agent
            .post(&format!("{FEEDBACK_BASE}/mark-read"))
            .set("Authorization", &format!("Bearer {}", acc.access_token)),
        &json!({ "id": feedback_id, "all": all }),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_and_base64url_rfc_vectors() {
        let digest = sha256(b"abc");
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            base64url_no_pad(&digest),
            "ungWv48Bz-pBQUDeXa4iI7ADYaOWF3qctBD_YfIAFa0"
        );
    }

    #[test]
    fn extract_code_from_redirect_uri() {
        let u = "http://127.0.0.1:41890/callback?code=abc123XYZ&state=st99";
        assert_eq!(extract_query_param(u, "code").as_deref(), Some("abc123XYZ"));
        assert_eq!(extract_query_param(u, "missing"), None);
    }

    #[test]
    fn portable_migrates_and_shreds_legacy_plaintext_account_file() {
        let dir = std::env::temp_dir().join(format!("cleardiff-acc-mig-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let legacy = legacy_account_file_path(&dir);
        let sample = StoredAccount {
            sub: "u-100".into(),
            name: "Alice".into(),
            email: "alice@fwpt.cn".into(),
            role: "USER".into(),
            access_token: "tok-access-secret".into(),
            refresh_token: "tok-refresh-secret".into(),
            expires_at: now_epoch_secs() + 3600,
        };
        fs::write(&legacy, serde_json::to_string(&sample).unwrap()).unwrap();
        assert!(legacy.is_file());

        let pub_view = get_account_public(&dir, true);
        assert!(pub_view.logged_in);
        assert_eq!(pub_view.name, "Alice");
        assert_eq!(pub_view.storage_mode, "memoryPortable");
        assert!(
            !legacy.exists(),
            "legacy plaintext fwpt_account.json must be shredded immediately on load"
        );

        logout(&dir, true);
        assert!(!get_account_public(&dir, true).logged_in);
        let _ = fs::remove_dir_all(&dir);
    }
}
