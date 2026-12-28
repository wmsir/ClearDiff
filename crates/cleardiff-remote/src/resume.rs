//! Resumable cross-protocol transfer engine and Remote-to-Remote synchronization.
//!
//! Persists `.cdsync-resume.json` checkpoints atomically via [`cleardiff_core::atomic_write_bytes`],
//! supports native byte-offset resume across SFTP, FTP/FTPS (`REST`/`APPE`), WebDAV (`Range`),
//! S3 (`Range` + multipart upload), Cloud adapters (`Range`), and local staging files (`.cdpart`),
//! retries transient failures with exponential backoff (up to 3 attempts by default), and verifies
//! SHA-256 integrity on completion.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cleardiff_core::{
    atomic_write_bytes, clean_display_path, sha256_hex, validate_path, CoreError, CoreResult,
};
use globset::{Glob, GlobSet, GlobSetBuilder};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::connect_remote;
use crate::types::{
    join_remote_paths, normalize_remote_rel_path, RemoteBackend, RemoteConnectionConfig,
    RemoteEntry, MAX_REMOTE_FILE_BYTES,
};

pub const DEFAULT_CHECKPOINT_FILENAME: &str = ".cdsync-resume.json";
pub const CHECKPOINT_SCHEMA_VERSION: u32 = 1;
pub const MAX_TRANSFER_RETRIES: u32 = 3;
const MAX_CHECKPOINT_BYTES: u64 = 32 * 1024 * 1024;
const MAX_BACKOFF_MS: u64 = 5_000;

fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn default_max_retries() -> u32 {
    MAX_TRANSFER_RETRIES
}

fn default_initial_backoff_ms() -> u64 {
    250
}

fn default_true() -> bool {
    true
}

/// Transfer status for an individual file entry inside a [`SyncCheckpoint`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckpointFileStatus {
    Pending,
    InProgress,
    Completed,
    Failed,
}

/// Direction of a file transfer within a remote sync session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TransferDirection {
    #[default]
    LeftToRight,
    RightToLeft,
}

/// Per-file progress manifest entry recorded inside `.cdsync-resume.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointFileEntry {
    pub rel_path: String,
    #[serde(default)]
    pub direction: TransferDirection,
    pub bytes_transferred: u64,
    pub total_bytes: u64,
    #[serde(default)]
    pub etag_or_sha256: Option<String>,
    pub status: CheckpointFileStatus,
    #[serde(default)]
    pub attempts: u32,
    #[serde(default)]
    pub last_error: Option<String>,
}

/// Persistent resume checkpoint manifest (`.cdsync-resume.json`) saved atomically on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncCheckpoint {
    pub version: u32,
    pub transfer_id: String,
    pub source_endpoint: String,
    pub target_endpoint: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub files: Vec<CheckpointFileEntry>,
}

impl SyncCheckpoint {
    pub fn new(source_endpoint: impl Into<String>, target_endpoint: impl Into<String>) -> Self {
        let now = now_unix_ms();
        Self {
            version: CHECKPOINT_SCHEMA_VERSION,
            transfer_id: format!("cdsync-{}", &Uuid::new_v4().simple().to_string()[..12]),
            source_endpoint: source_endpoint.into(),
            target_endpoint: target_endpoint.into(),
            created_at_ms: now,
            updated_at_ms: now,
            files: Vec::new(),
        }
    }

    /// Atomically persists the checkpoint manifest to `path`.
    pub fn save(&mut self, path: &Path) -> CoreResult<()> {
        validate_path(path)?;
        self.updated_at_ms = now_unix_ms();
        let json = serde_json::to_vec_pretty(self)?;
        atomic_write_bytes(path, &json)?;
        Ok(())
    }

    /// Loads and validates an existing checkpoint manifest from `path`.
    pub fn load(path: &Path) -> CoreResult<Self> {
        validate_path(path)?;
        let file = File::open(path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                CoreError::NotFound(clean_display_path(path))
            } else {
                CoreError::Io(e)
            }
        })?;
        let mut buf = Vec::new();
        file.take(MAX_CHECKPOINT_BYTES + 1).read_to_end(&mut buf)?;
        if buf.len() as u64 > MAX_CHECKPOINT_BYTES {
            return Err(CoreError::FileTooLarge(format!(
                "断点续传清单文件过大: {}",
                clean_display_path(path)
            )));
        }
        let ckpt: Self = serde_json::from_slice(&buf)?;
        Ok(ckpt)
    }

    /// Loads `path` for resume if it exists and matches `(source_endpoint, target_endpoint)`;
    /// otherwise creates a fresh checkpoint.
    pub fn load_or_create(
        path: &Path,
        source_endpoint: &str,
        target_endpoint: &str,
    ) -> CoreResult<Self> {
        validate_path(path)?;
        if path.is_file() {
            if let Ok(existing) = Self::load(path) {
                if existing.source_endpoint == source_endpoint
                    && existing.target_endpoint == target_endpoint
                {
                    return Ok(existing);
                }
            }
        }
        Ok(Self::new(source_endpoint, target_endpoint))
    }

    pub fn get_file(&self, rel_path: &str) -> Option<&CheckpointFileEntry> {
        self.files.iter().find(|f| f.rel_path == rel_path)
    }

    pub fn upsert_file(&mut self, entry: CheckpointFileEntry) {
        if let Some(slot) = self.files.iter_mut().find(|f| f.rel_path == entry.rel_path) {
            *slot = entry;
        } else {
            self.files.push(entry);
        }
        self.updated_at_ms = now_unix_ms();
    }

    pub fn pending_count(&self) -> usize {
        self.files
            .iter()
            .filter(|f| matches!(f.status, CheckpointFileStatus::Pending | CheckpointFileStatus::InProgress))
            .count()
    }

    pub fn completed_count(&self) -> usize {
        self.files
            .iter()
            .filter(|f| f.status == CheckpointFileStatus::Completed)
            .count()
    }

    pub fn failed_count(&self) -> usize {
        self.files
            .iter()
            .filter(|f| f.status == CheckpointFileStatus::Failed)
            .count()
    }
}

/// Source or destination endpoint for [`resumable_transfer_file`].
pub enum TransferEndpoint<'a> {
    Local(PathBuf),
    Remote {
        backend: &'a dyn RemoteBackend,
        rel_path: String,
        endpoint_label: String,
    },
}

/// Options governing retry count, backoff timing, SHA-256 verification, and resume offset.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumableTransferOptions {
    #[serde(default = "default_max_retries")]
    pub max_retries: u32,
    #[serde(default = "default_initial_backoff_ms")]
    pub initial_backoff_ms: u64,
    #[serde(default = "default_verify_sha256")]
    pub verify_sha256: bool,
    #[serde(default)]
    pub resume_from_offset: u64,
}

fn default_verify_sha256() -> bool {
    true
}

impl Default for ResumableTransferOptions {
    fn default() -> Self {
        Self {
            max_retries: MAX_TRANSFER_RETRIES,
            initial_backoff_ms: default_initial_backoff_ms(),
            verify_sha256: true,
            resume_from_offset: 0,
        }
    }
}

/// Result metrics returned after a completed [`resumable_transfer_file`] call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumableTransferReport {
    pub bytes_transferred: u64,
    pub total_bytes: u64,
    pub resumed_from_offset: u64,
    pub attempts: u32,
    pub sha256: String,
    pub verified: bool,
}

fn staging_part_path(dst: &Path) -> PathBuf {
    let mut os = dst.as_os_str().to_os_string();
    os.push(".cdpart");
    PathBuf::from(os)
}

fn read_local_file_bounded(path: &Path) -> CoreResult<Vec<u8>> {
    validate_path(path)?;
    let meta = fs::symlink_metadata(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            CoreError::NotFound(clean_display_path(path))
        } else {
            CoreError::Io(e)
        }
    })?;
    if meta.file_type().is_symlink() {
        return Err(CoreError::PermissionDenied(format!(
            "拒绝读取符号链接文件: {}",
            clean_display_path(path)
        )));
    }
    if !meta.is_file() {
        return Err(CoreError::InvalidInput(format!(
            "源路径不是普通文件: {}",
            clean_display_path(path)
        )));
    }
    if meta.len() > MAX_REMOTE_FILE_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "本地文件超出传输上限 ({} MB): {}",
            MAX_REMOTE_FILE_BYTES / (1024 * 1024),
            clean_display_path(path)
        )));
    }
    let mut file = File::open(path)?;
    let mut buf = Vec::with_capacity(meta.len() as usize);
    Read::by_ref(&mut file)
        .take(MAX_REMOTE_FILE_BYTES + 1)
        .read_to_end(&mut buf)?;
    if buf.len() as u64 > MAX_REMOTE_FILE_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "本地文件超出传输上限 ({} MB): {}",
            MAX_REMOTE_FILE_BYTES / (1024 * 1024),
            clean_display_path(path)
        )));
    }
    Ok(buf)
}

fn check_local_dest_safe(dst: &Path) -> CoreResult<()> {
    validate_path(dst)?;
    if let Ok(meta) = fs::symlink_metadata(dst) {
        if meta.file_type().is_symlink() {
            return Err(CoreError::PermissionDenied(format!(
                "拒绝覆盖目标符号链接: {}",
                clean_display_path(dst)
            )));
        }
    }
    let part = staging_part_path(dst);
    if let Ok(meta) = fs::symlink_metadata(&part) {
        if meta.file_type().is_symlink() {
            return Err(CoreError::PermissionDenied(format!(
                "拒绝写入符号链接临时文件: {}",
                clean_display_path(&part)
            )));
        }
    }
    if let Some(parent) = dst.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    Ok(())
}

fn prepare_local_staging_offset(dst: &Path, requested_offset: u64) -> CoreResult<(PathBuf, u64)> {
    let part = staging_part_path(dst);
    let mut effective_offset = 0u64;
    if requested_offset > 0 {
        if let Ok(meta) = fs::symlink_metadata(&part) {
            if meta.is_file() && !meta.file_type().is_symlink() && meta.len() >= requested_offset {
                effective_offset = requested_offset;
            }
        } else if let Ok(meta) = fs::symlink_metadata(dst) {
            if meta.is_file() && !meta.file_type().is_symlink() && meta.len() >= requested_offset {
                // Seed staging file from existing partial prefix at destination
                let mut src_f = File::open(dst)?;
                let mut prefix = vec![0u8; requested_offset as usize];
                src_f.read_exact(&mut prefix)?;
                atomic_write_bytes(&part, &prefix)?;
                effective_offset = requested_offset;
            }
        }
    }
    Ok((part, effective_offset))
}

fn write_local_staging_and_commit(
    dst: &Path,
    part: &Path,
    offset: u64,
    tail: &[u8],
) -> CoreResult<(u64, String)> {
    let mut file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(part)?;
    file.set_len(offset)?;
    file.seek(SeekFrom::Start(offset))?;
    file.write_all(tail)?;
    file.sync_all()?;

    // Compute full SHA-256 across the complete reassembled file on disk before commit.
    file.seek(SeekFrom::Start(0))?;
    let mut full_bytes = Vec::new();
    Read::by_ref(&mut file)
        .take(MAX_REMOTE_FILE_BYTES + 1)
        .read_to_end(&mut full_bytes)?;
    drop(file);

    let total = full_bytes.len() as u64;
    let digest = sha256_hex(&full_bytes);

    #[cfg(windows)]
    if let Ok(meta) = fs::metadata(dst) {
        if meta.permissions().readonly() {
            let mut perms = meta.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            let _ = fs::set_permissions(dst, perms);
        }
    }

    fs::rename(part, dst)?;
    Ok((total, digest))
}

fn compute_backoff(initial_ms: u64, attempt: u32) -> Duration {
    let shift = attempt.saturating_sub(1).min(8);
    let ms = initial_ms
        .saturating_mul(1u64 << shift)
        .min(MAX_BACKOFF_MS);
    Duration::from_millis(ms)
}

/// Transfers a single file between any combination of local path and remote backend with:
/// - native byte-offset resume (SFTP seek/write, FTP `REST`/`APPE`, WebDAV/S3/Cloud `Range`, local `.cdpart` seek+append),
/// - exponential backoff retry (up to `options.max_retries`, default 3),
/// - SHA-256 verification on completion, and
/// - atomic `.cdsync-resume.json` checkpoint updates when provided.
pub fn resumable_transfer_file(
    src: &TransferEndpoint<'_>,
    dst: &TransferEndpoint<'_>,
    options: &ResumableTransferOptions,
    mut checkpoint: Option<(&mut SyncCheckpoint, &Path, &str)>,
) -> CoreResult<ResumableTransferReport> {
    let max_attempts = options.max_retries.clamp(1, 10);
    let mut resume_offset = options.resume_from_offset;
    if resume_offset == 0 {
        if let Some(prev_offset) = checkpoint.as_ref().and_then(|(ckpt, _, rel_key)| {
            ckpt.get_file(rel_key)
                .filter(|p| p.status == CheckpointFileStatus::InProgress && p.bytes_transferred > 0)
                .map(|p| p.bytes_transferred)
        }) {
            resume_offset = prev_offset;
        }
    }

    // Carry already-downloaded source bytes across retries so remote-to-remote retries do not
    // re-fetch the entire prefix when only the upload leg failed transiently.
    let mut cached_source_bytes: Option<Vec<u8>> = None;
    let mut last_err: Option<CoreError> = None;

    for attempt in 1..=max_attempts {
        if let Some((ref mut ckpt, ckpt_path, rel_key)) = checkpoint {
            let existing_dir = ckpt
                .get_file(rel_key)
                .map(|e| e.direction)
                .unwrap_or_default();
            let existing_total = ckpt.get_file(rel_key).map(|e| e.total_bytes).unwrap_or(0);
            ckpt.upsert_file(CheckpointFileEntry {
                rel_path: rel_key.to_string(),
                direction: existing_dir,
                bytes_transferred: resume_offset,
                total_bytes: existing_total,
                etag_or_sha256: None,
                status: CheckpointFileStatus::InProgress,
                attempts: attempt,
                last_error: None,
            });
            let _ = ckpt.save(ckpt_path);
        }

        let attempt_res: CoreResult<ResumableTransferReport> = (|| match (src, dst) {
            (
                TransferEndpoint::Remote {
                    backend: src_b,
                    rel_path: src_rel,
                    ..
                },
                TransferEndpoint::Local(dst_path),
            ) => {
                check_local_dest_safe(dst_path)?;
                let (part_path, eff_offset) =
                    prepare_local_staging_offset(dst_path, resume_offset)?;
                let tail = if eff_offset > 0 && src_b.supports_byte_resume() {
                    src_b
                        .read_bytes_from(src_rel, eff_offset)
                        .map_err(CoreError::Internal)?
                } else {
                    src_b.read_bytes(src_rel).map_err(CoreError::Internal)?
                };
                let applied_offset = if eff_offset > 0 && src_b.supports_byte_resume() {
                    eff_offset
                } else {
                    0
                };
                let tail_len = tail.len() as u64;
                let (total_bytes, digest) =
                    write_local_staging_and_commit(dst_path, &part_path, applied_offset, &tail)?;
                Ok(ResumableTransferReport {
                    bytes_transferred: tail_len,
                    total_bytes,
                    resumed_from_offset: applied_offset,
                    attempts: attempt,
                    sha256: digest,
                    verified: options.verify_sha256,
                })
            }
            (
                TransferEndpoint::Local(src_path),
                TransferEndpoint::Remote {
                    backend: dst_b,
                    rel_path: dst_rel,
                    ..
                },
            ) => {
                let data = match cached_source_bytes {
                    Some(ref buf) => buf.clone(),
                    None => {
                        let b = read_local_file_bounded(src_path)?;
                        cached_source_bytes = Some(b.clone());
                        b
                    }
                };
                let total_bytes = data.len() as u64;
                let expected_sha = sha256_hex(&data);
                let mut applied_offset = 0u64;
                let mut transferred = total_bytes;

                if resume_offset > 0
                    && resume_offset < total_bytes
                    && dst_b.supports_byte_resume()
                {
                    let off = resume_offset as usize;
                    match dst_b.write_bytes_at(dst_rel, resume_offset, &data[off..]) {
                        Ok(true) => {
                            applied_offset = resume_offset;
                            transferred = (data.len() - off) as u64;
                        }
                        Ok(false) => {
                            dst_b
                                .write_bytes(dst_rel, &data)
                                .map_err(CoreError::Internal)?;
                        }
                        Err(e) => return Err(CoreError::Internal(e)),
                    }
                } else {
                    dst_b
                        .write_bytes(dst_rel, &data)
                        .map_err(CoreError::Internal)?;
                }

                let mut verified = false;
                if options.verify_sha256 {
                    let readback = dst_b.read_bytes(dst_rel).map_err(CoreError::Internal)?;
                    let actual_sha = sha256_hex(&readback);
                    if actual_sha != expected_sha {
                        // Force clean full re-upload on next retry if resumed bytes diverged.
                        resume_offset = 0;
                        return Err(CoreError::Internal(format!(
                            "远程文件 SHA-256 校验不一致 / SHA-256 mismatch (expected {expected_sha}, got {actual_sha})"
                        )));
                    }
                    verified = true;
                }

                Ok(ResumableTransferReport {
                    bytes_transferred: transferred,
                    total_bytes,
                    resumed_from_offset: applied_offset,
                    attempts: attempt,
                    sha256: expected_sha,
                    verified,
                })
            }
            (
                TransferEndpoint::Remote {
                    backend: src_b,
                    rel_path: src_rel,
                    ..
                },
                TransferEndpoint::Remote {
                    backend: dst_b,
                    rel_path: dst_rel,
                    ..
                },
            ) => {
                let data = match cached_source_bytes {
                    Some(ref buf) => buf.clone(),
                    None => {
                        let b = src_b.read_bytes(src_rel).map_err(CoreError::Internal)?;
                        cached_source_bytes = Some(b.clone());
                        b
                    }
                };
                let total_bytes = data.len() as u64;
                let expected_sha = sha256_hex(&data);
                let mut applied_offset = 0u64;
                let mut transferred = total_bytes;

                if resume_offset > 0
                    && resume_offset < total_bytes
                    && dst_b.supports_byte_resume()
                {
                    let off = resume_offset as usize;
                    match dst_b.write_bytes_at(dst_rel, resume_offset, &data[off..]) {
                        Ok(true) => {
                            applied_offset = resume_offset;
                            transferred = (data.len() - off) as u64;
                        }
                        Ok(false) => {
                            dst_b
                                .write_bytes(dst_rel, &data)
                                .map_err(CoreError::Internal)?;
                        }
                        Err(e) => return Err(CoreError::Internal(e)),
                    }
                } else {
                    dst_b
                        .write_bytes(dst_rel, &data)
                        .map_err(CoreError::Internal)?;
                }

                let mut verified = false;
                if options.verify_sha256 {
                    let readback = dst_b.read_bytes(dst_rel).map_err(CoreError::Internal)?;
                    let actual_sha = sha256_hex(&readback);
                    if actual_sha != expected_sha {
                        resume_offset = 0;
                        return Err(CoreError::Internal(format!(
                            "跨协议远程文件 SHA-256 校验不一致 / Cross-protocol SHA-256 mismatch (expected {expected_sha}, got {actual_sha})"
                        )));
                    }
                    verified = true;
                }

                Ok(ResumableTransferReport {
                    bytes_transferred: transferred,
                    total_bytes,
                    resumed_from_offset: applied_offset,
                    attempts: attempt,
                    sha256: expected_sha,
                    verified,
                })
            }
            (TransferEndpoint::Local(src_path), TransferEndpoint::Local(dst_path)) => {
                check_local_dest_safe(dst_path)?;
                let data = read_local_file_bounded(src_path)?;
                let expected_sha = sha256_hex(&data);
                let (part_path, eff_offset) =
                    prepare_local_staging_offset(dst_path, resume_offset)?;
                let applied_offset = eff_offset.min(data.len() as u64);
                let tail = &data[applied_offset as usize..];
                let (total_bytes, actual_sha) =
                    write_local_staging_and_commit(dst_path, &part_path, applied_offset, tail)?;
                if options.verify_sha256 && actual_sha != expected_sha {
                    resume_offset = 0;
                    return Err(CoreError::Internal(format!(
                        "本地传输 SHA-256 校验不一致 (expected {expected_sha}, got {actual_sha})"
                    )));
                }
                Ok(ResumableTransferReport {
                    bytes_transferred: tail.len() as u64,
                    total_bytes,
                    resumed_from_offset: applied_offset,
                    attempts: attempt,
                    sha256: actual_sha,
                    verified: options.verify_sha256,
                })
            }
        })();

        match attempt_res {
            Ok(report) => {
                if let Some((ref mut ckpt, ckpt_path, rel_key)) = checkpoint {
                    let existing_dir = ckpt
                        .get_file(rel_key)
                        .map(|e| e.direction)
                        .unwrap_or_default();
                    ckpt.upsert_file(CheckpointFileEntry {
                        rel_path: rel_key.to_string(),
                        direction: existing_dir,
                        bytes_transferred: report.total_bytes,
                        total_bytes: report.total_bytes,
                        etag_or_sha256: Some(report.sha256.clone()),
                        status: CheckpointFileStatus::Completed,
                        attempts: report.attempts,
                        last_error: None,
                    });
                    let _ = ckpt.save(ckpt_path);
                }
                return Ok(report);
            }
            Err(err) => {
                let err_msg = err.to_string();
                last_err = Some(err);
                if attempt < max_attempts {
                    std::thread::sleep(compute_backoff(options.initial_backoff_ms, attempt));
                } else if let Some((ref mut ckpt, ckpt_path, rel_key)) = checkpoint {
                    let existing_dir = ckpt
                        .get_file(rel_key)
                        .map(|e| e.direction)
                        .unwrap_or_default();
                    let existing_total =
                        ckpt.get_file(rel_key).map(|e| e.total_bytes).unwrap_or(0);
                    ckpt.upsert_file(CheckpointFileEntry {
                        rel_path: rel_key.to_string(),
                        direction: existing_dir,
                        bytes_transferred: resume_offset,
                        total_bytes: existing_total,
                        etag_or_sha256: None,
                        status: CheckpointFileStatus::Failed,
                        attempts: attempt,
                        last_error: Some(err_msg),
                    });
                    let _ = ckpt.save(ckpt_path);
                }
            }
        }
    }

    Err(last_err.unwrap_or_else(|| CoreError::Internal("断点续传失败".into())))
}

// ---------------------------------------------------------------------------
// Remote-to-Remote Cross-Protocol Sync
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteSyncDirection {
    #[default]
    LeftToRight,
    RightToLeft,
    MirrorLeftToRight,
    Bidirectional,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteToRemoteSyncRequest {
    #[serde(default)]
    pub direction: RemoteSyncDirection,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub left_sub_path: String,
    #[serde(default)]
    pub right_sub_path: String,
    #[serde(default)]
    pub include_masks: Vec<String>,
    #[serde(default)]
    pub exclude_masks: Vec<String>,
    #[serde(default)]
    pub max_depth: Option<usize>,
    #[serde(default)]
    pub timestamp_tolerance_secs: i64,
    #[serde(default = "default_true")]
    pub verify_sha256: bool,
    #[serde(default)]
    pub max_retries: Option<u32>,
    #[serde(default = "default_true")]
    pub resume_from_checkpoint: bool,
}

impl Default for RemoteToRemoteSyncRequest {
    fn default() -> Self {
        Self {
            direction: RemoteSyncDirection::LeftToRight,
            dry_run: false,
            left_sub_path: String::new(),
            right_sub_path: String::new(),
            include_masks: Vec::new(),
            exclude_masks: Vec::new(),
            max_depth: None,
            timestamp_tolerance_secs: 2,
            verify_sha256: true,
            max_retries: None,
            resume_from_checkpoint: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteSyncOpKind {
    CopyLeftToRight,
    CopyRightToLeft,
    DeleteRight,
    CreateDirLeft,
    CreateDirRight,
    SkipCompleted,
    Conflict,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSyncPlanItem {
    pub rel_path: String,
    pub is_dir: bool,
    pub op: RemoteSyncOpKind,
    pub size: u64,
    pub reason: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteToRemoteSyncResult {
    pub transfer_id: String,
    pub direction: RemoteSyncDirection,
    pub dry_run: bool,
    pub planned_items: Vec<RemoteSyncPlanItem>,
    pub files_transferred: usize,
    pub files_skipped_resumed: usize,
    pub files_deleted: usize,
    pub dirs_created: usize,
    pub conflicts: usize,
    pub bytes_transferred: u64,
    pub checkpoint_path: Option<String>,
    pub errors: Vec<String>,
}

fn compile_sync_glob(masks: &[String]) -> GlobSet {
    let mut builder = GlobSetBuilder::new();
    for raw in masks {
        let m = raw.trim();
        if m.is_empty() {
            continue;
        }
        if let Ok(g) = Glob::new(m) {
            builder.add(g);
        }
        if !m.contains('/') {
            if let Ok(g2) = Glob::new(&format!("**/{m}")) {
                builder.add(g2);
            }
        }
    }
    builder
        .build()
        .unwrap_or_else(|_| GlobSetBuilder::new().build().unwrap())
}

fn entry_map_from_list(entries: Vec<RemoteEntry>) -> BTreeMap<String, RemoteEntry> {
    let mut map = BTreeMap::new();
    for e in entries {
        let norm = normalize_remote_rel_path(&e.rel_path);
        if !norm.is_empty() {
            map.insert(norm, e);
        }
    }
    map
}

/// Synchronizes two remote endpoints directly across any supported protocols (e.g., SFTP <-> S3,
/// WebDAV <-> FTP, Cloud <-> SFTP) with dry-run planning, 4 sync directions, SHA-256 verification,
/// exponential backoff retries, and optional atomic `.cdsync-resume.json` checkpoint resume.
pub fn sync_remote_to_remote(
    left: &RemoteConnectionConfig,
    right: &RemoteConnectionConfig,
    req: &RemoteToRemoteSyncRequest,
    checkpoint_path: Option<&Path>,
) -> CoreResult<RemoteToRemoteSyncResult> {
    if let Some(cp) = checkpoint_path {
        validate_path(cp)?;
    }

    let left_backend = connect_remote(&left.profile, &left.secret).map_err(CoreError::Internal)?;
    let right_backend =
        connect_remote(&right.profile, &right.secret).map_err(CoreError::Internal)?;

    let left_sub = join_remote_paths(&left.sub_path, &req.left_sub_path);
    let right_sub = join_remote_paths(&right.sub_path, &req.right_sub_path);

    let (left_res, right_res) = std::thread::scope(|s| {
        let lh = s.spawn(|| left_backend.list_recursive(&left_sub, req.max_depth));
        let rh = s.spawn(|| right_backend.list_recursive(&right_sub, req.max_depth));
        let l = lh
            .join()
            .unwrap_or_else(|_| Err("左侧远程目录扫描线程异常退出".into()));
        let r = rh
            .join()
            .unwrap_or_else(|_| Err("右侧远程目录扫描线程异常退出".into()));
        (l, r)
    });

    let left_map = entry_map_from_list(left_res.map_err(CoreError::Internal)?);
    let right_map = entry_map_from_list(right_res.map_err(CoreError::Internal)?);

    let include_set = compile_sync_glob(&req.include_masks);
    let exclude_set = compile_sync_glob(&req.exclude_masks);
    let has_include = !req.include_masks.iter().all(|s| s.trim().is_empty());

    let mut all_keys: BTreeSet<String> = BTreeSet::new();
    for k in left_map.keys() {
        all_keys.insert(k.clone());
    }
    for k in right_map.keys() {
        all_keys.insert(k.clone());
    }

    let source_ep = left.endpoint_uri();
    let target_ep = right.endpoint_uri();
    let mut checkpoint = match (checkpoint_path, req.resume_from_checkpoint) {
        (Some(cp), true) => SyncCheckpoint::load_or_create(cp, &source_ep, &target_ep)?,
        _ => SyncCheckpoint::new(&source_ep, &target_ep),
    };

    let tol_ms = req.timestamp_tolerance_secs.max(0).saturating_mul(1000);
    let mut planned_items: Vec<RemoteSyncPlanItem> = Vec::new();
    let mut files_skipped_resumed = 0usize;
    let mut conflicts = 0usize;

    for rel in all_keys {
        let name = rel.rsplit('/').next().unwrap_or(&rel);
        if exclude_set.is_match(&rel) || exclude_set.is_match(name) {
            continue;
        }
        let l = left_map.get(&rel);
        let r = right_map.get(&rel);
        let is_dir = l.map(|e| e.is_dir).unwrap_or(false) || r.map(|e| e.is_dir).unwrap_or(false);
        if !is_dir && has_include && !include_set.is_match(&rel) && !include_set.is_match(name) {
            continue;
        }

        if let (Some(le), Some(re)) = (l, r) {
            if le.is_dir != re.is_dir {
                conflicts += 1;
                planned_items.push(RemoteSyncPlanItem {
                    rel_path: rel,
                    is_dir: false,
                    op: RemoteSyncOpKind::Conflict,
                    size: le.size.max(re.size),
                    reason: "文件与目录类型冲突 / File vs directory conflict".into(),
                });
                continue;
            }
            if le.is_dir && re.is_dir {
                continue;
            }
        }

        let maybe_op: Option<(RemoteSyncOpKind, u64, String)> = match (req.direction, l, r) {
            (RemoteSyncDirection::LeftToRight, Some(le), None) => {
                if le.is_dir {
                    Some((
                        RemoteSyncOpKind::CreateDirRight,
                        0,
                        "左侧新增目录 / New left directory".into(),
                    ))
                } else {
                    Some((
                        RemoteSyncOpKind::CopyLeftToRight,
                        le.size,
                        "左侧独有文件 / Left-only file".into(),
                    ))
                }
            }
            (RemoteSyncDirection::LeftToRight, Some(le), Some(re)) => {
                let diff_ms = le.modified_ms - re.modified_ms;
                if diff_ms > tol_ms || (diff_ms.abs() <= tol_ms && le.size != re.size) {
                    Some((
                        RemoteSyncOpKind::CopyLeftToRight,
                        le.size,
                        "左侧文件更新或体积变化 / Left file newer or modified".into(),
                    ))
                } else {
                    None
                }
            }
            (RemoteSyncDirection::RightToLeft, None, Some(re)) => {
                if re.is_dir {
                    Some((
                        RemoteSyncOpKind::CreateDirLeft,
                        0,
                        "右侧新增目录 / New right directory".into(),
                    ))
                } else {
                    Some((
                        RemoteSyncOpKind::CopyRightToLeft,
                        re.size,
                        "右侧独有文件 / Right-only file".into(),
                    ))
                }
            }
            (RemoteSyncDirection::RightToLeft, Some(le), Some(re)) => {
                let diff_ms = re.modified_ms - le.modified_ms;
                if diff_ms > tol_ms || (diff_ms.abs() <= tol_ms && le.size != re.size) {
                    Some((
                        RemoteSyncOpKind::CopyRightToLeft,
                        re.size,
                        "右侧文件更新或体积变化 / Right file newer or modified".into(),
                    ))
                } else {
                    None
                }
            }
            (RemoteSyncDirection::MirrorLeftToRight, Some(le), None) => {
                if le.is_dir {
                    Some((
                        RemoteSyncOpKind::CreateDirRight,
                        0,
                        "镜像新增目录 / Mirror new directory".into(),
                    ))
                } else {
                    Some((
                        RemoteSyncOpKind::CopyLeftToRight,
                        le.size,
                        "镜像新增文件 / Mirror new file".into(),
                    ))
                }
            }
            (RemoteSyncDirection::MirrorLeftToRight, Some(le), Some(re)) => {
                if le.size != re.size || (le.modified_ms - re.modified_ms).abs() > tol_ms {
                    Some((
                        RemoteSyncOpKind::CopyLeftToRight,
                        le.size,
                        "镜像覆盖右侧差异文件 / Mirror overwrite differing right file".into(),
                    ))
                } else {
                    None
                }
            }
            (RemoteSyncDirection::MirrorLeftToRight, None, Some(re)) => Some((
                RemoteSyncOpKind::DeleteRight,
                re.size,
                "镜像清理右侧多余项 / Mirror delete extra right item".into(),
            )),
            (RemoteSyncDirection::Bidirectional, Some(le), None) => {
                if le.is_dir {
                    Some((
                        RemoteSyncOpKind::CreateDirRight,
                        0,
                        "双向同步新增右侧目录 / Bidirectional create right dir".into(),
                    ))
                } else {
                    Some((
                        RemoteSyncOpKind::CopyLeftToRight,
                        le.size,
                        "双向同步复制左侧文件 / Bidirectional copy left-only file".into(),
                    ))
                }
            }
            (RemoteSyncDirection::Bidirectional, None, Some(re)) => {
                if re.is_dir {
                    Some((
                        RemoteSyncOpKind::CreateDirLeft,
                        0,
                        "双向同步新增左侧目录 / Bidirectional create left dir".into(),
                    ))
                } else {
                    Some((
                        RemoteSyncOpKind::CopyRightToLeft,
                        re.size,
                        "双向同步复制右侧文件 / Bidirectional copy right-only file".into(),
                    ))
                }
            }
            (RemoteSyncDirection::Bidirectional, Some(le), Some(re)) => {
                let diff_ms = le.modified_ms - re.modified_ms;
                if diff_ms > tol_ms {
                    Some((
                        RemoteSyncOpKind::CopyLeftToRight,
                        le.size,
                        "双向同步左侧较新 / Left file newer".into(),
                    ))
                } else if diff_ms < -tol_ms {
                    Some((
                        RemoteSyncOpKind::CopyRightToLeft,
                        re.size,
                        "双向同步右侧较新 / Right file newer".into(),
                    ))
                } else if le.size != re.size {
                    conflicts += 1;
                    Some((
                        RemoteSyncOpKind::Conflict,
                        le.size.max(re.size),
                        "双向同步时间相近但内容体积不同 / Bidirectional conflict".into(),
                    ))
                } else {
                    None
                }
            }
            _ => None,
        };

        if let Some((op, size, reason)) = maybe_op {
            // Skip already-completed file transfers when resuming from a matching checkpoint.
            if req.resume_from_checkpoint
                && matches!(
                    op,
                    RemoteSyncOpKind::CopyLeftToRight | RemoteSyncOpKind::CopyRightToLeft
                )
            {
                let expected_dir = if op == RemoteSyncOpKind::CopyLeftToRight {
                    TransferDirection::LeftToRight
                } else {
                    TransferDirection::RightToLeft
                };
                if let Some(prev) = checkpoint.get_file(&rel) {
                    if prev.status == CheckpointFileStatus::Completed
                        && prev.direction == expected_dir
                        && prev.total_bytes == size
                    {
                        files_skipped_resumed += 1;
                        planned_items.push(RemoteSyncPlanItem {
                            rel_path: rel,
                            is_dir: false,
                            op: RemoteSyncOpKind::SkipCompleted,
                            size,
                            reason: "断点续传已完成，跳过重复传输 / Already completed in checkpoint"
                                .into(),
                        });
                        continue;
                    }
                }
            }
            planned_items.push(RemoteSyncPlanItem {
                rel_path: rel,
                is_dir,
                op,
                size,
                reason,
            });
        }
    }

    let mut result = RemoteToRemoteSyncResult {
        transfer_id: checkpoint.transfer_id.clone(),
        direction: req.direction,
        dry_run: req.dry_run,
        planned_items: planned_items.clone(),
        files_transferred: 0,
        files_skipped_resumed,
        files_deleted: 0,
        dirs_created: 0,
        conflicts,
        bytes_transferred: 0,
        checkpoint_path: checkpoint_path.map(clean_display_path),
        errors: Vec::new(),
    };

    if req.dry_run {
        return Ok(result);
    }

    // Seed pending entries in the checkpoint before execution starts.
    if let Some(cp) = checkpoint_path {
        for item in &planned_items {
            if matches!(
                item.op,
                RemoteSyncOpKind::CopyLeftToRight | RemoteSyncOpKind::CopyRightToLeft
            ) && checkpoint.get_file(&item.rel_path).is_none()
            {
                checkpoint.upsert_file(CheckpointFileEntry {
                    rel_path: item.rel_path.clone(),
                    direction: if item.op == RemoteSyncOpKind::CopyLeftToRight {
                        TransferDirection::LeftToRight
                    } else {
                        TransferDirection::RightToLeft
                    },
                    bytes_transferred: 0,
                    total_bytes: item.size,
                    etag_or_sha256: None,
                    status: CheckpointFileStatus::Pending,
                    attempts: 0,
                    last_error: None,
                });
            }
        }
        checkpoint.save(cp)?;
    }

    // 1. Create needed directories (shallowest first)
    let mut dir_items: Vec<&RemoteSyncPlanItem> = planned_items
        .iter()
        .filter(|i| matches!(i.op, RemoteSyncOpKind::CreateDirLeft | RemoteSyncOpKind::CreateDirRight))
        .collect();
    dir_items.sort_by_key(|i| i.rel_path.matches('/').count());
    for item in dir_items {
        let res = match item.op {
            RemoteSyncOpKind::CreateDirRight => {
                let target = join_remote_paths(&right_sub, &item.rel_path);
                right_backend.create_dir(&target)
            }
            RemoteSyncOpKind::CreateDirLeft => {
                let target = join_remote_paths(&left_sub, &item.rel_path);
                left_backend.create_dir(&target)
            }
            _ => Ok(()),
        };
        match res {
            Ok(()) => result.dirs_created += 1,
            Err(e) => result.errors.push(format!("创建目录 {}: {e}", item.rel_path)),
        }
    }

    // 2. Execute file transfers with retry, resume, and SHA-256 verification
    let base_opts = ResumableTransferOptions {
        max_retries: req.max_retries.unwrap_or(MAX_TRANSFER_RETRIES),
        initial_backoff_ms: default_initial_backoff_ms(),
        verify_sha256: req.verify_sha256,
        resume_from_offset: 0,
    };

    for item in &planned_items {
        let (src_ep, dst_ep, dir_enum) = match item.op {
            RemoteSyncOpKind::CopyLeftToRight => (
                TransferEndpoint::Remote {
                    backend: left_backend.as_ref(),
                    rel_path: join_remote_paths(&left_sub, &item.rel_path),
                    endpoint_label: source_ep.clone(),
                },
                TransferEndpoint::Remote {
                    backend: right_backend.as_ref(),
                    rel_path: join_remote_paths(&right_sub, &item.rel_path),
                    endpoint_label: target_ep.clone(),
                },
                TransferDirection::LeftToRight,
            ),
            RemoteSyncOpKind::CopyRightToLeft => (
                TransferEndpoint::Remote {
                    backend: right_backend.as_ref(),
                    rel_path: join_remote_paths(&right_sub, &item.rel_path),
                    endpoint_label: target_ep.clone(),
                },
                TransferEndpoint::Remote {
                    backend: left_backend.as_ref(),
                    rel_path: join_remote_paths(&left_sub, &item.rel_path),
                    endpoint_label: source_ep.clone(),
                },
                TransferDirection::RightToLeft,
            ),
            _ => continue,
        };

        let mut item_opts = base_opts.clone();
        if req.resume_from_checkpoint {
            if let Some(off) = checkpoint
                .get_file(&item.rel_path)
                .filter(|prev| {
                    prev.status == CheckpointFileStatus::InProgress
                        && prev.direction == dir_enum
                        && prev.bytes_transferred > 0
                        && prev.bytes_transferred < item.size
                })
                .map(|prev| prev.bytes_transferred)
            {
                item_opts.resume_from_offset = off;
            }
        }

        let ckpt_arg = checkpoint_path.map(|cp| (&mut checkpoint, cp, item.rel_path.as_str()));
        match resumable_transfer_file(&src_ep, &dst_ep, &item_opts, ckpt_arg) {
            Ok(report) => {
                result.files_transferred += 1;
                result.bytes_transferred = result
                    .bytes_transferred
                    .saturating_add(report.bytes_transferred);
            }
            Err(e) => {
                result
                    .errors
                    .push(format!("同步文件 {}: {e}", item.rel_path));
            }
        }
    }

    // 3. Delete extra right items in MirrorLeftToRight mode (files first, then deepest dirs first)
    let mut del_items: Vec<&RemoteSyncPlanItem> = planned_items
        .iter()
        .filter(|i| i.op == RemoteSyncOpKind::DeleteRight)
        .collect();
    del_items.sort_by(|a, b| {
        a.is_dir
            .cmp(&b.is_dir)
            .then_with(|| b.rel_path.matches('/').count().cmp(&a.rel_path.matches('/').count()))
    });
    for item in del_items {
        let target = join_remote_paths(&right_sub, &item.rel_path);
        match right_backend.delete_path(&target, item.is_dir) {
            Ok(()) => result.files_deleted += 1,
            Err(e) => result.errors.push(format!("删除右侧项 {}: {e}", item.rel_path)),
        }
    }

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{RemoteProfile, RemoteProtocol, RemoteSecret, RemoteTestResult};
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};

    struct FlakyMemoryBackend {
        files: Mutex<HashMap<String, Vec<u8>>>,
        fail_writes_remaining: AtomicU32,
        fail_reads_remaining: AtomicU32,
        last_read_offset: Mutex<Option<u64>>,
        last_write_offset: Mutex<Option<u64>>,
    }

    impl FlakyMemoryBackend {
        fn new(initial: &[(&str, &[u8])], fail_reads: u32, fail_writes: u32) -> Self {
            let mut map = HashMap::new();
            for (k, v) in initial {
                map.insert((*k).to_string(), (*v).to_vec());
            }
            Self {
                files: Mutex::new(map),
                fail_writes_remaining: AtomicU32::new(fail_writes),
                fail_reads_remaining: AtomicU32::new(fail_reads),
                last_read_offset: Mutex::new(None),
                last_write_offset: Mutex::new(None),
            }
        }
    }

    impl RemoteBackend for FlakyMemoryBackend {
        fn test_connection(&self, _sub_path: &str) -> Result<RemoteTestResult, String> {
            Ok(RemoteTestResult {
                ok: true,
                protocol: RemoteProtocol::Sftp,
                summary: "ok".into(),
                sample_entries: 0,
            })
        }

        fn list_recursive(
            &self,
            _sub_path: &str,
            _max_depth: Option<usize>,
        ) -> Result<Vec<RemoteEntry>, String> {
            let guard = self.files.lock().unwrap();
            Ok(guard
                .iter()
                .map(|(k, v)| RemoteEntry {
                    rel_path: k.clone(),
                    is_dir: false,
                    size: v.len() as u64,
                    modified_ms: 1_700_000_000_000,
                })
                .collect())
        }

        fn read_bytes(&self, full_rel_path: &str) -> Result<Vec<u8>, String> {
            self.read_bytes_from(full_rel_path, 0)
        }

        fn read_bytes_from(&self, full_rel_path: &str, offset: u64) -> Result<Vec<u8>, String> {
            *self.last_read_offset.lock().unwrap() = Some(offset);
            let prev = self.fail_reads_remaining.load(Ordering::SeqCst);
            if prev > 0 {
                self.fail_reads_remaining.fetch_sub(1, Ordering::SeqCst);
                return Err("simulated transient read failure".into());
            }
            let guard = self.files.lock().unwrap();
            let data = guard
                .get(full_rel_path)
                .ok_or_else(|| format!("not found: {full_rel_path}"))?;
            let off = (offset as usize).min(data.len());
            Ok(data[off..].to_vec())
        }

        fn write_bytes(&self, full_rel_path: &str, data: &[u8]) -> Result<(), String> {
            let _ = self.write_bytes_at(full_rel_path, 0, data)?;
            Ok(())
        }

        fn write_bytes_at(
            &self,
            full_rel_path: &str,
            offset: u64,
            data: &[u8],
        ) -> Result<bool, String> {
            *self.last_write_offset.lock().unwrap() = Some(offset);
            let prev = self.fail_writes_remaining.load(Ordering::SeqCst);
            if prev > 0 {
                self.fail_writes_remaining.fetch_sub(1, Ordering::SeqCst);
                return Err("simulated transient write failure".into());
            }
            let mut guard = self.files.lock().unwrap();
            let entry = guard.entry(full_rel_path.to_string()).or_default();
            let off = offset as usize;
            if off == 0 {
                *entry = data.to_vec();
            } else {
                if entry.len() < off {
                    entry.resize(off, 0);
                }
                entry.truncate(off);
                entry.extend_from_slice(data);
            }
            Ok(true)
        }

        fn create_dir(&self, _full_rel_path: &str) -> Result<(), String> {
            Ok(())
        }

        fn delete_path(&self, full_rel_path: &str, _is_dir: bool) -> Result<(), String> {
            self.files.lock().unwrap().remove(full_rel_path);
            Ok(())
        }

        fn supports_byte_resume(&self) -> bool {
            true
        }
    }

    #[test]
    fn checkpoint_save_reload_and_endpoint_matching_work() {
        let dir = std::env::temp_dir().join(format!("cleardiff_ckpt_{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(DEFAULT_CHECKPOINT_FILENAME);

        let mut ckpt = SyncCheckpoint::new("remote://left/src", "remote://right/dst");
        ckpt.upsert_file(CheckpointFileEntry {
            rel_path: "a.bin".into(),
            direction: TransferDirection::LeftToRight,
            bytes_transferred: 512,
            total_bytes: 1024,
            etag_or_sha256: None,
            status: CheckpointFileStatus::InProgress,
            attempts: 1,
            last_error: None,
        });
        ckpt.upsert_file(CheckpointFileEntry {
            rel_path: "done.txt".into(),
            direction: TransferDirection::LeftToRight,
            bytes_transferred: 10,
            total_bytes: 10,
            etag_or_sha256: Some("abc123".into()),
            status: CheckpointFileStatus::Completed,
            attempts: 1,
            last_error: None,
        });
        ckpt.save(&path).unwrap();

        let loaded = SyncCheckpoint::load_or_create(&path, "remote://left/src", "remote://right/dst")
            .unwrap();
        assert_eq!(loaded.transfer_id, ckpt.transfer_id);
        assert_eq!(loaded.pending_count(), 1);
        assert_eq!(loaded.completed_count(), 1);
        assert_eq!(loaded.get_file("a.bin").unwrap().bytes_transferred, 512);

        // Mismatched endpoints produce a clean new checkpoint
        let fresh = SyncCheckpoint::load_or_create(&path, "remote://other", "remote://right/dst")
            .unwrap();
        assert_ne!(fresh.transfer_id, ckpt.transfer_id);
        assert!(fresh.files.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resumable_transfer_retries_with_backoff_and_resumes_from_byte_offset() {
        let dir = std::env::temp_dir().join(format!("cleardiff_resume_{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let ckpt_path = dir.join(DEFAULT_CHECKPOINT_FILENAME);

        // 1. Remote -> Local byte-offset resume using pre-existing .cdpart prefix + 2 transient failures
        let full_payload = b"0123456789ABCDEF_RESUMED_TAIL";
        let src_backend = FlakyMemoryBackend::new(&[("big.bin", full_payload)], 2, 0);
        let dst_local = dir.join("big.bin");
        fs::write(staging_part_path(&dst_local), &full_payload[..10]).unwrap();

        let mut ckpt = SyncCheckpoint::new("remote://src", "local://dst");
        let opts = ResumableTransferOptions {
            max_retries: 3,
            initial_backoff_ms: 1,
            verify_sha256: true,
            resume_from_offset: 10,
        };
        let report = resumable_transfer_file(
            &TransferEndpoint::Remote {
                backend: &src_backend,
                rel_path: "big.bin".into(),
                endpoint_label: "remote://src".into(),
            },
            &TransferEndpoint::Local(dst_local.clone()),
            &opts,
            Some((&mut ckpt, &ckpt_path, "big.bin")),
        )
        .unwrap();

        assert_eq!(report.attempts, 3);
        assert_eq!(report.resumed_from_offset, 10);
        assert_eq!(report.bytes_transferred, (full_payload.len() - 10) as u64);
        assert_eq!(report.total_bytes, full_payload.len() as u64);
        assert_eq!(report.sha256, sha256_hex(full_payload));
        assert!(report.verified);
        assert_eq!(*src_backend.last_read_offset.lock().unwrap(), Some(10));
        assert_eq!(fs::read(&dst_local).unwrap(), full_payload);
        assert_eq!(
            ckpt.get_file("big.bin").unwrap().status,
            CheckpointFileStatus::Completed
        );

        // 2. Local -> Remote offset write resume with SHA-256 readback verification
        let dst_backend = FlakyMemoryBackend::new(&[("up.bin", &full_payload[..16])], 0, 1);
        let up_opts = ResumableTransferOptions {
            max_retries: 3,
            initial_backoff_ms: 1,
            verify_sha256: true,
            resume_from_offset: 16,
        };
        let up_report = resumable_transfer_file(
            &TransferEndpoint::Local(dst_local),
            &TransferEndpoint::Remote {
                backend: &dst_backend,
                rel_path: "up.bin".into(),
                endpoint_label: "remote://dst".into(),
            },
            &up_opts,
            None,
        )
        .unwrap();
        assert_eq!(up_report.attempts, 2);
        assert_eq!(up_report.resumed_from_offset, 16);
        assert!(up_report.verified);
        assert_eq!(*dst_backend.last_write_offset.lock().unwrap(), Some(16));
        assert_eq!(dst_backend.read_bytes("up.bin").unwrap(), full_payload);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn protocol_serde_and_secret_debug_redaction_work() {
        for (proto, camel, snake) in [
            (RemoteProtocol::OneDrive, "\"oneDrive\"", "\"one_drive\""),
            (RemoteProtocol::Dropbox, "\"dropbox\"", "\"dropbox\""),
            (
                RemoteProtocol::GoogleDrive,
                "\"googleDrive\"",
                "\"google_drive\"",
            ),
            (
                RemoteProtocol::AliyunDrive,
                "\"aliyunDrive\"",
                "\"aliyun_drive\"",
            ),
            (
                RemoteProtocol::BaiduNetdisk,
                "\"baiduNetdisk\"",
                "\"baidu_netdisk\"",
            ),
            (RemoteProtocol::Webdav, "\"webdav\"", "\"web_dav\""),
        ] {
            assert_eq!(serde_json::to_string(&proto).unwrap(), camel);
            assert_eq!(serde_json::from_str::<RemoteProtocol>(camel).unwrap(), proto);
            assert_eq!(serde_json::from_str::<RemoteProtocol>(snake).unwrap(), proto);
        }

        // Backward compatibility: legacy RemoteProfile JSON without new cloud fields deserializes cleanly
        let legacy_json = r#"{
            "id": "p1",
            "name": "Legacy SFTP",
            "protocol": "sftp",
            "host": "example.com",
            "port": 22,
            "username": "deploy",
            "basePath": "/srv",
            "bucket": "",
            "region": "",
            "useTls": true,
            "pathStyle": true,
            "privateKeyPath": "",
            "hostFingerprint": "",
            "hasSecret": true
        }"#;
        let parsed: RemoteProfile = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(parsed.protocol, RemoteProtocol::Sftp);
        assert!(parsed.drive_id.is_empty());
        assert!(parsed.api_endpoint.is_empty());

        // Redacted Debug guarantees secrets never appear in formatted debug output
        let secret = RemoteSecret {
            password: "SUPER_SECRET_PASSWORD".into(),
            private_key_passphrase: "KEY_PASSPHRASE".into(),
            session_token: "STS_TOKEN_999".into(),
            access_token: "OAUTH_ACCESS_SECRET".into(),
            refresh_token: "OAUTH_REFRESH_SECRET".into(),
            oauth_client_secret: "OAUTH_CLIENT_SECRET_XYZ".into(),
            ..Default::default()
        };
        let cfg = RemoteConnectionConfig::new(parsed, secret);
        let dbg = format!("{cfg:?}");
        assert!(!dbg.contains("SUPER_SECRET_PASSWORD"));
        assert!(!dbg.contains("OAUTH_ACCESS_SECRET"));
        assert!(!dbg.contains("OAUTH_REFRESH_SECRET"));
        assert!(!dbg.contains("OAUTH_CLIENT_SECRET_XYZ"));
        assert!(dbg.contains("[REDACTED]"));
    }

    #[test]
    fn sync_remote_to_remote_cross_protocol_webdav_to_s3_supports_dry_run_and_checkpoint_resume() {
        // Spawn a lightweight mock WebDAV server (left) and mock S3 server (right)
        let dav_store: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::new(Mutex::new(HashMap::from([
            ("/dav/alpha.txt".to_string(), b"alpha-v1".to_vec()),
            ("/dav/beta.txt".to_string(), b"beta-v1".to_vec()),
        ])));
        let dav_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let dav_addr = dav_listener.local_addr().unwrap();
        let dav_srv = Arc::clone(&dav_store);
        std::thread::spawn(move || {
            for stream in dav_listener.incoming().take(12).flatten() {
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
                if method == "PROPFIND" {
                    let guard = dav_srv.lock().unwrap();
                    let mut resp_items = String::from(
                        "<d:response><d:href>/dav/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop></d:propstat></d:response>",
                    );
                    for (k, v) in guard.iter() {
                        resp_items.push_str(&format!(
                            "<d:response><d:href>{k}</d:href><d:propstat><d:prop><d:resourcetype/><d:getcontentlength>{}</d:getcontentlength><d:getlastmodified>Sun, 13 Dec 2026 10:00:00 GMT</d:getlastmodified></d:prop></d:propstat></d:response>",
                            v.len()
                        ));
                    }
                    let xml = format!(
                        "<?xml version=\"1.0\" encoding=\"utf-8\"?><d:multistatus xmlns:d=\"DAV:\">{resp_items}</d:multistatus>"
                    );
                    let resp = format!(
                        "HTTP/1.1 207 Multi-Status\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        xml.len(),
                        xml
                    );
                    let _ = sock.write_all(resp.as_bytes());
                } else if method == "GET" {
                    let guard = dav_srv.lock().unwrap();
                    if let Some(data) = guard.get(target) {
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            data.len()
                        );
                        let _ = sock.write_all(hdr.as_bytes());
                        let _ = sock.write_all(data);
                    } else {
                        let _ = sock.write_all(
                            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        );
                    }
                }
            }
        });

        let s3_store: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::new(Mutex::new(HashMap::from([(
            "dst/stale.txt".to_string(),
            b"delete-me".to_vec(),
        )])));
        let s3_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let s3_addr = s3_listener.local_addr().unwrap();
        let s3_srv = Arc::clone(&s3_store);
        std::thread::spawn(move || {
            for stream in s3_listener.incoming().take(20).flatten() {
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
                let mut body = vec![0u8; clen];
                if clen > 0 {
                    let _ = reader.read_exact(&mut body);
                }
                let mut sock = stream;
                let path_only = target.split('?').next().unwrap_or(target);
                let key = path_only.strip_prefix("/sync-bucket/").unwrap_or("");
                if method == "GET" && target.contains("list-type=2") {
                    let guard = s3_srv.lock().unwrap();
                    let mut contents = String::new();
                    for (k, v) in guard.iter() {
                        contents.push_str(&format!(
                            "<Contents><Key>{k}</Key><Size>{}</Size><LastModified>2026-12-13T10:00:00Z</LastModified></Contents>",
                            v.len()
                        ));
                    }
                    let xml = format!(
                        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><ListBucketResult><IsTruncated>false</IsTruncated>{contents}</ListBucketResult>"
                    );
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        xml.len(),
                        xml
                    );
                    let _ = sock.write_all(resp.as_bytes());
                } else if method == "GET" {
                    let guard = s3_srv.lock().unwrap();
                    if let Some(data) = guard.get(key) {
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            data.len()
                        );
                        let _ = sock.write_all(hdr.as_bytes());
                        let _ = sock.write_all(data);
                    } else {
                        let _ = sock.write_all(
                            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        );
                    }
                } else if method == "PUT" {
                    s3_srv.lock().unwrap().insert(key.to_string(), body);
                    let _ = sock.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                } else if method == "DELETE" {
                    s3_srv.lock().unwrap().remove(key);
                    let _ = sock.write_all(
                        b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
            }
        });

        let left_cfg = RemoteConnectionConfig::new(
            RemoteProfile {
                id: "left-dav".into(),
                name: "Left WebDAV".into(),
                protocol: RemoteProtocol::Webdav,
                host: format!("http://{dav_addr}"),
                port: dav_addr.port(),
                base_path: "dav".into(),
                use_tls: false,
                ..Default::default()
            },
            RemoteSecret::default(),
        );
        let right_cfg = RemoteConnectionConfig::new(
            RemoteProfile {
                id: "right-s3".into(),
                name: "Right S3".into(),
                protocol: RemoteProtocol::S3,
                host: format!("http://{s3_addr}"),
                port: s3_addr.port(),
                username: "AKID".into(),
                base_path: "dst".into(),
                bucket: "sync-bucket".into(),
                region: "us-east-1".into(),
                use_tls: false,
                path_style: true,
                ..Default::default()
            },
            RemoteSecret {
                password: "SECRET".into(),
                ..Default::default()
            },
        );

        let tmp = std::env::temp_dir().join(format!("cleardiff_r2r_{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let ckpt_path = tmp.join(DEFAULT_CHECKPOINT_FILENAME);

        // 1. Dry-run plans copies + mirror delete without modifying S3
        let dry_req = RemoteToRemoteSyncRequest {
            direction: RemoteSyncDirection::MirrorLeftToRight,
            dry_run: true,
            ..Default::default()
        };
        let dry_res =
            sync_remote_to_remote(&left_cfg, &right_cfg, &dry_req, Some(&ckpt_path)).unwrap();
        assert!(dry_res.dry_run);
        assert_eq!(dry_res.files_transferred, 0);
        assert_eq!(dry_res.planned_items.len(), 3);
        assert!(!ckpt_path.exists());

        // 2. Real MirrorLeftToRight run copies alpha + beta and deletes stale.txt
        let run_req = RemoteToRemoteSyncRequest {
            direction: RemoteSyncDirection::MirrorLeftToRight,
            dry_run: false,
            verify_sha256: true,
            ..Default::default()
        };
        let run_res =
            sync_remote_to_remote(&left_cfg, &right_cfg, &run_req, Some(&ckpt_path)).unwrap();
        assert!(run_res.errors.is_empty(), "unexpected errors: {:?}", run_res.errors);
        assert_eq!(run_res.files_transferred, 2);
        assert_eq!(run_res.files_deleted, 1);
        assert_eq!(
            s3_store.lock().unwrap().get("dst/alpha.txt").map(Vec::as_slice),
            Some(b"alpha-v1".as_slice())
        );
        assert_eq!(
            s3_store.lock().unwrap().get("dst/beta.txt").map(Vec::as_slice),
            Some(b"beta-v1".as_slice())
        );
        assert!(!s3_store.lock().unwrap().contains_key("dst/stale.txt"));

        // Verify persisted checkpoint recorded both completed entries
        let saved_ckpt = SyncCheckpoint::load(&ckpt_path).unwrap();
        assert_eq!(saved_ckpt.completed_count(), 2);

        // 3. Re-run with checkpoint after removing alpha.txt on target: checkpoint skips completed alpha.txt
        s3_store.lock().unwrap().remove("dst/alpha.txt");
        let resume_res =
            sync_remote_to_remote(&left_cfg, &right_cfg, &run_req, Some(&ckpt_path)).unwrap();
        assert!(resume_res.errors.is_empty());
        assert_eq!(resume_res.files_skipped_resumed, 1);
        assert_eq!(resume_res.files_transferred, 0);

        let _ = fs::remove_dir_all(&tmp);
    }
}
