//! Enterprise IT managed policy (`policy.json`) loader and preference enforcement.
//!
//! IT administrators can deploy a read-only JSON policy file via GPO / SCCM / MDM / RPM / DEB:
//! - Windows: `C:\ProgramData\FWPT\ClearDiff\policy.json`
//! - macOS:   `/Library/Application Support/cn.fwpt.cleardiff/policy.json`
//! - Linux:   `/etc/cleardiff/policy.json`
//! - Portable / Override: `<exe_dir>/cleardiff-policy.json` or `CLEARDIFF_POLICY_PATH`

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::session::AppPreferences;

pub const DEFAULT_MAX_TEXT_FILE_MB: u32 = 64;
pub const MIN_CONFIGURABLE_TEXT_FILE_MB: u32 = 16;
pub const MAX_CONFIGURABLE_TEXT_FILE_MB: u32 = 512;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EnterprisePolicy {
    /// Display name of the managing organization (shown in About & Preferences).
    pub organization_name: Option<String>,
    /// When `true`, forces `checkUpdates = false` and prevents users from enabling network update checks.
    pub disable_update_checks: Option<bool>,
    /// When `true`, forces `permanentDelete = false` so deletions always go to OS Recycle Bin / Trash.
    pub disable_permanent_delete: Option<bool>,
    /// When `true`, surfaces a compliance notice when no valid commercial certificate is installed.
    pub require_commercial_license: Option<bool>,
    /// When `true`, locks local operation audit logging (`audit.jsonl`) ON.
    pub enable_audit_log: Option<bool>,
    /// Optional custom path (file or directory) for compliance audit logs.
    pub audit_log_path: Option<String>,
    /// Upper cap (in MB) for text/document comparison files (16..=512 MB).
    pub max_text_file_mb: Option<u32>,
    /// Optional private intranet update manifest URL (replaces public `fwpt.cn` mirror).
    pub update_endpoint_url: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectivePolicyDto {
    pub active: bool,
    pub source_path: Option<String>,
    pub organization_name: Option<String>,
    pub disable_update_checks: bool,
    pub disable_permanent_delete: bool,
    pub require_commercial_license: bool,
    pub enable_audit_log: bool,
    pub audit_log_path: Option<String>,
    pub max_text_file_mb: Option<u32>,
    pub update_endpoint_url: Option<String>,
    pub locked_fields: Vec<String>,
}

pub fn policy_candidate_paths(exe_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    // Admin-owned system-wide policy locations MUST take precedence over user-settable env vars
    // so an unprivileged user cannot bypass mandatory IT policy locks via `CLEARDIFF_POLICY_PATH`.
    #[cfg(target_os = "windows")]
    {
        // Prefer canonical fixed `C:\ProgramData` first before env-overridable `PROGRAMDATA`.
        paths.push(
            PathBuf::from(r"C:\ProgramData")
                .join("FWPT")
                .join("ClearDiff")
                .join("policy.json"),
        );
        if let Ok(program_data) = std::env::var("PROGRAMDATA") {
            let trimmed = program_data.trim();
            if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case(r"C:\ProgramData") {
                paths.push(
                    PathBuf::from(trimmed)
                        .join("FWPT")
                        .join("ClearDiff")
                        .join("policy.json"),
                );
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        paths.push(PathBuf::from(
            "/Library/Application Support/cn.fwpt.cleardiff/policy.json",
        ));
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        paths.push(PathBuf::from("/etc/cleardiff/policy.json"));
    }
    if let Ok(raw) = std::env::var("CLEARDIFF_POLICY_PATH") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            paths.push(PathBuf::from(trimmed));
        }
    }
    if let Some(dir) = exe_dir {
        paths.push(dir.join("cleardiff-policy.json"));
    }
    paths
}

pub fn load_policy_from_path(path: &Path) -> Option<EffectivePolicyDto> {
    let raw = std::fs::read_to_string(path).ok()?;
    let parsed: EnterprisePolicy = serde_json::from_str(&raw).ok()?;
    Some(to_effective_dto(parsed, Some(path)))
}

pub fn to_effective_dto(policy: EnterprisePolicy, source: Option<&Path>) -> EffectivePolicyDto {
    let mut locked = Vec::new();
    let disable_update_checks = policy.disable_update_checks.unwrap_or(false);
    if policy.disable_update_checks.is_some() {
        locked.push("checkUpdates".into());
    }
    let disable_permanent_delete = policy.disable_permanent_delete.unwrap_or(false);
    if policy.disable_permanent_delete.is_some() {
        locked.push("permanentDelete".into());
    }
    let enable_audit_log = policy.enable_audit_log.unwrap_or(false);
    if policy.enable_audit_log.is_some() {
        locked.push("enableAuditLog".into());
    }
    let max_text_file_mb = policy
        .max_text_file_mb
        .map(|mb| mb.clamp(MIN_CONFIGURABLE_TEXT_FILE_MB, MAX_CONFIGURABLE_TEXT_FILE_MB));
    if max_text_file_mb.is_some() {
        locked.push("maxTextFileMb".into());
    }
    let update_endpoint_url = policy
        .update_endpoint_url
        .map(|s| s.trim().to_string())
        .filter(|s| s.starts_with("https://") || s.starts_with("http://"));
    if update_endpoint_url.is_some() {
        locked.push("updateEndpointUrl".into());
    }
    let require_commercial_license = policy.require_commercial_license.unwrap_or(false);

    EffectivePolicyDto {
        active: source.is_some()
            || !locked.is_empty()
            || require_commercial_license
            || policy.organization_name.is_some(),
        source_path: source.map(crate::clean_display_path),
        organization_name: policy
            .organization_name
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        disable_update_checks,
        disable_permanent_delete,
        require_commercial_license,
        enable_audit_log,
        audit_log_path: policy
            .audit_log_path
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        max_text_file_mb,
        update_endpoint_url,
        locked_fields: locked,
    }
}

pub fn load_enterprise_policy() -> EffectivePolicyDto {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    for cand in policy_candidate_paths(exe_dir.as_deref()) {
        if cand.is_file() {
            if let Some(dto) = load_policy_from_path(&cand) {
                return dto;
            }
        }
    }
    EffectivePolicyDto::default()
}

/// Applies enterprise policy locks onto user preferences so locked settings can never be bypassed.
pub fn enforce_policy_on_preferences(prefs: &mut AppPreferences, policy: &EffectivePolicyDto) {
    if policy.disable_update_checks {
        prefs.check_updates = false;
        prefs.allow_anonymous_telemetry = false;
        prefs.online_license_revocation_check = false;
    }
    if policy.disable_permanent_delete {
        prefs.permanent_delete = false;
    }
    if policy.enable_audit_log {
        prefs.enable_audit_log = true;
    }
    let clamped_pref = prefs
        .max_text_file_mb
        .clamp(MIN_CONFIGURABLE_TEXT_FILE_MB, MAX_CONFIGURABLE_TEXT_FILE_MB);
    prefs.max_text_file_mb = match policy.max_text_file_mb {
        Some(cap) => clamped_pref.min(cap),
        None => clamped_pref,
    };
}

/// Computes the effective text file size limit in bytes from preferences + enterprise policy.
pub fn effective_text_limit_bytes(prefs: &AppPreferences, policy: &EffectivePolicyDto) -> u64 {
    let pref_mb = prefs
        .max_text_file_mb
        .clamp(MIN_CONFIGURABLE_TEXT_FILE_MB, MAX_CONFIGURABLE_TEXT_FILE_MB);
    let final_mb = match policy.max_text_file_mb {
        Some(cap) => pref_mb.min(cap),
        None => pref_mb,
    };
    u64::from(final_mb) * 1024 * 1024
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_enterprise_policy_locks_on_preferences() {
        let policy = to_effective_dto(
            EnterprisePolicy {
                organization_name: Some("某某信创研究院".into()),
                disable_update_checks: Some(true),
                disable_permanent_delete: Some(true),
                require_commercial_license: Some(true),
                enable_audit_log: Some(true),
                audit_log_path: None,
                max_text_file_mb: Some(128),
                update_endpoint_url: None,
            },
            None,
        );
        let mut prefs = AppPreferences {
            check_updates: true,
            permanent_delete: true,
            enable_audit_log: false,
            max_text_file_mb: 256,
            ..Default::default()
        };
        enforce_policy_on_preferences(&mut prefs, &policy);
        assert!(!prefs.check_updates);
        assert!(!prefs.permanent_delete);
        assert!(prefs.enable_audit_log);
        assert_eq!(prefs.max_text_file_mb, 128);
        assert!(policy.locked_fields.contains(&"checkUpdates".to_string()));
        assert!(policy
            .locked_fields
            .contains(&"permanentDelete".to_string()));
    }
}
