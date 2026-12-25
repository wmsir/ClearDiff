//! Offline Ed25519 commercial license certificate verification & storage.
//!
//! Token format (matches `server/license_server.mjs` byte-for-byte):
//! `CLEARDIFF1.<base64url_no_pad(payload_json)>.<base64url_no_pad(64_byte_ed25519_sig)>`
//!
//! Signing input: UTF-8 bytes of `"CLEARDIFF1." + payload_b64`.
//!
//! The desktop & HarmonyOS clients embed ONLY the 32-byte Ed25519 public verifying key.
//! Noncommercial personal/academic/nonprofit use stays completely functional without a certificate;
//! commercial / enterprise / CI users import a signed `.cdlic` certificate file (or paste a
//! `CLEARDIFF1.` token) so "About" displays verifiable licensee details and compliance status.

use std::path::{Path, PathBuf};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::Utc;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};

use crate::{atomic_write_bytes, CoreError, CoreResult};

pub const LICENSE_PREFIX: &str = "CLEARDIFF1";
pub const REVOCATION_PREFIX: &str = "CLEARDIFF_REV1";
pub const LICENSE_FILE_NAME: &str = "license.cdlic";
pub const REVOCATION_CACHE_FILE_NAME: &str = "license_revocation.json";
pub const LICENSE_FORMAT_ID: &str = "cleardiff-license-v1";

/// Official production Ed25519 public verifying key compiled into ClearDiff releases.
/// Private signing key is NEVER stored in this repository.
pub const DEFAULT_LICENSE_PUBLIC_KEY: [u8; 32] = [
    0xc7, 0xbb, 0x10, 0xb0, 0x15, 0x27, 0x8b, 0x14, 0xba, 0x70, 0xba, 0x71, 0xa2, 0xd1, 0x8a, 0x3e,
    0x23, 0xf4, 0x98, 0x62, 0xa2, 0x8e, 0x6f, 0x23, 0xf6, 0x45, 0x2d, 0x72, 0x9f, 0x20, 0x2b, 0x2d,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LicenseEdition {
    Noncommercial,
    ProYearly,
    ProLifetime,
    Team,
    Enterprise,
}

impl LicenseEdition {
    pub fn is_commercial(self) -> bool {
        !matches!(self, Self::Noncommercial)
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Noncommercial => "个人非商业版（免费）",
            Self::ProYearly => "个人商业 Pro（按年订阅）",
            Self::ProLifetime => "个人商业 Pro（永久买断）",
            Self::Team => "团队商业版（含无头 CLI）",
            Self::Enterprise => "企业站点授权（含无头 CLI 与管控套件）",
        }
    }

    pub fn label_en(self) -> &'static str {
        match self {
            Self::Noncommercial => "Personal Noncommercial (Free)",
            Self::ProYearly => "Personal Commercial Pro (Yearly)",
            Self::ProLifetime => "Personal Commercial Pro (Lifetime)",
            Self::Team => "Team Commercial (incl. Headless CLI)",
            Self::Enterprise => "Enterprise Site License (CLI & Governance)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LicenseState {
    Noncommercial,
    Active,
    Expired,
    Revoked,
    Invalid,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevocationAttestationPayload {
    pub license_id: String,
    pub revoked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub checked_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CachedRevocationRecord {
    attestation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LicensePayload {
    pub license_id: String,
    pub product_id: String,
    pub edition: LicenseEdition,
    pub licensee: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// Number of licensed seats (`0` = unlimited site license for Enterprise).
    #[serde(default = "default_seats")]
    pub seats: u32,
    /// Epoch milliseconds when the certificate was issued.
    pub issued_at: u64,
    /// Epoch milliseconds when the subscription expires (`0` = perpetual).
    #[serde(default)]
    pub expires_at: u64,
    /// Epoch milliseconds until which major version upgrades are covered (`0` = same major only).
    #[serde(default)]
    pub maintenance_until: u64,
    #[serde(default)]
    pub features: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

fn default_seats() -> u32 {
    1
}

/// Pretty JSON wrapper for `.cdlic` offline certificate files.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LicenseFileEnvelope {
    pub format: String,
    pub product: String,
    pub token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub licensee: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edition: Option<LicenseEdition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LicenseStatusDto {
    pub state: LicenseState,
    pub edition: LicenseEdition,
    pub commercial: bool,
    pub verified_by_signature: bool,
    pub license_id: Option<String>,
    pub licensee: Option<String>,
    pub email: Option<String>,
    pub seats: u32,
    pub issued_at: u64,
    pub expires_at: u64,
    pub maintenance_until: u64,
    pub features: Vec<String>,
    pub order_id: Option<String>,
    pub notes: Option<String>,
    /// `"workspace"` | `"system"` | `"none"`
    pub source: String,
    pub source_path: Option<String>,
    pub error: Option<String>,
}

impl LicenseStatusDto {
    pub fn noncommercial() -> Self {
        Self {
            state: LicenseState::Noncommercial,
            edition: LicenseEdition::Noncommercial,
            commercial: false,
            verified_by_signature: false,
            license_id: None,
            licensee: None,
            email: None,
            seats: 0,
            issued_at: 0,
            expires_at: 0,
            maintenance_until: 0,
            features: Vec::new(),
            order_id: None,
            notes: None,
            source: "none".into(),
            source_path: None,
            error: None,
        }
    }
}

/// Extracts the raw `CLEARDIFF1.<payload>.<sig>` token from either:
/// 1. Plain single-line token text
/// 2. `.cdlic` JSON envelope (`{ "token": "CLEARDIFF1...." }`)
/// 3. PEM-style armored block (`-----BEGIN CLEARDIFF LICENSE----- ... -----END CLEARDIFF LICENSE-----`)
pub fn extract_license_token(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Err("授权凭证内容为空 / License content is empty".into());
    }
    if trimmed.starts_with('{') {
        let env: LicenseFileEnvelope = serde_json::from_str(trimmed)
            .map_err(|e| format!("无法解析 .cdlic JSON 授权文件 / Invalid .cdlic JSON: {e}"))?;
        let tok = env.token.trim();
        if tok.starts_with("CLEARDIFF1.") {
            return Ok(tok.to_string());
        }
        return Err("授权文件缺少有效 CLEARDIFF1 令牌 / Missing valid CLEARDIFF1 token".into());
    }
    // Armored PEM block or text containing a CLEARDIFF1 token line
    let mut joined = String::new();
    let mut in_block = false;
    for line in trimmed.lines() {
        let l = line.trim();
        if l.starts_with("-----BEGIN CLEARDIFF LICENSE-----") {
            in_block = true;
            continue;
        }
        if l.starts_with("-----END CLEARDIFF LICENSE-----") {
            break;
        }
        if in_block {
            joined.push_str(l);
        } else if l.starts_with("CLEARDIFF1.") {
            return Ok(l.to_string());
        }
    }
    let candidate = if in_block {
        joined.trim().to_string()
    } else {
        trimmed.split_whitespace().collect::<String>()
    };
    if candidate.starts_with("CLEARDIFF1.") {
        Ok(candidate)
    } else {
        Err("授权格式不正确，请提供 CLEARDIFF1 授权码或 .cdlic 离线证书文件 / Invalid license format (expected CLEARDIFF1 token or .cdlic file)".into())
    }
}

/// Cryptographically verifies an offline Ed25519 ClearDiff license token or `.cdlic` file content.
pub fn verify_license_content_with_key(
    raw: &str,
    pubkey_bytes: &[u8; 32],
    now_ms: u64,
) -> Result<(LicensePayload, LicenseState), String> {
    let token = extract_license_token(raw)?;
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 || parts[0] != LICENSE_PREFIX {
        return Err("授权令牌结构不完整 / Malformed license token".into());
    }
    let payload_b64 = parts[1];
    let sig_b64 = parts[2];

    let sig_bytes = URL_SAFE_NO_PAD
        .decode(sig_b64)
        .map_err(|_| "授权签名编码无效 / Invalid license signature encoding".to_string())?;
    let sig_array: [u8; 64] = sig_bytes
        .try_into()
        .map_err(|_| "授权签名长度无效 / Invalid Ed25519 signature length".to_string())?;
    let signature = Signature::from_bytes(&sig_array);

    let verifying_key = VerifyingKey::from_bytes(pubkey_bytes)
        .map_err(|_| "内置授权公钥异常 / Built-in verifying key error".to_string())?;

    let signing_input = format!("{LICENSE_PREFIX}.{payload_b64}");
    verifying_key
        .verify(signing_input.as_bytes(), &signature)
        .map_err(|_| {
            "授权数字签名校验未通过，请确认证书未被篡改 / Ed25519 signature verification failed"
                .to_string()
        })?;

    let payload_bytes = URL_SAFE_NO_PAD
        .decode(payload_b64)
        .map_err(|_| "授权载荷编码无效 / Invalid payload base64url".to_string())?;
    let payload: LicensePayload = serde_json::from_slice(&payload_bytes)
        .map_err(|e| format!("授权载荷内容损坏 / Corrupted license payload: {e}"))?;

    if payload.license_id.trim().is_empty()
        || payload.product_id.trim().is_empty()
        || payload.licensee.trim().is_empty()
    {
        return Err("授权凭证缺少必要字段 / License payload missing required fields".into());
    }
    if !payload.product_id.starts_with("cn.fwpt.cleardiff") {
        return Err(format!(
            "授权产品标识不匹配 ({}) / Product ID mismatch",
            payload.product_id
        ));
    }
    if !payload.edition.is_commercial() {
        return Err(
            "非商业凭证不可作为商业授权激活 / Noncommercial payload is not a commercial license"
                .into(),
        );
    }
    if payload.edition == LicenseEdition::ProYearly && payload.expires_at == 0 {
        return Err("按年授权缺少到期时间 / Yearly license missing expiration timestamp".into());
    }

    let state = if payload.expires_at > 0 && now_ms > payload.expires_at {
        LicenseState::Expired
    } else {
        LicenseState::Active
    };
    Ok((payload, state))
}

pub fn now_epoch_ms() -> u64 {
    Utc::now().timestamp_millis().max(0) as u64
}

pub fn verify_license_content(raw: &str) -> Result<(LicensePayload, LicenseState), String> {
    verify_license_content_with_key(raw, &DEFAULT_LICENSE_PUBLIC_KEY, now_epoch_ms())
}

/// Cryptographically verifies a signed `CLEARDIFF_REV1.<payload>.<sig>` revocation attestation
/// returned by `POST /api/v1/license/verify` so MitM proxies cannot forge revocations.
pub fn verify_revocation_attestation_with_key(
    token: &str,
    pubkey_bytes: &[u8; 32],
) -> Result<RevocationAttestationPayload, String> {
    let parts: Vec<&str> = token.trim().split('.').collect();
    if parts.len() != 3 || parts[0] != REVOCATION_PREFIX {
        return Err("吊销回执格式无效 / Malformed CLEARDIFF_REV1 attestation".into());
    }
    let payload_b64 = parts[1];
    let sig_b64 = parts[2];
    let sig_bytes = URL_SAFE_NO_PAD
        .decode(sig_b64)
        .map_err(|_| "吊销回执签名编码无效 / Invalid attestation signature encoding".to_string())?;
    let sig_array: [u8; 64] = sig_bytes
        .try_into()
        .map_err(|_| "吊销回执签名长度无效 / Invalid attestation signature length".to_string())?;
    let signature = Signature::from_bytes(&sig_array);
    let verifying_key = VerifyingKey::from_bytes(pubkey_bytes)
        .map_err(|_| "内置授权公钥异常 / Built-in verifying key error".to_string())?;
    let signing_input = format!("{REVOCATION_PREFIX}.{payload_b64}");
    verifying_key
        .verify(signing_input.as_bytes(), &signature)
        .map_err(|_| "吊销回执签名校验未通过 / Attestation signature verification failed".to_string())?;
    let payload_bytes = URL_SAFE_NO_PAD
        .decode(payload_b64)
        .map_err(|_| "吊销回执载荷编码无效 / Invalid attestation payload".to_string())?;
    let payload: RevocationAttestationPayload = serde_json::from_slice(&payload_bytes)
        .map_err(|e| format!("吊销回执内容损坏 / Corrupted attestation payload: {e}"))?;
    if payload.license_id.trim().is_empty() {
        return Err("吊销回执缺少 licenseId / Missing licenseId".into());
    }
    Ok(payload)
}

/// Verifies and caches a signed revocation attestation in `<workspace_dir>/license_revocation.json`.
pub fn apply_signed_revocation_attestation_with_key(
    workspace_dir: &Path,
    attestation: &str,
    pubkey_bytes: &[u8; 32],
) -> CoreResult<RevocationAttestationPayload> {
    let payload = verify_revocation_attestation_with_key(attestation, pubkey_bytes)
        .map_err(CoreError::InvalidInput)?;
    let cache_path = workspace_dir.join(REVOCATION_CACHE_FILE_NAME);
    if payload.revoked {
        let rec = CachedRevocationRecord {
            attestation: attestation.trim().to_string(),
        };
        let json = serde_json::to_string_pretty(&rec)
            .map_err(|e| CoreError::InvalidInput(e.to_string()))?;
        atomic_write_bytes(&cache_path, json.as_bytes())?;
    } else if cache_path.is_file() {
        // Require strictly newer checked_at timestamp so replaying an older pre-revocation
        // signed attestation cannot wipe a newer local revocation cache.
        if let Some(prev) = load_verified_revocation_with_key(workspace_dir, pubkey_bytes) {
            if prev.license_id == payload.license_id && payload.checked_at > prev.checked_at {
                let _ = std::fs::remove_file(&cache_path);
            }
        }
    }
    Ok(payload)
}

pub fn apply_signed_revocation_attestation(
    workspace_dir: &Path,
    attestation: &str,
) -> CoreResult<RevocationAttestationPayload> {
    apply_signed_revocation_attestation_with_key(
        workspace_dir,
        attestation,
        &DEFAULT_LICENSE_PUBLIC_KEY,
    )
}

fn load_verified_revocation_with_key(
    workspace_dir: &Path,
    pubkey_bytes: &[u8; 32],
) -> Option<RevocationAttestationPayload> {
    let cache_path = workspace_dir.join(REVOCATION_CACHE_FILE_NAME);
    let raw = std::fs::read_to_string(&cache_path).ok()?;
    let rec: CachedRevocationRecord = serde_json::from_str(&raw).ok()?;
    let payload = verify_revocation_attestation_with_key(&rec.attestation, pubkey_bytes).ok()?;
    if payload.revoked {
        Some(payload)
    } else {
        None
    }
}

/// Reads the raw `CLEARDIFF1.` token from the active workspace or system license file (if present).
pub fn read_active_license_token(workspace_dir: &Path) -> Option<String> {
    let ws_path = workspace_dir.join(LICENSE_FILE_NAME);
    if ws_path.is_file() {
        if let Ok(raw) = std::fs::read_to_string(&ws_path) {
            if let Ok(tok) = extract_license_token(&raw) {
                return Some(tok);
            }
        }
    }
    for sys_path in system_license_candidates() {
        if sys_path.is_file() {
            if let Ok(raw) = std::fs::read_to_string(&sys_path) {
                if let Ok(tok) = extract_license_token(&raw) {
                    return Some(tok);
                }
            }
        }
    }
    None
}

/// System-wide enterprise license locations (deployed by IT via GPO / SCCM / MDM / RPM / DEB).
pub fn system_license_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(env_path) = std::env::var("CLEARDIFF_LICENSE_PATH") {
        let trimmed = env_path.trim();
        if !trimmed.is_empty() {
            out.push(PathBuf::from(trimmed));
        }
    }
    #[cfg(target_os = "windows")]
    {
        let program_data =
            std::env::var("PROGRAMDATA").unwrap_or_else(|_| r"C:\ProgramData".to_string());
        out.push(
            PathBuf::from(program_data)
                .join("FWPT")
                .join("ClearDiff")
                .join(LICENSE_FILE_NAME),
        );
    }
    #[cfg(target_os = "macos")]
    {
        out.push(PathBuf::from(
            "/Library/Application Support/cn.fwpt.cleardiff/license.cdlic",
        ));
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        out.push(PathBuf::from("/etc/cleardiff/license.cdlic"));
    }
    out
}

fn status_from_verified(
    payload: LicensePayload,
    state: LicenseState,
    source: &str,
    source_path: Option<PathBuf>,
) -> LicenseStatusDto {
    LicenseStatusDto {
        state,
        edition: payload.edition,
        commercial: state == LicenseState::Active && payload.edition.is_commercial(),
        verified_by_signature: true,
        license_id: Some(payload.license_id),
        licensee: Some(payload.licensee),
        email: payload.email,
        seats: payload.seats,
        issued_at: payload.issued_at,
        expires_at: payload.expires_at,
        maintenance_until: payload.maintenance_until,
        features: payload.features,
        order_id: payload.order_id,
        notes: payload.notes,
        source: source.to_string(),
        source_path: source_path.map(|p| crate::clean_display_path(&p)),
        error: if state == LicenseState::Expired {
            Some(
                "商业订阅授权已到期，请续费或升级永久版 / Commercial subscription has expired"
                    .into(),
            )
        } else {
            None
        },
    }
}

fn load_from_path_with_key(
    path: &Path,
    source: &str,
    pubkey: &[u8; 32],
    now_ms: u64,
) -> Option<LicenseStatusDto> {
    let raw = std::fs::read_to_string(path).ok()?;
    match verify_license_content_with_key(&raw, pubkey, now_ms) {
        Ok((payload, state)) => Some(status_from_verified(
            payload,
            state,
            source,
            Some(path.to_path_buf()),
        )),
        Err(err) => Some(LicenseStatusDto {
            state: LicenseState::Invalid,
            edition: LicenseEdition::Noncommercial,
            commercial: false,
            verified_by_signature: false,
            license_id: None,
            licensee: None,
            email: None,
            seats: 0,
            issued_at: 0,
            expires_at: 0,
            maintenance_until: 0,
            features: Vec::new(),
            order_id: None,
            notes: None,
            source: source.to_string(),
            source_path: Some(crate::clean_display_path(path)),
            error: Some(err),
        }),
    }
}

/// Loads effective license status: checks `<workspace_dir>/license.cdlic` first, then enterprise
/// machine-wide candidates (`CLEARDIFF_LICENSE_PATH`, ProgramData / `/etc/cleardiff` / `/Library`).
pub fn load_license_status_with_key(
    workspace_dir: &Path,
    pubkey: &[u8; 32],
    now_ms: u64,
) -> LicenseStatusDto {
    let apply_revocation = |mut status: LicenseStatusDto| -> LicenseStatusDto {
        if let Some(ref lid) = status.license_id {
            if let Some(rev) = load_verified_revocation_with_key(workspace_dir, pubkey) {
                if rev.license_id == *lid && rev.revoked {
                    status.state = LicenseState::Revoked;
                    status.commercial = false;
                    let reason = rev.reason.unwrap_or_else(|| "refund".into());
                    status.error = Some(format!(
                        "该商业授权证书已被官方吊销（原因：{reason}），已自动恢复为非商业版 / Commercial license revoked ({reason})"
                    ));
                }
            }
        }
        status
    };

    let ws_path = workspace_dir.join(LICENSE_FILE_NAME);
    if ws_path.is_file() {
        if let Some(status) = load_from_path_with_key(&ws_path, "workspace", pubkey, now_ms) {
            return apply_revocation(status);
        }
    }
    for sys_path in system_license_candidates() {
        if sys_path.is_file() {
            if let Some(status) = load_from_path_with_key(&sys_path, "system", pubkey, now_ms) {
                return apply_revocation(status);
            }
        }
    }
    LicenseStatusDto::noncommercial()
}

pub fn load_license_status(workspace_dir: &Path) -> LicenseStatusDto {
    load_license_status_with_key(workspace_dir, &DEFAULT_LICENSE_PUBLIC_KEY, now_epoch_ms())
}

/// Verifies and persists a license token or `.cdlic` certificate into `<workspace_dir>/license.cdlic`.
pub fn install_license_with_key(
    workspace_dir: &Path,
    raw: &str,
    pubkey: &[u8; 32],
    now_ms: u64,
) -> CoreResult<LicenseStatusDto> {
    let token = extract_license_token(raw).map_err(CoreError::InvalidInput)?;
    let (payload, state) =
        verify_license_content_with_key(&token, pubkey, now_ms).map_err(CoreError::InvalidInput)?;
    let envelope = LicenseFileEnvelope {
        format: LICENSE_FORMAT_ID.into(),
        product: "ClearDiff".into(),
        token,
        licensee: Some(payload.licensee.clone()),
        edition: Some(payload.edition),
        license_id: Some(payload.license_id.clone()),
    };
    let json = serde_json::to_string_pretty(&envelope)
        .map_err(|e| CoreError::InvalidInput(e.to_string()))?;
    let dest = workspace_dir.join(LICENSE_FILE_NAME);
    atomic_write_bytes(&dest, json.as_bytes())?;
    Ok(status_from_verified(
        payload,
        state,
        "workspace",
        Some(dest),
    ))
}

pub fn install_license(workspace_dir: &Path, raw: &str) -> CoreResult<LicenseStatusDto> {
    install_license_with_key(
        workspace_dir,
        raw,
        &DEFAULT_LICENSE_PUBLIC_KEY,
        now_epoch_ms(),
    )
}

/// Removes the user's workspace license file (system-wide enterprise licenses remain intact).
pub fn remove_workspace_license(workspace_dir: &Path) -> CoreResult<LicenseStatusDto> {
    let dest = workspace_dir.join(LICENSE_FILE_NAME);
    if dest.is_file() {
        std::fs::remove_file(&dest)?;
    }
    Ok(load_license_status(workspace_dir))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn make_test_key() -> (SigningKey, [u8; 32]) {
        let seed = [0x42u8; 32];
        let sk = SigningKey::from_bytes(&seed);
        let pk = sk.verifying_key().to_bytes();
        (sk, pk)
    }

    fn sign_payload(sk: &SigningKey, payload: &LicensePayload) -> String {
        let json = serde_json::to_vec(payload).unwrap();
        let b64 = URL_SAFE_NO_PAD.encode(&json);
        let msg = format!("{LICENSE_PREFIX}.{b64}");
        let sig = sk.sign(msg.as_bytes());
        let sig_b64 = URL_SAFE_NO_PAD.encode(sig.to_bytes());
        format!("{msg}.{sig_b64}")
    }

    #[test]
    fn verifies_valid_lifetime_and_yearly_and_rejects_tampered() {
        let (sk, pk) = make_test_key();
        let now = 1_800_000_000_000u64;

        let lifetime = LicensePayload {
            license_id: "CD-2026-0001".into(),
            product_id: "cn.fwpt.cleardiff.pro.lifetime".into(),
            edition: LicenseEdition::ProLifetime,
            licensee: "张三".into(),
            email: Some("dev@example.com".into()),
            seats: 1,
            issued_at: now - 10_000,
            expires_at: 0,
            maintenance_until: now + 365 * 86_400_000,
            features: vec!["desktop".into()],
            order_id: Some("CDORD-1001".into()),
            notes: None,
        };
        let tok = sign_payload(&sk, &lifetime);
        let (parsed, state) = verify_license_content_with_key(&tok, &pk, now).unwrap();
        assert_eq!(state, LicenseState::Active);
        assert_eq!(parsed.licensee, "张三");
        assert_eq!(parsed.edition, LicenseEdition::ProLifetime);

        // Tampering payload fails signature check
        let mut parts: Vec<&str> = tok.split('.').collect();
        let mut tampered_payload = lifetime.clone();
        tampered_payload.seats = 999;
        let bad_b64 = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&tampered_payload).unwrap());
        parts[1] = &bad_b64;
        let bad_tok = parts.join(".");
        assert!(verify_license_content_with_key(&bad_tok, &pk, now).is_err());

        // Expired yearly subscription returns LicenseState::Expired
        let expired = LicensePayload {
            license_id: "CD-2026-0002".into(),
            product_id: "cn.fwpt.cleardiff.pro.yearly".into(),
            edition: LicenseEdition::ProYearly,
            licensee: "李四".into(),
            email: None,
            seats: 1,
            issued_at: now - 400 * 86_400_000,
            expires_at: now - 1_000,
            maintenance_until: now - 1_000,
            features: vec!["desktop".into()],
            order_id: None,
            notes: None,
        };
        let exp_tok = sign_payload(&sk, &expired);
        let (_, exp_state) = verify_license_content_with_key(&exp_tok, &pk, now).unwrap();
        assert_eq!(exp_state, LicenseState::Expired);
    }

    #[test]
    fn installs_cdlic_json_and_armored_pem_into_workspace() {
        let (sk, pk) = make_test_key();
        let now = 1_800_000_000_000u64;
        let team = LicensePayload {
            license_id: "CD-TEAM-0099".into(),
            product_id: "cn.fwpt.cleardiff.team.seat".into(),
            edition: LicenseEdition::Team,
            licensee: "FWPT 研发中心".into(),
            email: Some("it@example.cn".into()),
            seats: 15,
            issued_at: now,
            expires_at: 0,
            maintenance_until: now + 365 * 86_400_000,
            features: vec!["desktop".into(), "cli".into()],
            order_id: Some("PO-2026-88".into()),
            notes: None,
        };
        let tok = sign_payload(&sk, &team);
        let armored = format!(
            "-----BEGIN CLEARDIFF LICENSE-----\n{}\n-----END CLEARDIFF LICENSE-----\n",
            tok
        );

        let tmp = std::env::temp_dir().join(format!("cd-lic-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let installed = install_license_with_key(&tmp, &armored, &pk, now).unwrap();
        assert_eq!(installed.state, LicenseState::Active);
        assert!(installed.commercial);
        assert_eq!(installed.seats, 15);
        assert_eq!(installed.source, "workspace");

        let reloaded = load_license_status_with_key(&tmp, &pk, now);
        assert_eq!(reloaded.state, LicenseState::Active);
        assert_eq!(reloaded.license_id.as_deref(), Some("CD-TEAM-0099"));

        // Signed revocation attestation transitions active license to Revoked
        let rev_payload = RevocationAttestationPayload {
            license_id: "CD-TEAM-0099".into(),
            revoked: true,
            reason: Some("refund".into()),
            checked_at: now + 5_000,
        };
        let rev_b64 = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&rev_payload).unwrap());
        let rev_input = format!("{REVOCATION_PREFIX}.{rev_b64}");
        let rev_sig = sk.sign(rev_input.as_bytes());
        let rev_tok = format!("{rev_input}.{}", URL_SAFE_NO_PAD.encode(rev_sig.to_bytes()));
        apply_signed_revocation_attestation_with_key(&tmp, &rev_tok, &pk).unwrap();

        let revoked_status = load_license_status_with_key(&tmp, &pk, now + 6_000);
        assert_eq!(revoked_status.state, LicenseState::Revoked);
        assert!(!revoked_status.commercial);
        assert!(revoked_status
            .error
            .as_deref()
            .unwrap_or("")
            .contains("吊销"));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
