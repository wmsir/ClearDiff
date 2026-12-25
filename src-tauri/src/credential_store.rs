//! Cross-platform secure credential storage for ClearDiff.
//!
//! Security tiers:
//! 1. **Portable mode (`portable == true`)**: secrets are held strictly in process RAM
//!    (`MEMORY_VAULT`) and NEVER written to the portable directory (USB drive) or left
//!    behind on a borrowed host machine.
//! 2. **Installed desktop mode (`portable == false`)**: secrets are stored in the native
//!    OS credential store via `keyring` (Windows Credential Manager, macOS Keychain,
//!    Linux Secret Service / Kernel Keyutils), transparently chunked to stay well under
//!    Windows' 2,560-byte `CRED_MAX_CREDENTIAL_BLOB_SIZE` limit.
//! 3. **Headless / no-keyring fallback (non-portable only)**: if the OS has no active
//!    secret daemon (e.g. minimal Linux containers), secrets are encrypted at rest with
//!    NIST-standard **AES-256-GCM AEAD** (`aes-gcm`) keyed via **HKDF-SHA256** (`hkdf`)
//!    with CSPRNG salt & 96-bit nonce (`getrandom`), persisted atomically via
//!    `cleardiff_core::atomic_write_bytes` with `0600` permissions on Unix. Plaintext tokens
//!    are never written to disk.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use hkdf::Hkdf;
use sha2::{Digest, Sha256};

const MAGIC_V1: &[u8; 8] = b"CDVLT01\0";
const MAGIC_V2: &[u8; 8] = b"CDVLT02\0";
const MAGIC_V3: &[u8; 8] = b"CDVLT03\0";
const MASTER_KEY_FILE: &str = ".master.key";
const KEYRING_CHUNK_BYTES: usize = 1_800;
const MAX_KEYRING_CHUNKS: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialStorageMode {
    OsKeyring,
    MemoryPortable,
    EncryptedFallback,
    None,
}

impl CredentialStorageMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OsKeyring => "osKeyring",
            Self::MemoryPortable => "memoryPortable",
            Self::EncryptedFallback => "encryptedFallback",
            Self::None => "none",
        }
    }
}

fn memory_vault() -> &'static Mutex<HashMap<(String, String), String>> {
    static VAULT: OnceLock<Mutex<HashMap<(String, String), String>>> = OnceLock::new();
    VAULT.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Best-effort zero-overwrite before removing a legacy plaintext credential file.
pub fn shred_and_remove_file(path: &Path) {
    if !path.is_file() {
        return;
    }
    if let Ok(meta) = fs::metadata(path) {
        let len = (meta.len() as usize).min(1024 * 1024);
        if len > 0 {
            if let Ok(mut f) = OpenOptions::new().write(true).open(path) {
                let zeros = vec![0u8; len];
                let _ = f.write_all(&zeros);
                let _ = f.sync_all();
            }
        }
    }
    let _ = fs::remove_file(path);
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let h = Sha256::digest(key);
        k_block[..32].copy_from_slice(&h);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }
    let mut i_pad = [0x36u8; 64];
    let mut o_pad = [0x5cu8; 64];
    for i in 0..64 {
        i_pad[i] ^= k_block[i];
        o_pad[i] ^= k_block[i];
    }
    let mut inner = Sha256::new();
    inner.update(i_pad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(o_pad);
    outer.update(inner_hash);
    outer.finalize().into()
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn host_machine_entropy(workspace_dir: &Path) -> Vec<u8> {
    let mut buf = Vec::with_capacity(256);
    buf.extend_from_slice(b"cleardiff-vault-v1|");
    if let Ok(mid) = fs::read_to_string("/etc/machine-id") {
        buf.extend_from_slice(mid.trim().as_bytes());
    }
    buf.push(b'|');
    for env_key in ["USERNAME", "USER", "COMPUTERNAME", "HOSTNAME", "USERDOMAIN"] {
        if let Ok(v) = std::env::var(env_key) {
            buf.extend_from_slice(v.as_bytes());
            buf.push(b'|');
        }
    }
    buf.extend_from_slice(workspace_dir.to_string_lossy().as_bytes());
    buf
}

fn fill_csprng(buf: &mut [u8]) -> Result<(), String> {
    getrandom::getrandom(buf)
        .map_err(|e| format!("系统随机数生成器不可用: {e} / OS CSPRNG unavailable: {e}"))
}

fn derive_aead_key_v2(master_entropy: &[u8], salt: &[u8; 32]) -> [u8; 32] {
    let hk = Hkdf::<Sha256>::new(Some(salt), master_entropy);
    let mut key = [0u8; 32];
    hk.expand(b"cleardiff-vault-aes256gcm-v2", &mut key)
        .expect("32-byte HKDF output is always valid for SHA-256");
    key
}

fn ensure_private_dir(dir: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        if !dir.exists() {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .map_err(|e| format!("创建安全目录失败: {e}"))?;
        }
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
        Ok(())
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(dir).map_err(|e| format!("创建安全目录失败: {e}"))
    }
}

/// Atomically writes sensitive bytes with `0600` permissions from file creation onward on Unix,
/// closing the `0644 -> chmod 0600` TOCTOU window.
fn atomic_write_private_bytes(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "无效凭证文件路径 / Invalid credential path".to_string())?;
    ensure_private_dir(parent)?;
    let mut rand_suffix = [0u8; 8];
    let _ = getrandom::getrandom(&mut rand_suffix);
    let suffix_hex: String = rand_suffix.iter().map(|b| format!("{b:02x}")).collect();
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("vault");
    let tmp_path = parent.join(format!(".{file_name}.{suffix_hex}.tmp"));

    let mut opts = OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts
        .open(&tmp_path)
        .map_err(|e| format!("创建临时凭证文件失败: {e}"))?;
    if let Err(e) = f.write_all(bytes).and_then(|()| f.sync_all()) {
        drop(f);
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("写入凭证文件失败: {e}"));
    }
    drop(f);
    if let Err(e) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("替换凭证文件失败: {e}"));
    }
    Ok(())
}

fn load_or_create_vault_master_key(workspace_dir: &Path) -> Result<[u8; 32], String> {
    let key_path = workspace_dir.join(".vault").join(MASTER_KEY_FILE);
    if let Ok(existing) = fs::read(&key_path) {
        if existing.len() == 32 {
            let mut key = [0u8; 32];
            key.copy_from_slice(&existing);
            return Ok(key);
        }
    }
    let mut key = [0u8; 32];
    fill_csprng(&mut key)?;
    atomic_write_private_bytes(&key_path, &key)?;
    Ok(key)
}

fn load_vault_master_key_if_present(workspace_dir: &Path) -> Option<[u8; 32]> {
    let key_path = workspace_dir.join(".vault").join(MASTER_KEY_FILE);
    let existing = fs::read(&key_path).ok()?;
    if existing.len() != 32 {
        return None;
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&existing);
    Some(key)
}

fn derive_aead_key_v3(master_key: &[u8; 32], machine_entropy: &[u8], salt: &[u8; 32]) -> [u8; 32] {
    let mut ikm = Vec::with_capacity(32 + machine_entropy.len());
    ikm.extend_from_slice(master_key);
    ikm.extend_from_slice(machine_entropy);
    let hk = Hkdf::<Sha256>::new(Some(salt), &ikm);
    let mut key = [0u8; 32];
    hk.expand(b"cleardiff-vault-aes256gcm-v3", &mut key)
        .expect("32-byte HKDF output is always valid for SHA-256");
    key
}

fn seal_fallback_bytes(plaintext: &[u8], workspace_dir: &Path) -> Result<Vec<u8>, String> {
    let mut salt = [0u8; 32];
    fill_csprng(&mut salt)?;
    let mut nonce_bytes = [0u8; 12];
    fill_csprng(&mut nonce_bytes)?;

    let master_key = load_or_create_vault_master_key(workspace_dir)?;
    let entropy = host_machine_entropy(workspace_dir);
    let key = derive_aead_key_v3(&master_key, &entropy, &salt);
    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|e| format!("初始化 AES-256-GCM 失败: {e} / Failed to init AES-256-GCM: {e}"))?;

    let mut header = Vec::with_capacity(8 + 32 + 12);
    header.extend_from_slice(MAGIC_V3);
    header.extend_from_slice(&salt);
    header.extend_from_slice(&nonce_bytes);

    let nonce = Nonce::from_slice(&nonce_bytes);
    let ciphertext = cipher
        .encrypt(
            nonce,
            Payload {
                msg: plaintext,
                aad: &header,
            },
        )
        .map_err(|e| format!("AES-256-GCM 加密失败: {e} / AES-256-GCM encryption failed: {e}"))?;

    let mut out = Vec::with_capacity(header.len() + ciphertext.len());
    out.extend_from_slice(&header);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

fn open_fallback_bytes_v3(blob: &[u8], workspace_dir: &Path) -> Option<Vec<u8>> {
    if blob.len() < 8 + 32 + 12 + 16 || &blob[..8] != MAGIC_V3 {
        return None;
    }
    let header = &blob[..52];
    let mut salt = [0u8; 32];
    salt.copy_from_slice(&header[8..40]);
    let nonce = Nonce::from_slice(&header[40..52]);
    let ciphertext = &blob[52..];

    let master_key = load_vault_master_key_if_present(workspace_dir)?;
    let entropy = host_machine_entropy(workspace_dir);
    let key = derive_aead_key_v3(&master_key, &entropy, &salt);
    let cipher = Aes256Gcm::new_from_slice(&key).ok()?;
    cipher
        .decrypt(
            nonce,
            Payload {
                msg: ciphertext,
                aad: header,
            },
        )
        .ok()
}

fn open_fallback_bytes_v2(blob: &[u8], workspace_dir: &Path) -> Option<Vec<u8>> {
    // Header: 8-byte MAGIC_V2 + 32-byte salt + 12-byte nonce + >=16-byte GCM tag
    if blob.len() < 8 + 32 + 12 + 16 || &blob[..8] != MAGIC_V2 {
        return None;
    }
    let header = &blob[..52];
    let mut salt = [0u8; 32];
    salt.copy_from_slice(&header[8..40]);
    let nonce = Nonce::from_slice(&header[40..52]);
    let ciphertext = &blob[52..];

    let entropy = host_machine_entropy(workspace_dir);
    let key = derive_aead_key_v2(&entropy, &salt);
    let cipher = Aes256Gcm::new_from_slice(&key).ok()?;
    cipher
        .decrypt(
            nonce,
            Payload {
                msg: ciphertext,
                aad: header,
            },
        )
        .ok()
}

/// Legacy read-only decoder for `CDVLT01` vault blobs created by v1.3.2 so existing headless
/// installs migrate seamlessly to standard AES-256-GCM (`CDVLT02`) on next read.
fn open_legacy_v1_bytes(blob: &[u8], workspace_dir: &Path) -> Option<Vec<u8>> {
    if blob.len() < 8 + 32 + 16 + 32 || &blob[..8] != MAGIC_V1 {
        return None;
    }
    let body_len = blob.len() - 32;
    let body = &blob[..body_len];
    let tag = &blob[body_len..];
    let mut salt = [0u8; 32];
    salt.copy_from_slice(&body[8..40]);
    let mut nonce = [0u8; 16];
    nonce.copy_from_slice(&body[40..56]);
    let ciphertext = &body[56..];

    let entropy = host_machine_entropy(workspace_dir);
    let (enc_key, mac_key) = derive_legacy_subkeys(&entropy, &salt);
    let expected_tag = hmac_sha256(&mac_key, body);
    if !constant_time_eq(tag, &expected_tag) {
        return None;
    }
    Some(legacy_xor_keystream(&enc_key, &nonce, ciphertext))
}

fn open_fallback_bytes(blob: &[u8], workspace_dir: &Path) -> Option<(Vec<u8>, bool)> {
    if blob.starts_with(MAGIC_V3) {
        open_fallback_bytes_v3(blob, workspace_dir).map(|plain| (plain, false))
    } else if blob.starts_with(MAGIC_V2) {
        open_fallback_bytes_v2(blob, workspace_dir).map(|plain| (plain, true))
    } else if blob.starts_with(MAGIC_V1) {
        open_legacy_v1_bytes(blob, workspace_dir).map(|plain| (plain, true))
    } else {
        None
    }
}

fn derive_legacy_subkeys(master_entropy: &[u8], salt: &[u8; 32]) -> ([u8; 32], [u8; 32]) {
    let mut enc_input = Vec::with_capacity(master_entropy.len() + 48);
    enc_input.extend_from_slice(b"enc|");
    enc_input.extend_from_slice(salt);
    enc_input.extend_from_slice(master_entropy);
    let enc_key: [u8; 32] = Sha256::digest(&enc_input).into();

    let mut mac_input = Vec::with_capacity(master_entropy.len() + 48);
    mac_input.extend_from_slice(b"mac|");
    mac_input.extend_from_slice(salt);
    mac_input.extend_from_slice(master_entropy);
    let mac_key: [u8; 32] = Sha256::digest(&mac_input).into();
    (enc_key, mac_key)
}

fn legacy_xor_keystream(enc_key: &[u8; 32], nonce: &[u8; 16], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut counter: u64 = 0;
    for chunk in data.chunks(32) {
        let mut h = Sha256::new();
        h.update(enc_key);
        h.update(nonce);
        h.update(counter.to_be_bytes());
        let block = h.finalize();
        for (i, &b) in chunk.iter().enumerate() {
            out.push(b ^ block[i]);
        }
        counter = counter.wrapping_add(1);
    }
    out
}

fn fallback_file_path(workspace_dir: &Path, service: &str, key: &str) -> PathBuf {
    let mut h = Sha256::new();
    h.update(service.as_bytes());
    h.update(b"::");
    h.update(key.as_bytes());
    let digest = h.finalize();
    let hex: String = digest.iter().take(16).map(|b| format!("{b:02x}")).collect();
    workspace_dir.join(".vault").join(format!("{hex}.enc"))
}

fn keyring_store_chunked(service: &str, key: &str, value: &str) -> Result<(), String> {
    let raw = value.as_bytes();
    let chunks: Vec<&[u8]> = if raw.is_empty() {
        vec![&[]]
    } else {
        raw.chunks(KEYRING_CHUNK_BYTES).collect()
    };
    if chunks.len() > MAX_KEYRING_CHUNKS {
        return Err("凭证体积超出系统凭据库限制".into());
    }
    // Single-chunk fast path: store directly at `key`, clearing any stale multi-chunk metadata.
    if chunks.len() == 1 {
        let entry = keyring::Entry::new(service, key).map_err(|e| e.to_string())?;
        entry.set_secret(chunks[0]).map_err(|e| e.to_string())?;
        // Clean up any older chunk keys quietly.
        for idx in 0..MAX_KEYRING_CHUNKS {
            if let Ok(e) = keyring::Entry::new(service, &format!("{key}#part{idx}")) {
                let _ = e.delete_credential();
            }
        }
        return Ok(());
    }
    // Multi-chunk path for large JWTs or SSH private keys (>1.8 KB on Windows Credential Manager).
    let marker = format!("__CD_CHUNKS__:{}", chunks.len());
    for (idx, chunk) in chunks.iter().enumerate() {
        let part_entry =
            keyring::Entry::new(service, &format!("{key}#part{idx}")).map_err(|e| e.to_string())?;
        part_entry.set_secret(chunk).map_err(|e| e.to_string())?;
    }
    let head = keyring::Entry::new(service, key).map_err(|e| e.to_string())?;
    head.set_secret(marker.as_bytes())
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn keyring_load_chunked(service: &str, key: &str) -> Option<String> {
    let entry = keyring::Entry::new(service, key).ok()?;
    let bytes = entry.get_secret().ok()?;
    if let Ok(text) = std::str::from_utf8(&bytes) {
        if let Some(count_str) = text.strip_prefix("__CD_CHUNKS__:") {
            let count = count_str.trim().parse::<usize>().ok()?;
            if count == 0 || count > MAX_KEYRING_CHUNKS {
                return None;
            }
            let mut full = Vec::new();
            for idx in 0..count {
                let part_entry = keyring::Entry::new(service, &format!("{key}#part{idx}")).ok()?;
                let part = part_entry.get_secret().ok()?;
                full.extend_from_slice(&part);
            }
            return String::from_utf8(full).ok();
        }
        return Some(text.to_string());
    }
    None
}

fn keyring_delete_chunked(service: &str, key: &str) {
    if let Ok(entry) = keyring::Entry::new(service, key) {
        let _ = entry.delete_credential();
    }
    for idx in 0..MAX_KEYRING_CHUNKS {
        if let Ok(part) = keyring::Entry::new(service, &format!("{key}#part{idx}")) {
            let _ = part.delete_credential();
        }
    }
}

/// Stores a secret string using the highest-security storage appropriate for the runtime mode.
pub fn store_secret(
    service: &str,
    key: &str,
    value: &str,
    workspace_dir: &Path,
    portable: bool,
) -> Result<CredentialStorageMode, String> {
    if portable {
        // Portable mode: strictly RAM-only so tokens never persist on USB drives.
        if let Ok(mut guard) = memory_vault().lock() {
            guard.insert((service.to_string(), key.to_string()), value.to_string());
        }
        return Ok(CredentialStorageMode::MemoryPortable);
    }

    if keyring_store_chunked(service, key, value).is_ok() {
        // Remove any previous encrypted fallback file now that OS keyring succeeded.
        shred_and_remove_file(&fallback_file_path(workspace_dir, service, key));
        return Ok(CredentialStorageMode::OsKeyring);
    }

    // Encrypted atomic fallback (only for non-portable environments without a keyring daemon).
    let path = fallback_file_path(workspace_dir, service, key);
    let sealed = seal_fallback_bytes(value.as_bytes(), workspace_dir)?;
    atomic_write_private_bytes(&path, &sealed)
        .map_err(|e| format!("加密保存凭证失败: {e} / Failed to save encrypted credential: {e}"))?;
    Ok(CredentialStorageMode::EncryptedFallback)
}

/// Loads a stored secret and reports which storage backend held it.
pub fn load_secret(
    service: &str,
    key: &str,
    workspace_dir: &Path,
    portable: bool,
) -> Option<(String, CredentialStorageMode)> {
    if portable {
        let guard = memory_vault().lock().ok()?;
        let val = guard.get(&(service.to_string(), key.to_string()))?.clone();
        return Some((val, CredentialStorageMode::MemoryPortable));
    }

    if let Some(val) = keyring_load_chunked(service, key) {
        return Some((val, CredentialStorageMode::OsKeyring));
    }

    let path = fallback_file_path(workspace_dir, service, key);
    let blob = fs::read(&path).ok()?;
    let (plain, needs_upgrade) = open_fallback_bytes(&blob, workspace_dir)?;
    if needs_upgrade {
        // Transparently re-seal legacy CDVLT01/CDVLT02 vault file into CDVLT03 (CSPRNG master key)
        if let Ok(upgraded) = seal_fallback_bytes(&plain, workspace_dir) {
            let _ = atomic_write_private_bytes(&path, &upgraded);
        }
    }
    let text = String::from_utf8(plain).ok()?;
    Some((text, CredentialStorageMode::EncryptedFallback))
}

/// Removes a secret from RAM vault, OS keyring, and any encrypted fallback file.
pub fn delete_secret(service: &str, key: &str, workspace_dir: &Path, portable: bool) {
    if let Ok(mut guard) = memory_vault().lock() {
        guard.remove(&(service.to_string(), key.to_string()));
    }
    if !portable {
        keyring_delete_chunked(service, key);
        shred_and_remove_file(&fallback_file_path(workspace_dir, service, key));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn portable_mode_keeps_secrets_strictly_in_ram_with_zero_disk_files() {
        let dir = std::env::temp_dir().join(format!("cleardiff-cred-port-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let svc = "cn.fwpt.cleardiff.test";
        let key = format!("k-{}", Uuid::new_v4());
        let mode = store_secret(svc, &key, "super-secret-jwt-token", &dir, true).unwrap();
        assert_eq!(mode, CredentialStorageMode::MemoryPortable);

        let loaded = load_secret(svc, &key, &dir, true).unwrap();
        assert_eq!(loaded.0, "super-secret-jwt-token");
        assert_eq!(loaded.1, CredentialStorageMode::MemoryPortable);

        // Verify ZERO files written inside portable workspace dir
        let entries: Vec<_> = fs::read_dir(&dir).unwrap().collect();
        assert!(entries.is_empty(), "portable mode must not write files");

        delete_secret(svc, &key, &dir, true);
        assert!(load_secret(svc, &key, &dir, true).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn encrypted_fallback_uses_aes256_gcm_and_rejects_ciphertext_or_aad_tampering() {
        let dir = std::env::temp_dir().join(format!("cleardiff-cred-enc-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let secret = b"access_token=eyJhbGciOiJSUzI1NiJ9.secret_payload";
        let sealed = seal_fallback_bytes(secret, &dir).unwrap();
        assert_eq!(&sealed[..8], MAGIC_V3, "must seal using AES-256-GCM CDVLT03 format");
        assert!(
            !sealed
                .windows(b"secret_payload".len())
                .any(|w| w == b"secret_payload"),
            "ciphertext must never expose plaintext tokens"
        );
        let (opened, needs_upgrade) = open_fallback_bytes(&sealed, &dir).unwrap();
        assert_eq!(opened, secret);
        assert!(!needs_upgrade);

        // Flip 1 bit in ciphertext -> AES-GCM tag verification must fail
        let mut tampered_ct = sealed.clone();
        let idx = tampered_ct.len() - 18;
        tampered_ct[idx] ^= 0x01;
        assert!(open_fallback_bytes(&tampered_ct, &dir).is_none());

        // Flip 1 bit in salt AAD header -> AES-GCM AAD authentication must fail
        let mut tampered_aad = sealed.clone();
        tampered_aad[12] ^= 0x80;
        assert!(open_fallback_bytes(&tampered_aad, &dir).is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn shred_and_remove_file_deletes_legacy_plaintext_file() {
        let dir = std::env::temp_dir().join(format!("cleardiff-cred-shred-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let legacy = dir.join("fwpt_account.json");
        fs::write(&legacy, b"{\"accessToken\":\"plain\"}").unwrap();
        assert!(legacy.is_file());
        shred_and_remove_file(&legacy);
        assert!(!legacy.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
