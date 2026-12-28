//! Persistence for remote connection profiles (`remote_profiles.json` atomic write)
//! with sensitive secrets (`RemoteSecret`) isolated in `credential_store` (OS keyring / RAM portable).

use std::fs;
use std::path::{Path, PathBuf};

use cleardiff_core::atomic_write_bytes;
use cleardiff_remote::{parse_remote_uri, RemoteProfile, RemoteSecret};
use uuid::Uuid;

use crate::credential_store;

const REMOTE_KEYRING_SERVICE: &str = "cn.fwpt.cleardiff.remote";
const PROFILES_FILE: &str = "remote_profiles.json";

fn profiles_path(workspace_dir: &Path) -> PathBuf {
    workspace_dir.join(PROFILES_FILE)
}

pub(crate) fn load_profiles_raw(workspace_dir: &Path) -> Vec<RemoteProfile> {
    let raw = match fs::read_to_string(profiles_path(workspace_dir)) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

pub fn load_profiles(workspace_dir: &Path, portable: bool) -> Vec<RemoteProfile> {
    let mut profiles = load_profiles_raw(workspace_dir);
    for p in &mut profiles {
        p.has_secret = credential_store::load_secret(
            REMOTE_KEYRING_SERVICE,
            &p.id,
            workspace_dir,
            portable,
        )
        .is_some();
    }
    profiles
}

fn save_profiles_list(workspace_dir: &Path, profiles: &[RemoteProfile]) -> Result<(), String> {
    let json = serde_json::to_string_pretty(profiles).map_err(|e| e.to_string())?;
    atomic_write_bytes(&profiles_path(workspace_dir), json.as_bytes())
        .map_err(|e| format!("保存远程配置失败: {e}"))
}

pub fn upsert_profile(
    workspace_dir: &Path,
    portable: bool,
    mut profile: RemoteProfile,
    secret_opt: Option<RemoteSecret>,
) -> Result<RemoteProfile, String> {
    if profile.name.trim().is_empty() {
        return Err("连接名称不能为空 / Profile name is required".into());
    }
    if profile.id.trim().is_empty() {
        profile.id = format!("rem-{}", &Uuid::new_v4().simple().to_string()[..10]);
    } else {
        profile.id = profile
            .id
            .trim()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if profile.id.is_empty() {
            profile.id = format!("rem-{}", &Uuid::new_v4().simple().to_string()[..10]);
        }
    }
    if profile.port == 0 {
        profile.port = profile.protocol.default_port();
    }

    if let Some(sec) = secret_opt {
        if sec.has_any_secret() {
            let raw = serde_json::to_string(&sec).map_err(|e| e.to_string())?;
            credential_store::store_secret(
                REMOTE_KEYRING_SERVICE,
                &profile.id,
                &raw,
                workspace_dir,
                portable,
            )?;
            profile.has_secret = true;
        }
    }
    profile.has_secret = credential_store::load_secret(
        REMOTE_KEYRING_SERVICE,
        &profile.id,
        workspace_dir,
        portable,
    )
    .is_some();

    let mut list = load_profiles_raw(workspace_dir);
    if let Some(slot) = list.iter_mut().find(|p| p.id == profile.id) {
        *slot = profile.clone();
    } else {
        list.push(profile.clone());
    }
    save_profiles_list(workspace_dir, &list)?;
    Ok(profile)
}

pub fn delete_profile(workspace_dir: &Path, portable: bool, id: &str) -> Result<bool, String> {
    let mut list = load_profiles_raw(workspace_dir);
    let before = list.len();
    list.retain(|p| p.id != id);
    credential_store::delete_secret(REMOTE_KEYRING_SERVICE, id, workspace_dir, portable);
    if list.len() != before {
        save_profiles_list(workspace_dir, &list)?;
        return Ok(true);
    }
    Ok(false)
}

pub fn load_secret_for_profile(
    workspace_dir: &Path,
    portable: bool,
    profile_id: &str,
) -> RemoteSecret {
    credential_store::load_secret(REMOTE_KEYRING_SERVICE, profile_id, workspace_dir, portable)
        .and_then(|(raw, _)| serde_json::from_str::<RemoteSecret>(&raw).ok())
        .unwrap_or_default()
}

pub fn load_profile_with_secret(
    workspace_dir: &Path,
    portable: bool,
    profile_id: &str,
) -> Result<(RemoteProfile, RemoteSecret), String> {
    let clean_id = profile_id.trim();
    let profiles = load_profiles_raw(workspace_dir);
    let mut profile = profiles
        .into_iter()
        .find(|p| p.id == clean_id)
        .ok_or_else(|| {
            format!(
                "未找到远程连接配置 ({clean_id})，请先在「远程连接」中配置 / Remote profile not found"
            )
        })?;
    let secret = load_secret_for_profile(workspace_dir, portable, &profile.id);
    profile.has_secret = secret.has_any_secret();
    Ok((profile, secret))
}

pub fn resolve_remote_uri(
    workspace_dir: &Path,
    portable: bool,
    uri: &str,
) -> Result<(RemoteProfile, RemoteSecret, String), String> {
    let (profile_id, sub_path) =
        parse_remote_uri(uri).ok_or_else(|| format!("无效的远程路径: {uri}"))?;
    let (profile, secret) = load_profile_with_secret(workspace_dir, portable, &profile_id)?;
    Ok((profile, secret, sub_path))
}
