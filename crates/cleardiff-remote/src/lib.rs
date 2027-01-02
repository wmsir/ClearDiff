//! Unified remote storage & comparison engine for ClearDiff.
//!
//! Supports FTP, Explicit FTPS, SFTP, WebDAV, S3 / S3-compatible object storage,
//! Cloud drives (OneDrive, Dropbox, Google Drive, Aliyun Drive, Baidu Netdisk) with
//! local loopback OAuth 2.0 PKCE + silent token auto-refresh, LAN SMB (`smb://`), and
//! read-only SVN (`svn://` / `svn+ssh://` / `http://` / `https://`) via virtual
//! `remote://<profile_id>/<subpath>` URIs that plug cleanly into ClearDiff's native
//! `FolderCompareResult` and `TextFileDocument` models, plus resumable cross-protocol
//! Remote-to-Remote synchronization, Remote 3-way merge, Remote `.cdsnap` snapshots,
//! recursive remote copy, and SSH/AWS config discovery.

pub mod cloud;
pub mod cloud_oauth;
pub mod ftp;
pub mod resume;
pub mod s3;
pub mod sftp;
pub mod smb;
pub mod svn;
pub mod types;
pub mod webdav;

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::Arc;
use std::time::{Duration, Instant, UNIX_EPOCH};

use cleardiff_core::{
    apply_document_extraction_with_options, atomic_write_bytes, clean_display_path, decode_bytes,
    detect_language_from_path, encode_text, is_archive_path, is_probably_binary, is_snapshot_path,
    resolve_user_path, sha256_hex, split_archive_virtual_path, validate_path,
    DocumentExtractOptions, LineEnding, TextFileDocument,
};
use cleardiff_diff::{diff_texts, merge_three_way};
use cleardiff_fs::{
    delete_path_with_mode, plan_folder_sync, CompareCriteria, FolderCompareOptions,
    FolderCompareResult, FolderCompareStats, FolderDiffStatus, FolderEntryNode, FolderMergeAction,
    FolderMergeEntry, FolderMergePlan, FolderMergeStats, FolderMergeStatus, FolderSnapshot,
    FolderSnapshotEntry, SideFileMeta, SyncActionItem, SyncActionKind, SyncExecutionReport,
    SyncPlan, SyncPreset, SNAPSHOT_FORMAT, SNAPSHOT_VERSION,
};
use globset::{Glob, GlobSet, GlobSetBuilder};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

pub use cloud::{
    connect_cloud, encode_dropbox_api_arg, is_loopback_url, validate_cloud_url, AliyunDriveClient,
    BaiduNetdiskClient, DropboxClient, GoogleDriveClient, OneDriveClient,
};
pub use cloud_oauth::{
    build_cloud_oauth_authorize_url, compute_pkce_s256_challenge, constant_time_eq,
    default_cloud_oauth_endpoints, exchange_cloud_oauth_code, generate_pkce_pair,
    refresh_cloud_oauth_token, start_cloud_oauth_loopback_flow, CloudOAuthEndpoints,
    CloudOAuthStartRequest, CloudOAuthTokenSet, PkcePair, DEFAULT_OAUTH_TIMEOUT_SECS,
    OAUTH_REFRESH_LEAD_MS,
};
pub use resume::{
    resumable_transfer_file, sync_remote_to_remote, CheckpointFileEntry, CheckpointFileStatus,
    RemoteSyncDirection, RemoteSyncOpKind, RemoteSyncPlanItem, RemoteToRemoteSyncRequest,
    RemoteToRemoteSyncResult, ResumableTransferOptions, ResumableTransferReport, SyncCheckpoint,
    TransferDirection, TransferEndpoint, CHECKPOINT_SCHEMA_VERSION, DEFAULT_CHECKPOINT_FILENAME,
    MAX_TRANSFER_RETRIES,
};
pub use s3::{
    build_s3_complete_multipart_xml, load_aws_credentials_profile, parse_aws_credentials_profile,
    parse_s3_complete_multipart_xml, parse_s3_initiate_multipart_xml, plan_s3_multipart_chunks,
    AwsProfileCredentials, S3Backend, S3Client, S3MultipartCompleteInfo, S3MultipartPart,
    S3MultipartUploadResult, S3_MAX_MULTIPART_PARTS, S3_MULTIPART_PART_BYTES,
    S3_MULTIPART_THRESHOLD_BYTES,
};
pub use sftp::{
    detect_ssh_agent_socket, import_system_known_hosts, parse_known_hosts_str,
    parse_proxy_jump_chain, parse_ssh_config_for_host, parse_ssh_config_str_for_host,
    KnownHostEntry, ProxyJumpHop, SshConfigHint, MAX_PROXY_JUMP_HOPS, MAX_SSH_AGENT_KEYS,
    WINDOWS_OPENSSH_AGENT_PIPE,
};
pub use smb::{
    build_windows_unc_path, is_mounted_smb_path, parse_smb_uri, parse_smbclient_dir_output,
    resolve_smb_uri_to_unc, validate_smb_rel_path, SmbBackend, SmbTarget,
};
pub use svn::{
    build_svn_target_url, parse_svn_blame_xml, parse_svn_info_xml, parse_svn_list_xml,
    parse_svn_log_xml, svn_blame, svn_cat, svn_diff, svn_log, validate_svn_revision,
    validate_svn_target, validate_svn_url, SvnBackend, SvnBlameLine, SvnListEntry, SvnLogEntry,
    SvnRepoInfo,
};
pub use types::{
    build_remote_uri, is_remote_uri, join_remote_paths, normalize_remote_rel_path,
    parse_remote_uri, CloudSecret, RemoteBackend, RemoteConnectionConfig, RemoteEntry,
    RemoteProfile, RemoteProtocol, RemoteRangeChunk, RemoteReader, RemoteSecret, RemoteTestResult,
    MAX_REMOTE_ENTRIES, MAX_REMOTE_FILE_BYTES, MAX_REMOTE_RANGE_BYTES, REMOTE_URI_SCHEME,
};

const CANCELLED_ERR: &str = "[CLEARDIFF_CANCELLED] 远程操作已取消 / Remote operation cancelled";
const MAX_REMOTE_MERGE_TEXT_BYTES: u64 = 16 * 1024 * 1024;

#[inline]
fn is_cancelled(flag: &Option<Arc<AtomicBool>>) -> bool {
    flag.as_ref()
        .is_some_and(|f| f.load(AtomicOrdering::Relaxed))
}

pub fn connect_remote(
    profile: &RemoteProfile,
    secret: &RemoteSecret,
) -> Result<Box<dyn RemoteBackend>, String> {
    match profile.protocol {
        RemoteProtocol::Webdav => Ok(Box::new(webdav::WebDavClient::new(profile, secret)?)),
        RemoteProtocol::S3 => Ok(Box::new(s3::S3Client::new(profile, secret)?)),
        RemoteProtocol::Ftp | RemoteProtocol::Ftps => {
            Ok(Box::new(ftp::FtpClient::new(profile, secret)?))
        }
        RemoteProtocol::Sftp => Ok(Box::new(sftp::SftpClient::new(profile, secret)?)),
        RemoteProtocol::OneDrive
        | RemoteProtocol::Dropbox
        | RemoteProtocol::GoogleDrive
        | RemoteProtocol::AliyunDrive
        | RemoteProtocol::BaiduNetdisk => cloud::connect_cloud(profile, secret),
        RemoteProtocol::Smb => Ok(Box::new(smb::SmbBackend::new(profile, secret)?)),
        RemoteProtocol::Svn => Ok(Box::new(svn::SvnBackend::new(profile, secret)?)),
    }
}

/// Tests connectivity to any supported remote/cloud profile at `sub_path`.
pub fn test_remote_connection(
    profile: &RemoteProfile,
    secret: &RemoteSecret,
    sub_path: &str,
) -> Result<RemoteTestResult, String> {
    let backend = connect_remote(profile, secret)?;
    backend.test_connection(sub_path)
}

/// Recursively lists entries under `sub_path` for any supported remote/cloud profile.
pub fn list_remote_dir(
    profile: &RemoteProfile,
    secret: &RemoteSecret,
    sub_path: &str,
    max_depth: Option<usize>,
) -> Result<Vec<RemoteEntry>, String> {
    let backend = connect_remote(profile, secret)?;
    backend.list_recursive(sub_path, max_depth)
}

/// Reads raw bytes of a remote/cloud file (bounded by [`MAX_REMOTE_FILE_BYTES`]).
pub fn read_remote_file(
    profile: &RemoteProfile,
    secret: &RemoteSecret,
    sub_path: &str,
) -> Result<Vec<u8>, String> {
    let backend = connect_remote(profile, secret)?;
    backend.read_bytes(sub_path)
}

/// Reads a bounded byte range `[offset, offset + max_len)` from a remote/cloud file
/// (capped at [`MAX_REMOTE_RANGE_BYTES`] = 16 MiB per call) without loading large files
/// into memory.
pub fn read_remote_file_range(
    profile: &RemoteProfile,
    secret: &RemoteSecret,
    rel_path: &str,
    offset: u64,
    max_len: usize,
) -> Result<RemoteRangeChunk, String> {
    let backend = connect_remote(profile, secret)?;
    backend.read_range(rel_path, offset, max_len)
}

/// Writes raw bytes to a remote/cloud file, creating intermediate directories when needed.
pub fn write_remote_file(
    profile: &RemoteProfile,
    secret: &RemoteSecret,
    sub_path: &str,
    data: &[u8],
) -> Result<(), String> {
    let backend = connect_remote(profile, secret)?;
    backend.write_bytes(sub_path, data)
}

/// Deletes a file or directory on any supported remote/cloud backend.
pub fn delete_remote_file(
    profile: &RemoteProfile,
    secret: &RemoteSecret,
    sub_path: &str,
    is_dir: bool,
) -> Result<(), String> {
    let backend = connect_remote(profile, secret)?;
    backend.delete_path(sub_path, is_dir)
}

/// Renames or moves a remote file or directory across any supported backend.
pub fn rename_remote_entry(
    profile: &RemoteProfile,
    secret: &RemoteSecret,
    old_path: &str,
    new_path: &str,
) -> Result<(), String> {
    let backend = connect_remote(profile, secret)?;
    backend.rename_entry(old_path, new_path)
}

/// Updates the modification time (`unix_secs`, UTC epoch seconds) on a remote file when supported.
pub fn set_remote_mtime(
    profile: &RemoteProfile,
    secret: &RemoteSecret,
    sub_path: &str,
    unix_secs: i64,
) -> Result<(), String> {
    let backend = connect_remote(profile, secret)?;
    backend.set_mtime(sub_path, unix_secs)
}

/// Compares any combination of Local/Remote/Cloud folders (alias to [`compare_sides_with_remote`]).
pub fn compare_remote_folders(
    left: SideSource,
    right: SideSource,
    options: &FolderCompareOptions,
) -> Result<FolderCompareResult, String> {
    compare_sides_with_remote(left, right, options)
}

#[allow(clippy::large_enum_variant)]
#[derive(Clone)]
pub enum SideSource {
    Local(PathBuf),
    Remote {
        profile: RemoteProfile,
        secret: RemoteSecret,
        sub_path: String,
    },
}

/// Report returned by [`copy_remote_recursive`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRecursiveCopyReport {
    pub files_copied: usize,
    pub dirs_created: usize,
    pub bytes_copied: u64,
    pub errors: Vec<String>,
}

/// Options for [`execute_remote_folder_sync`], supporting backup-on-overwrite/delete and mtime sync.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteFolderSyncOptions {
    #[serde(default)]
    pub preset: SyncPreset,
    #[serde(default)]
    pub dry_run: bool,
    /// Optional local backup directory where overwritten/deleted files (from either Local or Remote
    /// sides) are saved as `<backup_dir>/<YYYYMMDD-HHMMSS>/<rel_path>` prior to modification.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_dir: Option<String>,
    #[serde(default)]
    pub permanent_delete: bool,
    #[serde(default)]
    pub preserve_mtime: bool,
}

struct ScannedItem {
    meta: SideFileMeta,
    rel_for_fetch: String,
}

#[cfg(unix)]
fn extract_local_posix_mode(meta: &fs::Metadata, is_dir: bool) -> (Option<u32>, Option<bool>) {
    use std::os::unix::fs::PermissionsExt;
    let mode = meta.permissions().mode() & 0o7777;
    let is_exec = if is_dir {
        None
    } else {
        Some((mode & 0o111) != 0)
    };
    (Some(mode), is_exec)
}

#[cfg(not(unix))]
fn extract_local_posix_mode(_meta: &fs::Metadata, _is_dir: bool) -> (Option<u32>, Option<bool>) {
    (None, None)
}

fn compile_glob_set(masks: &[String]) -> GlobSet {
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

fn validate_safe_rel_path(raw: &str) -> Result<PathBuf, String> {
    if raw.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(format!("相对路径包含非法控制字符: {raw}"));
    }
    let normalized = raw.replace('\\', "/");
    if normalized.trim().is_empty() || normalized.starts_with('/') {
        return Err(format!("非法的相对路径: {raw}"));
    }
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(format!("拒绝带盘符的相对路径: {raw}"));
    }
    let mut out = PathBuf::new();
    let mut count = 0usize;
    for comp in Path::new(&normalized).components() {
        match comp {
            Component::Normal(seg) => {
                out.push(seg);
                count += 1;
            }
            _ => return Err(format!("拒绝越界相对路径: {raw}")),
        }
    }
    if count == 0 {
        return Err(format!("相对路径不能为空: {raw}"));
    }
    Ok(out)
}

fn resolve_local_confined_child(root: &Path, safe_rel: &Path) -> Result<PathBuf, String> {
    let canon_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut cur = root.to_path_buf();
    let mut deepest_existing: Option<PathBuf> = None;
    for comp in safe_rel.components() {
        let Component::Normal(seg) = comp else {
            return Err(format!("拒绝非法相对路径组件: {}", safe_rel.display()));
        };
        cur.push(seg);
        match fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(format!("拒绝通过符号链接操作目录外路径: {}", safe_rel.display()));
                }
                deepest_existing = Some(cur.clone());
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) => return Err(e.to_string()),
        }
    }
    let full = root.join(safe_rel);
    if let Some(existing) = deepest_existing {
        if let Ok(canon) = fs::canonicalize(&existing) {
            if !canon.starts_with(&canon_root) {
                return Err(format!("路径越界逃逸根目录: {}", safe_rel.display()));
            }
        }
    }
    Ok(full)
}

fn apply_local_mtime_ms(path: &Path, modified_ms: i64) {
    if modified_ms <= 0 {
        return;
    }
    if let Ok(f) = fs::OpenOptions::new()
        .write(true)
        .truncate(false)
        .open(path)
    {
        let st = UNIX_EPOCH + Duration::from_millis(modified_ms as u64);
        let _ = f.set_modified(st);
    }
}

fn local_mtime_secs(path: &Path) -> Option<i64> {
    fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs() as i64)
}

fn scan_local_side(
    root: &Path,
    options: &FolderCompareOptions,
    cancel_flag: &Option<Arc<AtomicBool>>,
) -> Result<BTreeMap<String, ScannedItem>, String> {
    if is_cancelled(cancel_flag) {
        return Err(CANCELLED_ERR.into());
    }
    if !root.is_dir() {
        return Err(format!("本地目录不存在: {}", root.display()));
    }
    let mut map = BTreeMap::new();
    let mut walker = WalkDir::new(root).follow_links(options.follow_symlinks);
    if let Some(md) = options.max_depth {
        walker = walker.max_depth(md.saturating_add(1));
    }
    for entry in walker.into_iter().flatten() {
        if is_cancelled(cancel_flag) {
            return Err(CANCELLED_ERR.into());
        }
        if entry.depth() == 0 {
            continue;
        }
        let ft = entry.file_type();
        // Skip symlinks (when !follow_symlinks) and special files (FIFOs/sockets/devices) to
        // prevent escaping root or hanging indefinitely on a FIFO during remote content compare.
        if (!options.follow_symlinks && ft.is_symlink()) || (!ft.is_file() && !ft.is_dir()) {
            continue;
        }
        let Ok(rel_os) = entry.path().strip_prefix(root) else {
            continue;
        };
        let rel = normalize_remote_rel_path(&rel_os.to_string_lossy());
        if rel.is_empty() {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let is_dir = meta.is_dir();
        let modified_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let (posix_mode, is_executable) = extract_local_posix_mode(&meta, is_dir);
        map.insert(
            rel.clone(),
            ScannedItem {
                meta: SideFileMeta {
                    full_path: clean_display_path(entry.path()),
                    size: if is_dir { 0 } else { meta.len() },
                    modified_ms,
                    is_dir,
                    is_archive_entry: false,
                    crc32: None,
                    is_executable,
                    posix_mode,
                    symlink_target: None,
                    win_attributes: None,
                },
                rel_for_fetch: rel,
            },
        );
        if map.len() >= MAX_REMOTE_ENTRIES {
            break;
        }
    }
    Ok(map)
}

fn scan_remote_side(
    profile: &RemoteProfile,
    backend: &dyn RemoteBackend,
    sub_path: &str,
    options: &FolderCompareOptions,
    cancel_flag: &Option<Arc<AtomicBool>>,
) -> Result<BTreeMap<String, ScannedItem>, String> {
    if is_cancelled(cancel_flag) {
        return Err(CANCELLED_ERR.into());
    }
    let entries = backend.list_recursive(sub_path, options.max_depth)?;
    if is_cancelled(cancel_flag) {
        return Err(CANCELLED_ERR.into());
    }
    let mut map = BTreeMap::new();
    for e in entries {
        let full_sub = join_remote_paths(sub_path, &e.rel_path);
        let uri = build_remote_uri(&profile.id, &full_sub);
        map.insert(
            e.rel_path.clone(),
            ScannedItem {
                meta: SideFileMeta {
                    full_path: uri,
                    size: if e.is_dir { 0 } else { e.size },
                    modified_ms: e.modified_ms,
                    is_dir: e.is_dir,
                    is_archive_entry: false,
                    crc32: None,
                    is_executable: None,
                    posix_mode: None,
                    symlink_target: None,
                    win_attributes: None,
                },
                rel_for_fetch: full_sub,
            },
        );
    }
    Ok(map)
}

fn read_local_bounded(path: &str) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let file = fs::File::open(path).map_err(|e| format!("读取本地文件失败 ({path}): {e}"))?;
    if let Ok(meta) = file.metadata() {
        if meta.len() > MAX_REMOTE_FILE_BYTES {
            return Err(format!(
                "本地文件体积 ({} MB) 超过远程内容比对上限 ({} MB): {path}",
                meta.len() / (1024 * 1024),
                MAX_REMOTE_FILE_BYTES / (1024 * 1024)
            ));
        }
    }
    let mut buf = Vec::new();
    file.take(MAX_REMOTE_FILE_BYTES.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| format!("读取本地文件失败 ({path}): {e}"))?;
    if buf.len() as u64 > MAX_REMOTE_FILE_BYTES {
        return Err(format!(
            "本地文件体积超过远程内容比对上限 ({} MB): {path}",
            MAX_REMOTE_FILE_BYTES / (1024 * 1024)
        ));
    }
    Ok(buf)
}

fn read_side_bytes<'a>(
    side: &SideSource,
    backend: Option<&'a dyn RemoteBackend>,
    reader_slot: &mut Option<Box<dyn RemoteReader + 'a>>,
    item: &ScannedItem,
) -> Result<Vec<u8>, String> {
    match side {
        SideSource::Local(_) => read_local_bounded(&item.meta.full_path),
        SideSource::Remote { .. } => {
            if reader_slot.is_none() {
                let b = backend.ok_or_else(|| "远程连接未初始化".to_string())?;
                *reader_slot = Some(b.open_reader()?);
            }
            reader_slot
                .as_mut()
                .unwrap()
                .read_bytes(&item.rel_for_fetch)
        }
    }
}

/// Compares any combination of Local <-> Remote or Remote <-> Remote folders, producing ClearDiff's
/// native `FolderCompareResult` so the existing FolderCompareView tree & actions work identically.
pub fn compare_sides_with_remote(
    left: SideSource,
    right: SideSource,
    options: &FolderCompareOptions,
) -> Result<FolderCompareResult, String> {
    compare_sides_with_remote_cancellable(left, right, options, None, None)
}

/// Progress callback invoked with `(processed_count, rel_path)` during remote compare, copy, or sync.
pub type RemoteProgressCallback<'a> = &'a dyn Fn(u64, &str);

/// Cancellable & progress-reporting variant of [`compare_sides_with_remote`].
/// Checks `cancel_flag` throughout scanning and file comparison and reports `(processed_count, rel_path)`
/// via `on_progress`.
pub fn compare_sides_with_remote_cancellable(
    left: SideSource,
    right: SideSource,
    options: &FolderCompareOptions,
    cancel_flag: Option<Arc<AtomicBool>>,
    on_progress: Option<RemoteProgressCallback<'_>>,
) -> Result<FolderCompareResult, String> {
    if is_cancelled(&cancel_flag) {
        return Err(CANCELLED_ERR.into());
    }

    let left_backend: Option<Box<dyn RemoteBackend>> = match &left {
        SideSource::Remote {
            profile, secret, ..
        } => Some(connect_remote(profile, secret)?),
        SideSource::Local(_) => None,
    };
    if is_cancelled(&cancel_flag) {
        return Err(CANCELLED_ERR.into());
    }
    let right_backend: Option<Box<dyn RemoteBackend>> = match &right {
        SideSource::Remote {
            profile, secret, ..
        } => Some(connect_remote(profile, secret)?),
        SideSource::Local(_) => None,
    };

    // Scan both sides concurrently so Remote <-> Local and Remote <-> Remote halve wall-clock time.
    let (left_res, right_res) = std::thread::scope(|s| {
        let cancel_ref = &cancel_flag;
        let lh = s.spawn(|| match &left {
            SideSource::Local(p) => {
                Ok((clean_display_path(p), scan_local_side(p, options, cancel_ref)?))
            }
            SideSource::Remote {
                profile, sub_path, ..
            } => Ok((
                build_remote_uri(&profile.id, sub_path),
                scan_remote_side(
                    profile,
                    left_backend.as_deref().unwrap(),
                    sub_path,
                    options,
                    cancel_ref,
                )?,
            )),
        });
        let rh = s.spawn(|| match &right {
            SideSource::Local(p) => {
                Ok((clean_display_path(p), scan_local_side(p, options, cancel_ref)?))
            }
            SideSource::Remote {
                profile, sub_path, ..
            } => Ok((
                build_remote_uri(&profile.id, sub_path),
                scan_remote_side(
                    profile,
                    right_backend.as_deref().unwrap(),
                    sub_path,
                    options,
                    cancel_ref,
                )?,
            )),
        });
        let l: Result<(String, BTreeMap<String, ScannedItem>), String> = lh
            .join()
            .unwrap_or_else(|_| Err("左侧扫描线程异常退出".into()));
        let r: Result<(String, BTreeMap<String, ScannedItem>), String> = rh
            .join()
            .unwrap_or_else(|_| Err("右侧扫描线程异常退出".into()));
        (l, r)
    });
    let (left_root_display, left_map) = left_res?;
    let (right_root_display, right_map) = right_res?;
    if is_cancelled(&cancel_flag) {
        return Err(CANCELLED_ERR.into());
    }

    let mut left_reader: Option<Box<dyn RemoteReader + '_>> = None;
    let mut right_reader: Option<Box<dyn RemoteReader + '_>> = None;
    let mut rules_no_inline = options.text_rules.clone();
    rules_no_inline.compute_inline = false;

    let include_set = compile_glob_set(&options.include_masks);
    let exclude_set = compile_glob_set(&options.exclude_masks);
    let has_include = !options.include_masks.iter().all(|s| s.trim().is_empty());

    let mut all_keys: BTreeSet<String> = BTreeSet::new();
    for k in left_map.keys() {
        all_keys.insert(k.clone());
    }
    for k in right_map.keys() {
        all_keys.insert(k.clone());
    }

    let started = Instant::now();
    let tol_ms = options.timestamp_tolerance_secs.max(0) * 1000;
    let mut entries = Vec::new();
    let mut stats = FolderCompareStats::default();
    let mut processed = 0u64;

    for rel in all_keys {
        if is_cancelled(&cancel_flag) {
            return Err(CANCELLED_ERR.into());
        }
        processed += 1;
        if let Some(cb) = on_progress {
            cb(processed, &rel);
        }

        let name = rel.rsplit('/').next().unwrap_or(&rel).to_string();
        if exclude_set.is_match(&rel) || exclude_set.is_match(&name) {
            continue;
        }
        let l_item = left_map.get(&rel);
        let r_item = right_map.get(&rel);
        let is_dir = l_item.map(|i| i.meta.is_dir).unwrap_or(false)
            || r_item.map(|i| i.meta.is_dir).unwrap_or(false);
        if !is_dir && has_include && !include_set.is_match(&rel) && !include_set.is_match(&name) {
            continue;
        }
        let parent_rel = rel
            .rsplit_once('/')
            .map(|(p, _)| p.to_string())
            .unwrap_or_default();
        let depth = rel.matches('/').count();

        let (status, content_diff, mut detail) = match (l_item, r_item) {
            (Some(_), None) => (FolderDiffStatus::LeftOrphan, false, None),
            (None, Some(_)) => (FolderDiffStatus::RightOrphan, false, None),
            (Some(li), Some(ri)) => {
                if li.meta.is_dir && ri.meta.is_dir {
                    (FolderDiffStatus::Same, false, None)
                } else if li.meta.is_dir != ri.meta.is_dir {
                    (
                        FolderDiffStatus::Diff,
                        true,
                        Some("文件与目录类型不一致 / File vs Directory mismatch".into()),
                    )
                } else {
                    match options.criteria {
                        CompareCriteria::TimestampSize => {
                            let same_size = li.meta.size == ri.meta.size;
                            let time_diff = li.meta.modified_ms - ri.meta.modified_ms;
                            if same_size && time_diff.abs() <= tol_ms {
                                (FolderDiffStatus::Same, false, None)
                            } else if time_diff > tol_ms {
                                (FolderDiffStatus::LeftNewer, !same_size, None)
                            } else if time_diff < -tol_ms {
                                (FolderDiffStatus::RightNewer, !same_size, None)
                            } else {
                                (FolderDiffStatus::Diff, true, None)
                            }
                        }
                        CompareCriteria::Binary
                        | CompareCriteria::Crc32
                        | CompareCriteria::Sha256 => {
                            if li.meta.size != ri.meta.size {
                                let st = if li.meta.modified_ms > ri.meta.modified_ms + tol_ms {
                                    FolderDiffStatus::LeftNewer
                                } else if ri.meta.modified_ms > li.meta.modified_ms + tol_ms {
                                    FolderDiffStatus::RightNewer
                                } else {
                                    FolderDiffStatus::Diff
                                };
                                (st, true, None)
                            } else {
                                match (
                                    read_side_bytes(
                                        &left,
                                        left_backend.as_deref(),
                                        &mut left_reader,
                                        li,
                                    ),
                                    read_side_bytes(
                                        &right,
                                        right_backend.as_deref(),
                                        &mut right_reader,
                                        ri,
                                    ),
                                ) {
                                    (Ok(lb), Ok(rb)) => {
                                        let equal = match options.criteria {
                                            CompareCriteria::Crc32 => {
                                                crc32fast::hash(&lb) == crc32fast::hash(&rb)
                                            }
                                            CompareCriteria::Sha256 => {
                                                Sha256::digest(&lb) == Sha256::digest(&rb)
                                            }
                                            _ => lb == rb,
                                        };
                                        if equal {
                                            (FolderDiffStatus::Same, false, None)
                                        } else {
                                            (FolderDiffStatus::Diff, true, None)
                                        }
                                    }
                                    (Err(e), _) | (_, Err(e)) => {
                                        (FolderDiffStatus::Error, false, Some(e))
                                    }
                                }
                            }
                        }
                        CompareCriteria::RulesBased => {
                            match (
                                read_side_bytes(
                                    &left,
                                    left_backend.as_deref(),
                                    &mut left_reader,
                                    li,
                                ),
                                read_side_bytes(
                                    &right,
                                    right_backend.as_deref(),
                                    &mut right_reader,
                                    ri,
                                ),
                            ) {
                                (Ok(lb), Ok(rb)) => {
                                    if lb == rb {
                                        (FolderDiffStatus::Same, false, None)
                                    } else if is_probably_binary(&lb) || is_probably_binary(&rb) {
                                        (FolderDiffStatus::Diff, true, None)
                                    } else {
                                        let (lt, _, _, _) = decode_bytes(&lb, None);
                                        let (rt, _, _, _) = decode_bytes(&rb, None);
                                        let d = diff_texts(&lt, &rt, &rules_no_inline);
                                        if d.stats.changed_lines == 0
                                            && d.stats.left_only_lines == 0
                                            && d.stats.right_only_lines == 0
                                        {
                                            (FolderDiffStatus::Same, false, None)
                                        } else {
                                            (FolderDiffStatus::Diff, true, None)
                                        }
                                    }
                                }
                                (Err(e), _) | (_, Err(e)) => {
                                    (FolderDiffStatus::Error, false, Some(e))
                                }
                            }
                        }
                    }
                }
            }
            (None, None) => continue,
        };

        stats.total_items += 1;
        if !is_dir {
            if let Some(li) = l_item {
                stats.total_left_bytes += li.meta.size;
            }
            if let Some(ri) = r_item {
                stats.total_right_bytes += ri.meta.size;
            }
            if content_diff {
                stats.content_diff_files += 1;
            }
            match status {
                FolderDiffStatus::Same => stats.same_files += 1,
                FolderDiffStatus::Diff => stats.diff_files += 1,
                FolderDiffStatus::LeftNewer => stats.left_newer_files += 1,
                FolderDiffStatus::RightNewer => stats.right_newer_files += 1,
                FolderDiffStatus::LeftOrphan => stats.left_orphan_files += 1,
                FolderDiffStatus::RightOrphan => stats.right_orphan_files += 1,
                FolderDiffStatus::Renamed => stats.renamed_files += 1,
                FolderDiffStatus::Error => stats.diff_files += 1,
            }
        }

        if detail.is_none() && status == FolderDiffStatus::Diff {
            detail = Some("内容存在差异".into());
        }

        entries.push(FolderEntryNode {
            rel_path: rel,
            name,
            parent_rel,
            depth,
            is_dir,
            is_archive: false,
            status,
            left: l_item.map(|i| i.meta.clone()),
            right: r_item.map(|i| i.meta.clone()),
            detail,
            paired_rel_path: None,
            content_diff,
            diff_child_count: 0,
            metadata_diff_note: None,
            ..Default::default()
        });
    }

    // Mark parent directories containing any non-Same child as Diff and count differing descendants.
    let mut dirty_dir_counts: BTreeMap<String, usize> = BTreeMap::new();
    for node in &entries {
        if !node.is_dir && node.status != FolderDiffStatus::Same {
            let mut cur = node.parent_rel.as_str();
            while !cur.is_empty() {
                *dirty_dir_counts.entry(cur.to_string()).or_insert(0) += 1;
                cur = cur.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
            }
        }
    }
    for node in &mut entries {
        if node.is_dir {
            if let Some(&cnt) = dirty_dir_counts.get(&node.rel_path) {
                node.diff_child_count = cnt;
                if node.status == FolderDiffStatus::Same {
                    node.status = FolderDiffStatus::Diff;
                    node.content_diff = true;
                }
            }
        }
    }

    stats.elapsed_ms = started.elapsed().as_millis() as u64;
    Ok(FolderCompareResult {
        left_root: left_root_display,
        right_root: right_root_display,
        left_is_archive: false,
        right_is_archive: false,
        entries,
        stats,
    })
}

/// Recursively copies a file or entire directory subtree between any combination of Local
/// and Remote sides, enforcing size/entry caps, supporting cancellation + progress callbacks,
/// and syncing `mtime` afterward when supported by the destination backend.
pub fn copy_remote_recursive(
    src: &SideSource,
    dst: &SideSource,
    cancel_flag: Option<Arc<AtomicBool>>,
    on_progress: Option<RemoteProgressCallback<'_>>,
) -> Result<RemoteRecursiveCopyReport, String> {
    if is_cancelled(&cancel_flag) {
        return Err(CANCELLED_ERR.into());
    }
    let src_backend = match src {
        SideSource::Remote {
            profile, secret, ..
        } => Some(connect_remote(profile, secret)?),
        SideSource::Local(_) => None,
    };
    let dst_backend = match dst {
        SideSource::Remote {
            profile, secret, ..
        } => Some(connect_remote(profile, secret)?),
        SideSource::Local(_) => None,
    };

    let mut report = RemoteRecursiveCopyReport::default();

    let write_to_dst = |rel: &str, data: &[u8], mtime_ms: i64| -> Result<(), String> {
        match dst {
            SideSource::Local(dst_root) => {
                let target_path = if rel.is_empty() {
                    validate_path(dst_root).map_err(|e| e.to_string())?;
                    dst_root.clone()
                } else {
                    let safe = validate_safe_rel_path(rel)?;
                    resolve_local_confined_child(dst_root, &safe)?
                };
                if let Ok(m) = fs::symlink_metadata(&target_path) {
                    if m.file_type().is_symlink() {
                        return Err(format!("拒绝覆盖目标符号链接: {}", target_path.display()));
                    }
                }
                atomic_write_bytes(&target_path, data).map_err(|e| e.to_string())?;
                apply_local_mtime_ms(&target_path, mtime_ms);
                Ok(())
            }
            SideSource::Remote { sub_path, .. } => {
                let backend = dst_backend
                    .as_deref()
                    .ok_or_else(|| "目标远程连接未初始化".to_string())?;
                let remote_target = if rel.is_empty() {
                    normalize_remote_rel_path(sub_path)
                } else {
                    join_remote_paths(sub_path, rel)
                };
                backend.write_bytes(&remote_target, data)?;
                if mtime_ms > 0 {
                    let _ = backend.set_mtime(&remote_target, mtime_ms / 1000);
                }
                Ok(())
            }
        }
    };

    let create_dir_on_dst = |rel: &str| -> Result<(), String> {
        match dst {
            SideSource::Local(dst_root) => {
                let safe = validate_safe_rel_path(rel)?;
                let target_dir = resolve_local_confined_child(dst_root, &safe)?;
                fs::create_dir_all(&target_dir).map_err(|e| e.to_string())
            }
            SideSource::Remote { sub_path, .. } => {
                let backend = dst_backend
                    .as_deref()
                    .ok_or_else(|| "目标远程连接未初始化".to_string())?;
                let remote_dir = join_remote_paths(sub_path, rel);
                backend.create_dir(&remote_dir)
            }
        }
    };

    match src {
        SideSource::Local(src_path) => {
            validate_path(src_path).map_err(|e| e.to_string())?;
            let meta = fs::symlink_metadata(src_path)
                .map_err(|e| format!("无法访问源路径 ({}): {e}", src_path.display()))?;
            if meta.file_type().is_symlink() {
                return Err(format!("拒绝复制符号链接: {}", src_path.display()));
            }
            if meta.is_file() {
                let data = read_local_bounded(&src_path.to_string_lossy())?;
                let mtime_ms = local_mtime_secs(src_path).map_or(0, |s| s.saturating_mul(1000));
                write_to_dst("", &data, mtime_ms)?;
                report.files_copied = 1;
                report.bytes_copied = data.len() as u64;
                if let Some(cb) = on_progress {
                    cb(report.bytes_copied, &clean_display_path(src_path));
                }
                return Ok(report);
            }
            if !meta.is_dir() {
                return Err(format!("源路径不是普通文件或目录: {}", src_path.display()));
            }
            if let SideSource::Local(dst_root) = dst {
                fs::create_dir_all(dst_root).map_err(|e| e.to_string())?;
            }
            let mut visited = 0usize;
            for entry in WalkDir::new(src_path).follow_links(false).into_iter().flatten() {
                if is_cancelled(&cancel_flag) {
                    return Err(CANCELLED_ERR.into());
                }
                if entry.depth() == 0 {
                    continue;
                }
                let ft = entry.file_type();
                if ft.is_symlink() || (!ft.is_file() && !ft.is_dir()) {
                    continue;
                }
                visited += 1;
                if visited > MAX_REMOTE_ENTRIES {
                    report.errors.push(format!(
                        "递归复制条目数超过安全上限 ({MAX_REMOTE_ENTRIES})"
                    ));
                    break;
                }
                let Ok(rel_os) = entry.path().strip_prefix(src_path) else {
                    continue;
                };
                let rel = normalize_remote_rel_path(&rel_os.to_string_lossy());
                if rel.is_empty() {
                    continue;
                }
                if ft.is_dir() {
                    match create_dir_on_dst(&rel) {
                        Ok(()) => report.dirs_created += 1,
                        Err(e) => report.errors.push(format!("创建目录 {rel}: {e}")),
                    }
                } else {
                    let mtime_ms =
                        local_mtime_secs(entry.path()).map_or(0, |s| s.saturating_mul(1000));
                    match read_local_bounded(&entry.path().to_string_lossy())
                        .and_then(|bytes| {
                            let len = bytes.len() as u64;
                            write_to_dst(&rel, &bytes, mtime_ms).map(|()| len)
                        }) {
                        Ok(len) => {
                            report.files_copied += 1;
                            report.bytes_copied = report.bytes_copied.saturating_add(len);
                            if let Some(cb) = on_progress {
                                cb(report.bytes_copied, &rel);
                            }
                        }
                        Err(e) => report.errors.push(format!("复制 {rel}: {e}")),
                    }
                }
            }
        }
        SideSource::Remote { sub_path, .. } => {
            let backend = src_backend
                .as_deref()
                .ok_or_else(|| "源远程连接未初始化".to_string())?;
            match backend.list_recursive(sub_path, None) {
                Ok(entries) if !entries.is_empty() => {
                    if let SideSource::Local(dst_root) = dst {
                        fs::create_dir_all(dst_root).map_err(|e| e.to_string())?;
                    }
                    let mut reader = backend.open_reader()?;
                    let mut dirs = Vec::new();
                    let mut files = Vec::new();
                    for e in entries {
                        if e.is_dir {
                            dirs.push(e);
                        } else {
                            files.push(e);
                        }
                    }
                    for d in dirs {
                        if is_cancelled(&cancel_flag) {
                            return Err(CANCELLED_ERR.into());
                        }
                        match create_dir_on_dst(&d.rel_path) {
                            Ok(()) => report.dirs_created += 1,
                            Err(e) => report.errors.push(format!("创建目录 {}: {e}", d.rel_path)),
                        }
                    }
                    for f in files {
                        if is_cancelled(&cancel_flag) {
                            return Err(CANCELLED_ERR.into());
                        }
                        let src_full = join_remote_paths(sub_path, &f.rel_path);
                        match reader.read_bytes(&src_full).and_then(|bytes| {
                            let len = bytes.len() as u64;
                            write_to_dst(&f.rel_path, &bytes, f.modified_ms).map(|()| len)
                        }) {
                            Ok(len) => {
                                report.files_copied += 1;
                                report.bytes_copied = report.bytes_copied.saturating_add(len);
                                if let Some(cb) = on_progress {
                                    cb(report.bytes_copied, &f.rel_path);
                                }
                            }
                            Err(e) => report.errors.push(format!("复制 {}: {e}", f.rel_path)),
                        }
                    }
                }
                Ok(_) => {
                    // Empty remote directory — ensure destination directory exists.
                    if let SideSource::Local(dst_root) = dst {
                        fs::create_dir_all(dst_root).map_err(|e| e.to_string())?;
                    } else if let Some(dst_b) = dst_backend.as_deref() {
                        if let SideSource::Remote {
                            sub_path: dst_sub, ..
                        } = dst
                        {
                            let clean = normalize_remote_rel_path(dst_sub);
                            if !clean.is_empty() {
                                let _ = dst_b.create_dir(&clean);
                            }
                        }
                    }
                }
                Err(list_err) => {
                    // Single remote file fallback when `sub_path` points to a file rather than a dir.
                    let clean_sub = normalize_remote_rel_path(sub_path);
                    if clean_sub.is_empty() {
                        return Err(list_err);
                    }
                    let data = backend.read_bytes(&clean_sub)?;
                    write_to_dst("", &data, 0)?;
                    report.files_copied = 1;
                    report.bytes_copied = data.len() as u64;
                    if let Some(cb) = on_progress {
                        cb(report.bytes_copied, &clean_sub);
                    }
                }
            }
        }
    }

    Ok(report)
}

/// Plans a folder synchronization for Local <-> Remote or Remote <-> Remote comparison results.
pub fn plan_remote_folder_sync(compare: &FolderCompareResult, preset: SyncPreset) -> SyncPlan {
    plan_folder_sync(compare, preset)
}

fn prepare_remote_backup_root(raw_backup_dir: Option<&str>) -> Result<Option<PathBuf>, String> {
    let Some(raw) = raw_backup_dir.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if split_archive_virtual_path(raw).is_some() {
        return Err(format!("备份目录不能是压缩包虚拟路径: {raw}"));
    }
    let root = resolve_user_path(raw).map_err(|e| e.to_string())?;
    if is_archive_path(&root) || is_snapshot_path(&root) {
        return Err(format!("备份目录不能指向压缩包或快照文件: {}", root.display()));
    }
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    Ok(Some(root.join(stamp)))
}

fn save_backup_bytes(backup_root: &Path, safe_rel: &Path, bytes: &[u8]) -> Result<(), String> {
    fs::create_dir_all(backup_root).map_err(|e| e.to_string())?;
    let dst = resolve_local_confined_child(backup_root, safe_rel)?;
    validate_path(&dst).map_err(|e| e.to_string())?;
    atomic_write_bytes(&dst, bytes).map_err(|e| e.to_string())
}

fn read_sync_source_file<'a>(
    src_side: &SideSource,
    src_backend: Option<&'a dyn RemoteBackend>,
    src_reader: &mut Option<Box<dyn RemoteReader + 'a>>,
    safe_rel: &Path,
    rel_path: &str,
) -> Result<(Vec<u8>, Option<i64>), String> {
    match src_side {
        SideSource::Local(src_root) => {
            let src_path = resolve_local_confined_child(src_root, safe_rel)?;
            let mtime = local_mtime_secs(&src_path);
            let bytes = read_local_bounded(&src_path.to_string_lossy())?;
            Ok((bytes, mtime))
        }
        SideSource::Remote { sub_path, .. } => {
            let b = src_backend.ok_or_else(|| "源远程连接未初始化".to_string())?;
            if src_reader.is_none() {
                *src_reader = Some(b.open_reader()?);
            }
            let full_src = join_remote_paths(sub_path, rel_path);
            src_reader
                .as_mut()
                .unwrap()
                .read_bytes(&full_src)
                .map(|bytes| (bytes, None))
        }
    }
}

/// Executes a remote folder sync plan across any combination of Local <-> Remote or
/// Remote <-> Remote endpoints with optional local `backup_dir` protection, mtime sync,
/// cancellation, and progress reporting.
pub fn execute_remote_folder_sync(
    left: &SideSource,
    right: &SideSource,
    items: &[SyncActionItem],
    options: &RemoteFolderSyncOptions,
    cancel_flag: Option<Arc<AtomicBool>>,
    on_progress: Option<RemoteProgressCallback<'_>>,
) -> Result<SyncExecutionReport, String> {
    if is_cancelled(&cancel_flag) {
        return Err(CANCELLED_ERR.into());
    }
    let backup_root = prepare_remote_backup_root(options.backup_dir.as_deref())?;

    let left_backend: Option<Box<dyn RemoteBackend>> = match left {
        SideSource::Remote {
            profile, secret, ..
        } => Some(connect_remote(profile, secret)?),
        SideSource::Local(_) => None,
    };
    let right_backend: Option<Box<dyn RemoteBackend>> = match right {
        SideSource::Remote {
            profile, secret, ..
        } => Some(connect_remote(profile, secret)?),
        SideSource::Local(_) => None,
    };

    let mut left_reader: Option<Box<dyn RemoteReader + '_>> = None;
    let mut right_reader: Option<Box<dyn RemoteReader + '_>> = None;
    let mut report = SyncExecutionReport::default();

    let mut copy_items: Vec<(&SyncActionItem, PathBuf)> = Vec::new();
    let mut file_deletes: Vec<(&SyncActionItem, PathBuf)> = Vec::new();
    let mut dir_deletes: Vec<(&SyncActionItem, PathBuf)> = Vec::new();

    for item in items {
        if !item.enabled || matches!(item.action, SyncActionKind::Skip | SyncActionKind::Conflict) {
            report.skipped_items += 1;
            continue;
        }
        let safe_rel = match validate_safe_rel_path(&item.rel_path) {
            Ok(p) => p,
            Err(e) => {
                report.errors.push(format!("非法路径 {}: {e}", item.rel_path));
                continue;
            }
        };
        match item.action {
            SyncActionKind::CopyLeftToRight | SyncActionKind::CopyRightToLeft => {
                copy_items.push((item, safe_rel));
            }
            SyncActionKind::DeleteLeft | SyncActionKind::DeleteRight => {
                if item.is_dir {
                    dir_deletes.push((item, safe_rel));
                } else {
                    file_deletes.push((item, safe_rel));
                }
            }
            SyncActionKind::Conflict | SyncActionKind::Skip => {}
        }
    }

    if options.dry_run {
        for (item, _) in &copy_items {
            report.copied_files += 1;
            report.bytes_transferred = report.bytes_transferred.saturating_add(item.size);
        }
        report.deleted_items = file_deletes.len() + dir_deletes.len();
        return Ok(report);
    }

    // Helper: read existing destination file bytes (if present) into backup_dir before overwrite/delete.
    let backup_target_if_exists = |side: &SideSource,
                                   backend: Option<&dyn RemoteBackend>,
                                   rel_str: &str,
                                   safe_rel: &Path|
     -> Result<bool, String> {
        let Some(ref b_root) = backup_root else {
            return Ok(false);
        };
        match side {
            SideSource::Local(root) => {
                let target = resolve_local_confined_child(root, safe_rel)?;
                match fs::symlink_metadata(&target) {
                    Ok(m) if m.is_file() && !m.file_type().is_symlink() => {
                        let old = read_local_bounded(&target.to_string_lossy())?;
                        save_backup_bytes(b_root, safe_rel, &old)?;
                        Ok(true)
                    }
                    Ok(_) => Ok(false),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
                    Err(e) => Err(e.to_string()),
                }
            }
            SideSource::Remote { sub_path, .. } => {
                let b = backend.ok_or_else(|| "远程连接未初始化".to_string())?;
                let remote_path = join_remote_paths(sub_path, rel_str);
                match b.read_bytes(&remote_path) {
                    Ok(old) => {
                        save_backup_bytes(b_root, safe_rel, &old)?;
                        Ok(true)
                    }
                    Err(_) => {
                        // Target does not exist yet on remote side — nothing to back up.
                        Ok(false)
                    }
                }
            }
        }
    };

    // 1. Copy files
    for (item, safe_rel) in copy_items {
        if is_cancelled(&cancel_flag) {
            return Err(CANCELLED_ERR.into());
        }
        let l_to_r = item.action == SyncActionKind::CopyLeftToRight;
        let (dst_side, dst_backend) = if l_to_r {
            (right, right_backend.as_deref())
        } else {
            (left, left_backend.as_deref())
        };

        // Back up existing destination file before overwriting
        match backup_target_if_exists(dst_side, dst_backend, &item.rel_path, &safe_rel) {
            Ok(true) => report.backed_up_count += 1,
            Ok(false) => {}
            Err(e) => {
                report
                    .errors
                    .push(format!("备份覆盖前文件 {}: {e}", item.rel_path));
                continue;
            }
        }

        // Read source bytes (+ optional mtime) without unifying disjoint reader lifetimes
        let read_res = if l_to_r {
            read_sync_source_file(
                left,
                left_backend.as_deref(),
                &mut left_reader,
                &safe_rel,
                &item.rel_path,
            )
        } else {
            read_sync_source_file(
                right,
                right_backend.as_deref(),
                &mut right_reader,
                &safe_rel,
                &item.rel_path,
            )
        };

        let (data, mtime_secs) = match read_res {
            Ok(v) => v,
            Err(e) => {
                report.errors.push(format!("读取 {}: {e}", item.rel_path));
                continue;
            }
        };

        // Write destination bytes (+ optional mtime)
        let write_res: Result<(), String> = match dst_side {
            SideSource::Local(dst_root) => resolve_local_confined_child(dst_root, &safe_rel)
                .and_then(|dst_path| {
                    atomic_write_bytes(&dst_path, &data).map_err(|e| e.to_string())?;
                    if options.preserve_mtime {
                        if let Some(secs) = mtime_secs {
                            apply_local_mtime_ms(&dst_path, secs.saturating_mul(1000));
                        }
                    }
                    Ok(())
                }),
            SideSource::Remote { sub_path, .. } => {
                let b = dst_backend.ok_or_else(|| "目标远程连接未初始化".to_string())?;
                let full_dst = join_remote_paths(sub_path, &item.rel_path);
                b.write_bytes(&full_dst, &data)?;
                if options.preserve_mtime {
                    if let Some(secs) = mtime_secs {
                        let _ = b.set_mtime(&full_dst, secs);
                    }
                }
                Ok(())
            }
        };

        match write_res {
            Ok(()) => {
                report.copied_files += 1;
                report.bytes_transferred =
                    report.bytes_transferred.saturating_add(data.len() as u64);
                if let Some(cb) = on_progress {
                    cb(report.bytes_transferred, &item.rel_path);
                }
            }
            Err(e) => report.errors.push(format!("写入 {}: {e}", item.rel_path)),
        }
    }

    // 2. Delete files (with backup-before-delete when backup_dir is set)
    for (item, safe_rel) in file_deletes {
        if is_cancelled(&cancel_flag) {
            return Err(CANCELLED_ERR.into());
        }
        let (target_side, target_backend) = if item.action == SyncActionKind::DeleteLeft {
            (left, left_backend.as_deref())
        } else {
            (right, right_backend.as_deref())
        };

        match backup_target_if_exists(target_side, target_backend, &item.rel_path, &safe_rel) {
            Ok(true) => report.backed_up_count += 1,
            Ok(false) => {}
            Err(e) => {
                report
                    .errors
                    .push(format!("备份待删除文件 {}: {e}", item.rel_path));
                continue;
            }
        }

        let del_res = match target_side {
            SideSource::Local(root) => resolve_local_confined_child(root, &safe_rel)
                .and_then(|p| delete_path_with_mode(&p, options.permanent_delete).map_err(|e| e.to_string())),
            SideSource::Remote { sub_path, .. } => {
                let b = target_backend.ok_or_else(|| "远程连接未初始化".to_string())?;
                let full = join_remote_paths(sub_path, &item.rel_path);
                b.delete_path(&full, false)
            }
        };
        match del_res {
            Ok(()) => report.deleted_items += 1,
            Err(e) => report.errors.push(format!("删除 {}: {e}", item.rel_path)),
        }
    }

    // 3. Delete directories deepest-first
    dir_deletes.sort_by_key(|(item, _)| std::cmp::Reverse(item.rel_path.len()));
    for (item, safe_rel) in dir_deletes {
        if is_cancelled(&cancel_flag) {
            return Err(CANCELLED_ERR.into());
        }
        let (target_side, target_backend) = if item.action == SyncActionKind::DeleteLeft {
            (left, left_backend.as_deref())
        } else {
            (right, right_backend.as_deref())
        };
        let del_res = match target_side {
            SideSource::Local(root) => resolve_local_confined_child(root, &safe_rel).and_then(|p| {
                if !p.exists() {
                    return Ok(false);
                }
                let mut rd = fs::read_dir(&p).map_err(|e| e.to_string())?;
                if rd.next().is_some() {
                    return Ok(false);
                }
                drop(rd);
                delete_path_with_mode(&p, options.permanent_delete)
                    .map(|()| true)
                    .map_err(|e| e.to_string())
            }),
            SideSource::Remote { sub_path, .. } => {
                let b = target_backend.ok_or_else(|| "远程连接未初始化".to_string())?;
                let full = join_remote_paths(sub_path, &item.rel_path);
                b.delete_path(&full, true).map(|()| true)
            }
        };
        match del_res {
            Ok(true) => report.deleted_items += 1,
            Ok(false) => report.skipped_items += 1,
            Err(e) => report.errors.push(format!("删除目录 {}: {e}", item.rel_path)),
        }
    }

    Ok(report)
}

fn compare_tree_paths_remote(
    a_rel: &str,
    a_is_dir: bool,
    b_rel: &str,
    b_is_dir: bool,
) -> Ordering {
    let mut a_iter = a_rel.split('/').peekable();
    let mut b_iter = b_rel.split('/').peekable();
    loop {
        match (a_iter.next(), b_iter.next()) {
            (Some(ap), Some(bp)) => {
                if ap != bp {
                    let a_dir = a_iter.peek().is_some() || a_is_dir;
                    let b_dir = b_iter.peek().is_some() || b_is_dir;
                    return b_dir
                        .cmp(&a_dir)
                        .then_with(|| ap.to_ascii_lowercase().cmp(&bp.to_ascii_lowercase()))
                        .then_with(|| ap.cmp(bp));
                }
            }
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
        }
    }
}

fn scan_side_source(
    side: &SideSource,
    backend: Option<&dyn RemoteBackend>,
    options: &FolderCompareOptions,
    cancel: &Option<Arc<AtomicBool>>,
) -> Result<(String, BTreeMap<String, ScannedItem>), String> {
    match side {
        SideSource::Local(p) => Ok((clean_display_path(p), scan_local_side(p, options, cancel)?)),
        SideSource::Remote {
            profile, sub_path, ..
        } => Ok((
            build_remote_uri(&profile.id, sub_path),
            scan_remote_side(profile, backend.unwrap(), sub_path, options, cancel)?,
        )),
    }
}

/// Performs a 3-way folder comparison across any mix of Local and Remote endpoints
/// (`left`, `base`, `right`), producing a standard [`FolderMergePlan`] with automatic
/// 3-way text mergeability detection.
pub fn compare_remote_folders_three_way(
    left: SideSource,
    base: SideSource,
    right: SideSource,
    options: &FolderCompareOptions,
    cancel_flag: Option<Arc<AtomicBool>>,
) -> Result<FolderMergePlan, String> {
    if is_cancelled(&cancel_flag) {
        return Err(CANCELLED_ERR.into());
    }
    let started = Instant::now();

    let left_backend: Option<Box<dyn RemoteBackend>> = match &left {
        SideSource::Remote {
            profile, secret, ..
        } => Some(connect_remote(profile, secret)?),
        SideSource::Local(_) => None,
    };
    let base_backend: Option<Box<dyn RemoteBackend>> = match &base {
        SideSource::Remote {
            profile, secret, ..
        } => Some(connect_remote(profile, secret)?),
        SideSource::Local(_) => None,
    };
    let right_backend: Option<Box<dyn RemoteBackend>> = match &right {
        SideSource::Remote {
            profile, secret, ..
        } => Some(connect_remote(profile, secret)?),
        SideSource::Local(_) => None,
    };

    let (left_res, base_res, right_res) = std::thread::scope(|s| {
        let cancel_ref = &cancel_flag;
        let lh = s.spawn(|| scan_side_source(&left, left_backend.as_deref(), options, cancel_ref));
        let bh = s.spawn(|| scan_side_source(&base, base_backend.as_deref(), options, cancel_ref));
        let rh =
            s.spawn(|| scan_side_source(&right, right_backend.as_deref(), options, cancel_ref));
        (
            lh.join()
                .unwrap_or_else(|_| Err("左侧扫描线程异常退出".into())),
            bh.join()
                .unwrap_or_else(|_| Err("基准扫描线程异常退出".into())),
            rh.join()
                .unwrap_or_else(|_| Err("右侧扫描线程异常退出".into())),
        )
    });
    let (left_root, left_map) = left_res?;
    let (base_root, base_map) = base_res?;
    let (right_root, right_map) = right_res?;
    if is_cancelled(&cancel_flag) {
        return Err(CANCELLED_ERR.into());
    }

    let include_set = compile_glob_set(&options.include_masks);
    let exclude_set = compile_glob_set(&options.exclude_masks);
    let has_include = !options.include_masks.iter().all(|s| s.trim().is_empty());

    let mut all_keys: BTreeSet<String> = BTreeSet::new();
    for k in left_map
        .keys()
        .chain(base_map.keys())
        .chain(right_map.keys())
    {
        all_keys.insert(k.clone());
    }

    let mut left_reader: Option<Box<dyn RemoteReader + '_>> = None;
    let mut base_reader: Option<Box<dyn RemoteReader + '_>> = None;
    let mut right_reader: Option<Box<dyn RemoteReader + '_>> = None;

    let mut entries = Vec::new();
    for rel in all_keys {
        if is_cancelled(&cancel_flag) {
            return Err(CANCELLED_ERR.into());
        }
        let name = rel.rsplit('/').next().unwrap_or(&rel).to_string();
        if exclude_set.is_match(&rel) || exclude_set.is_match(&name) {
            continue;
        }
        let l_opt = left_map.get(&rel);
        let b_opt = base_map.get(&rel);
        let r_opt = right_map.get(&rel);

        let any_dir = l_opt.is_some_and(|x| x.meta.is_dir)
            || b_opt.is_some_and(|x| x.meta.is_dir)
            || r_opt.is_some_and(|x| x.meta.is_dir);
        let any_file = l_opt.is_some_and(|x| !x.meta.is_dir)
            || b_opt.is_some_and(|x| !x.meta.is_dir)
            || r_opt.is_some_and(|x| !x.meta.is_dir);
        if !any_dir && has_include && !include_set.is_match(&rel) && !include_set.is_match(&name) {
            continue;
        }

        let parent_rel = rel
            .rsplit_once('/')
            .map(|(p, _)| p.to_string())
            .unwrap_or_default();
        let depth = rel.matches('/').count();
        let left_meta = l_opt.map(|x| x.meta.clone());
        let base_meta = b_opt.map(|x| x.meta.clone());
        let right_meta = r_opt.map(|x| x.meta.clone());

        if any_dir && !any_file {
            let (status, action, detail) =
                match (l_opt.is_some(), b_opt.is_some(), r_opt.is_some()) {
                    (true, true, true) => {
                        (FolderMergeStatus::Unchanged, FolderMergeAction::TakeBase, None)
                    }
                    (true, false, false) => (
                        FolderMergeStatus::AddedLeft,
                        FolderMergeAction::TakeLeft,
                        Some("左侧新增目录".into()),
                    ),
                    (false, false, true) => (
                        FolderMergeStatus::AddedRight,
                        FolderMergeAction::TakeRight,
                        Some("右侧新增目录".into()),
                    ),
                    (true, false, true) => (
                        FolderMergeStatus::AddedBothSame,
                        FolderMergeAction::TakeLeft,
                        Some("两侧同时新增目录".into()),
                    ),
                    (false, true, true) => (
                        FolderMergeStatus::DeletedLeft,
                        FolderMergeAction::Delete,
                        Some("左侧已删除目录".into()),
                    ),
                    (true, true, false) => (
                        FolderMergeStatus::DeletedRight,
                        FolderMergeAction::Delete,
                        Some("右侧已删除目录".into()),
                    ),
                    (false, true, false) => (
                        FolderMergeStatus::DeletedBoth,
                        FolderMergeAction::Delete,
                        Some("两侧均已删除目录".into()),
                    ),
                    (false, false, false) => unreachable!(),
                };
            entries.push(FolderMergeEntry {
                rel_path: rel,
                name,
                parent_rel,
                depth,
                is_dir: true,
                status,
                action,
                left: left_meta,
                base: base_meta,
                right: right_meta,
                is_text: false,
                auto_mergeable: None,
                detail,
            });
            continue;
        }

        if any_dir && any_file {
            entries.push(FolderMergeEntry {
                rel_path: rel,
                name,
                parent_rel,
                depth,
                is_dir: false,
                status: FolderMergeStatus::Conflict,
                action: FolderMergeAction::Unresolved,
                left: left_meta,
                base: base_meta,
                right: right_meta,
                is_text: false,
                auto_mergeable: Some(false),
                detail: Some("类型冲突（文件 vs 文件夹）/ Type conflict".into()),
            });
            continue;
        }

        let lb = l_opt.and_then(|item| {
            read_side_bytes(&left, left_backend.as_deref(), &mut left_reader, item).ok()
        });
        let bb = b_opt.and_then(|item| {
            read_side_bytes(&base, base_backend.as_deref(), &mut base_reader, item).ok()
        });
        let rb = r_opt.and_then(|item| {
            read_side_bytes(&right, right_backend.as_deref(), &mut right_reader, item).ok()
        });

        let is_text_bytes = |b: Option<&Vec<u8>>| -> bool {
            b.is_some_and(|v| {
                (v.len() as u64) <= MAX_REMOTE_MERGE_TEXT_BYTES && !is_probably_binary(v)
            })
        };

        let (status, action, is_text, auto_mergeable, detail) = match (l_opt, b_opt, r_opt) {
            (Some(_), Some(_), Some(_)) => {
                let l_eq_b = lb.is_some() && lb == bb;
                let r_eq_b = rb.is_some() && rb == bb;
                if l_eq_b && r_eq_b {
                    (
                        FolderMergeStatus::Unchanged,
                        FolderMergeAction::TakeBase,
                        false,
                        None,
                        None,
                    )
                } else if !l_eq_b && r_eq_b {
                    (
                        FolderMergeStatus::ChangedLeft,
                        FolderMergeAction::TakeLeft,
                        is_text_bytes(lb.as_ref()),
                        None,
                        Some("仅左侧修改 / Changed on Left".into()),
                    )
                } else if l_eq_b && !r_eq_b {
                    (
                        FolderMergeStatus::ChangedRight,
                        FolderMergeAction::TakeRight,
                        is_text_bytes(rb.as_ref()),
                        None,
                        Some("仅右侧修改 / Changed on Right".into()),
                    )
                } else if lb.is_some() && lb == rb {
                    (
                        FolderMergeStatus::ChangedBothSame,
                        FolderMergeAction::TakeLeft,
                        is_text_bytes(lb.as_ref()),
                        None,
                        Some("两侧修改结果一致 / Identical change on both sides".into()),
                    )
                } else if let (Some(lb_v), Some(bb_v), Some(rb_v)) =
                    (lb.as_ref(), bb.as_ref(), rb.as_ref())
                {
                    if is_text_bytes(Some(lb_v))
                        && is_text_bytes(Some(bb_v))
                        && is_text_bytes(Some(rb_v))
                    {
                        let (tl, _, _, _) = decode_bytes(lb_v, None);
                        let (tb, _, _, _) = decode_bytes(bb_v, None);
                        let (tr, _, _, _) = decode_bytes(rb_v, None);
                        let merged = merge_three_way(&tl, &tb, &tr);
                        if merged.conflict_count == 0 {
                            (
                                FolderMergeStatus::Conflict,
                                FolderMergeAction::MergeText,
                                true,
                                Some(true),
                                Some("无重叠文本修改，可自动合并 / Auto-mergeable text".into()),
                            )
                        } else {
                            (
                                FolderMergeStatus::Conflict,
                                FolderMergeAction::Unresolved,
                                true,
                                Some(false),
                                Some(format!(
                                    "{} 处文本冲突 / {} text conflict(s)",
                                    merged.conflict_count, merged.conflict_count
                                )),
                            )
                        }
                    } else {
                        (
                            FolderMergeStatus::Conflict,
                            FolderMergeAction::Unresolved,
                            false,
                            Some(false),
                            Some("二进制文件双方均已修改 / Binary conflict".into()),
                        )
                    }
                } else {
                    (
                        FolderMergeStatus::Conflict,
                        FolderMergeAction::Unresolved,
                        false,
                        Some(false),
                        Some("无法读取文件以检测自动合并 / Read error during conflict check".into()),
                    )
                }
            }
            (Some(_), None, None) => (
                FolderMergeStatus::AddedLeft,
                FolderMergeAction::TakeLeft,
                is_text_bytes(lb.as_ref()),
                None,
                Some("仅左侧新增 / Added on Left".into()),
            ),
            (None, None, Some(_)) => (
                FolderMergeStatus::AddedRight,
                FolderMergeAction::TakeRight,
                is_text_bytes(rb.as_ref()),
                None,
                Some("仅右侧新增 / Added on Right".into()),
            ),
            (Some(_), None, Some(_)) => {
                if lb.is_some() && lb == rb {
                    (
                        FolderMergeStatus::AddedBothSame,
                        FolderMergeAction::TakeLeft,
                        is_text_bytes(lb.as_ref()),
                        None,
                        Some("两侧新增相同文件 / Added identically on both sides".into()),
                    )
                } else {
                    (
                        FolderMergeStatus::Conflict,
                        FolderMergeAction::Unresolved,
                        is_text_bytes(lb.as_ref()) && is_text_bytes(rb.as_ref()),
                        Some(false),
                        Some("两侧新增内容不同 / Added differently on both sides".into()),
                    )
                }
            }
            (None, Some(_), Some(_)) => {
                if rb.is_some() && rb == bb {
                    (
                        FolderMergeStatus::DeletedLeft,
                        FolderMergeAction::Delete,
                        is_text_bytes(rb.as_ref()),
                        None,
                        Some("左侧已删除（右侧未改）/ Deleted on Left".into()),
                    )
                } else {
                    (
                        FolderMergeStatus::Conflict,
                        FolderMergeAction::Unresolved,
                        is_text_bytes(rb.as_ref()),
                        Some(false),
                        Some("左侧删除但右侧已修改 / Deleted on Left, modified on Right".into()),
                    )
                }
            }
            (Some(_), Some(_), None) => {
                if lb.is_some() && lb == bb {
                    (
                        FolderMergeStatus::DeletedRight,
                        FolderMergeAction::Delete,
                        is_text_bytes(lb.as_ref()),
                        None,
                        Some("右侧已删除（左侧未改）/ Deleted on Right".into()),
                    )
                } else {
                    (
                        FolderMergeStatus::Conflict,
                        FolderMergeAction::Unresolved,
                        is_text_bytes(lb.as_ref()),
                        Some(false),
                        Some("右侧删除但左侧已修改 / Deleted on Right, modified on Left".into()),
                    )
                }
            }
            (None, Some(_), None) => (
                FolderMergeStatus::DeletedBoth,
                FolderMergeAction::Delete,
                is_text_bytes(bb.as_ref()),
                None,
                Some("两侧均已删除 / Deleted on both sides".into()),
            ),
            (None, None, None) => unreachable!(),
        };

        entries.push(FolderMergeEntry {
            rel_path: rel,
            name,
            parent_rel,
            depth,
            is_dir: false,
            status,
            action,
            left: left_meta,
            base: base_meta,
            right: right_meta,
            is_text,
            auto_mergeable,
            detail,
        });
    }

    entries.sort_by(|a, b| compare_tree_paths_remote(&a.rel_path, a.is_dir, &b.rel_path, b.is_dir));

    let mut stats = FolderMergeStats::default();
    for e in &entries {
        if e.is_dir {
            continue;
        }
        stats.total_files += 1;
        match e.status {
            FolderMergeStatus::Unchanged => stats.unchanged += 1,
            FolderMergeStatus::ChangedLeft => stats.changed_left += 1,
            FolderMergeStatus::ChangedRight => stats.changed_right += 1,
            FolderMergeStatus::ChangedBothSame => stats.changed_both_same += 1,
            FolderMergeStatus::Conflict => {
                stats.conflicts += 1;
                if e.auto_mergeable == Some(true) {
                    stats.auto_mergeable_conflicts += 1;
                }
            }
            FolderMergeStatus::AddedLeft => stats.added_left += 1,
            FolderMergeStatus::AddedRight => stats.added_right += 1,
            FolderMergeStatus::AddedBothSame => stats.added_both_same += 1,
            FolderMergeStatus::DeletedLeft => stats.deleted_left += 1,
            FolderMergeStatus::DeletedRight => stats.deleted_right += 1,
            FolderMergeStatus::DeletedBoth => stats.deleted_both += 1,
        }
    }
    stats.elapsed_ms = started.elapsed().as_millis() as u64;

    Ok(FolderMergePlan {
        left_root,
        base_root,
        right_root,
        entries,
        stats,
        permanent_delete: false,
    })
}

/// Captures a remote directory tree into a standard `.cdsnap`-compatible [`FolderSnapshot`],
/// optionally computing CRC32 and SHA-256 hashes for every remote file.
pub fn create_remote_snapshot(
    profile: &RemoteProfile,
    secret: &RemoteSecret,
    sub_path: &str,
    include_hashes: bool,
    options: &FolderCompareOptions,
    cancel_flag: Option<Arc<AtomicBool>>,
) -> Result<FolderSnapshot, String> {
    if is_cancelled(&cancel_flag) {
        return Err(CANCELLED_ERR.into());
    }
    let backend = connect_remote(profile, secret)?;
    let raw_entries = backend.list_recursive(sub_path, options.max_depth)?;
    if is_cancelled(&cancel_flag) {
        return Err(CANCELLED_ERR.into());
    }

    let include_set = compile_glob_set(&options.include_masks);
    let exclude_set = compile_glob_set(&options.exclude_masks);
    let has_include = !options.include_masks.iter().all(|s| s.trim().is_empty());

    let mut reader_slot: Option<Box<dyn RemoteReader + '_>> = None;
    let mut entries = Vec::with_capacity(raw_entries.len());

    for e in raw_entries {
        if is_cancelled(&cancel_flag) {
            return Err(CANCELLED_ERR.into());
        }
        let rel = normalize_remote_rel_path(&e.rel_path);
        if rel.is_empty() {
            continue;
        }
        let name = rel.rsplit('/').next().unwrap_or(&rel);
        if exclude_set.is_match(&rel) || exclude_set.is_match(name) {
            continue;
        }
        if !e.is_dir && has_include && !include_set.is_match(&rel) && !include_set.is_match(name) {
            continue;
        }

        let (crc32, sha256) = if include_hashes && !e.is_dir && e.size <= MAX_REMOTE_FILE_BYTES {
            if reader_slot.is_none() {
                reader_slot = Some(backend.open_reader()?);
            }
            let full_sub = join_remote_paths(sub_path, &rel);
            match reader_slot.as_mut().unwrap().read_bytes(&full_sub) {
                Ok(bytes) => (Some(crc32fast::hash(&bytes)), Some(sha256_hex(&bytes))),
                Err(_) => (None, None),
            }
        } else {
            (None, None)
        };

        entries.push(FolderSnapshotEntry {
            rel_path: rel,
            is_dir: e.is_dir,
            size: if e.is_dir { 0 } else { e.size },
            modified_ms: e.modified_ms,
            crc32,
            sha256,
        });
    }

    entries.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));

    Ok(FolderSnapshot {
        format: SNAPSHOT_FORMAT.to_string(),
        version: SNAPSHOT_VERSION,
        root_label: build_remote_uri(&profile.id, sub_path),
        created_at: chrono::Utc::now().to_rfc3339(),
        include_hashes,
        entries,
    })
}

/// Captures a remote directory tree and writes an atomic `.cdsnap` file to `out_path`.
pub fn save_remote_snapshot(
    profile: &RemoteProfile,
    secret: &RemoteSecret,
    sub_path: &str,
    out_path: &Path,
    include_hashes: bool,
    options: &FolderCompareOptions,
    cancel_flag: Option<Arc<AtomicBool>>,
) -> Result<FolderSnapshot, String> {
    validate_path(out_path).map_err(|e| e.to_string())?;
    let snapshot =
        create_remote_snapshot(profile, secret, sub_path, include_hashes, options, cancel_flag)?;
    let json = serde_json::to_vec_pretty(&snapshot)
        .map_err(|e| format!("序列化远程快照失败 / Failed to serialize remote snapshot: {e}"))?;
    atomic_write_bytes(out_path, &json).map_err(|e| e.to_string())?;
    Ok(snapshot)
}

/// Reads a remote file as a `TextFileDocument` (including Office/PDF text extraction if applicable).
pub fn read_remote_text_document(
    profile: &RemoteProfile,
    secret: &RemoteSecret,
    sub_path: &str,
    encoding_override: Option<&str>,
    pdf_password: Option<String>,
) -> Result<TextFileDocument, String> {
    let backend = connect_remote(profile, secret)?;
    let raw = backend.read_bytes(sub_path)?;
    let uri = build_remote_uri(&profile.id, sub_path);
    let file_name = sub_path
        .rsplit('/')
        .next()
        .unwrap_or(sub_path)
        .to_string();

    if cleardiff_core::document::document_format_of_name(&file_name).is_some() {
        let mut doc = TextFileDocument {
            language: "plaintext".into(),
            path: uri,
            file_name,
            content: String::new(),
            encoding: "UTF-8".into(),
            has_bom: false,
            line_ending: "LF".into(),
            byte_size: raw.len() as u64,
            line_count: 0,
            is_binary: false,
            read_only: true,
            modified_ms: None,
            source_format: String::new(),
            extraction_note: String::new(),
        };
        let doc_opts = DocumentExtractOptions {
            pdf_password,
            ..Default::default()
        };
        apply_document_extraction_with_options(&mut doc, &raw, &doc_opts)
            .map_err(|e| e.to_string())?;
        return Ok(doc);
    }

    let is_binary = is_probably_binary(&raw);
    let (content, encoding, has_bom, line_ending) = decode_bytes(&raw, encoding_override);
    let line_count = if content.is_empty() {
        0
    } else {
        content.split('\n').count()
    };
    Ok(TextFileDocument {
        language: detect_language_from_path(&file_name),
        path: uri,
        file_name,
        content,
        encoding,
        has_bom,
        line_ending: line_ending.as_str().to_string(),
        byte_size: raw.len() as u64,
        line_count,
        is_binary,
        read_only: false,
        modified_ms: None,
        source_format: String::new(),
        extraction_note: String::new(),
    })
}

/// Encodes and writes text edits back to a remote file (FTP/FTPS/SFTP/WebDAV/S3).
pub fn write_remote_text_document(
    profile: &RemoteProfile,
    secret: &RemoteSecret,
    sub_path: &str,
    content: &str,
    encoding: &str,
    has_bom: bool,
    line_ending: LineEnding,
) -> Result<(), String> {
    let bytes = encode_text(content, encoding, line_ending.as_str(), has_bom);
    let backend = connect_remote(profile, secret)?;
    backend.write_bytes(sub_path, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{Shutdown, TcpListener};
    use std::sync::Mutex;

    type MockWebDavStore = Arc<Mutex<HashMap<String, Vec<u8>>>>;

    fn spawn_stateful_mock_webdav(
        initial: Vec<(&str, Vec<u8>)>,
        max_reqs: usize,
    ) -> (RemoteProfile, MockWebDavStore) {
        let store: MockWebDavStore = Arc::new(Mutex::new(
            initial
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
        ));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let store_srv = Arc::clone(&store);

        std::thread::spawn(move || {
            for stream in listener.incoming().take(max_reqs).flatten() {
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
                let mut dest_hdr = String::new();
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" || h == "\n" {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':') {
                        if k.eq_ignore_ascii_case("Content-Length") {
                            content_len = v.trim().parse().unwrap_or(0);
                        } else if k.eq_ignore_ascii_case("Destination") {
                            dest_hdr = v.trim().to_string();
                        }
                    }
                }
                let mut body = vec![0u8; content_len];
                if content_len > 0 {
                    let _ = reader.read_exact(&mut body);
                }
                let mut sock = stream;
                match method {
                    "PROPFIND" => {
                        let req_dir = target.trim_end_matches('/');
                        let prefix = format!("{req_dir}/");
                        let guard = store_srv.lock().unwrap();
                        let mut responses = format!(
                            "<d:response><d:href>{prefix}</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop></d:propstat></d:response>"
                        );
                        let mut seen_dirs: BTreeSet<String> = BTreeSet::new();
                        for (k, v) in guard.iter() {
                            let Some(rest) = k.strip_prefix(&prefix) else {
                                continue;
                            };
                            if let Some((dir_seg, _)) = rest.split_once('/') {
                                let child_href = format!("{prefix}{dir_seg}/");
                                if seen_dirs.insert(child_href.clone()) {
                                    responses.push_str(&format!(
                                        "<d:response><d:href>{child_href}</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop></d:propstat></d:response>"
                                    ));
                                }
                            } else if !rest.is_empty() {
                                responses.push_str(&format!(
                                    "<d:response><d:href>{k}</d:href><d:propstat><d:prop><d:resourcetype/><d:getcontentlength>{}</d:getcontentlength><d:getlastmodified>Sun, 13 Dec 2026 10:00:00 GMT</d:getlastmodified></d:prop></d:propstat></d:response>",
                                    v.len()
                                ));
                            }
                        }
                        let xml = format!(
                            "<?xml version=\"1.0\" encoding=\"utf-8\"?><d:multistatus xmlns:d=\"DAV:\">{responses}</d:multistatus>"
                        );
                        let resp = format!(
                            "HTTP/1.1 207 Multi-Status\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            xml.len(),
                            xml
                        );
                        let _ = sock.write_all(resp.as_bytes());
                    }
                    "GET" => {
                        let guard = store_srv.lock().unwrap();
                        if let Some(data) = guard.get(target) {
                            let hdr = format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                data.len()
                            );
                            let _ = sock.write_all(hdr.as_bytes());
                            let _ = sock.write_all(data);
                        } else {
                            let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                        }
                    }
                    "PUT" => {
                        store_srv.lock().unwrap().insert(target.to_string(), body);
                        let _ = sock.write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    }
                    "MKCOL" => {
                        let _ = sock.write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    }
                    "MOVE" => {
                        let dst_path = dest_hdr
                            .strip_prefix("http://")
                            .and_then(|s| s.split_once('/'))
                            .map(|(_, p)| format!("/{p}"))
                            .unwrap_or(dest_hdr);
                        let mut guard = store_srv.lock().unwrap();
                        if let Some(val) = guard.remove(target) {
                            guard.insert(dst_path, val);
                            let _ = sock.write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                        } else {
                            let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                        }
                    }
                    "DELETE" => {
                        store_srv.lock().unwrap().remove(target);
                        let _ = sock.write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    }
                    _ => {
                        let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    }
                }
                let _ = sock.flush();
                let _ = sock.shutdown(Shutdown::Write);
            }
        });

        let profile = RemoteProfile {
            id: "mockdav".into(),
            name: "Mock DAV".into(),
            protocol: RemoteProtocol::Webdav,
            host: format!("http://{addr}"),
            port: addr.port(),
            base_path: "root".into(),
            use_tls: false,
            path_style: true,
            ..Default::default()
        };
        (profile, store)
    }

    #[test]
    fn remote_uri_roundtrip_and_sanitization_work() {
        let uri = build_remote_uri("prod-s3", "/releases/../v1.3\\app.conf");
        assert_eq!(uri, "remote://prod-s3/releases/v1.3/app.conf");
        assert!(is_remote_uri(&uri));
        let (id, sub) = parse_remote_uri(&uri).unwrap();
        assert_eq!(id, "prod-s3");
        assert_eq!(sub, "releases/v1.3/app.conf");
    }

    #[test]
    fn local_vs_remote_webdav_folder_compare_identifies_same_diff_and_orphans() {
        let (profile, _) = spawn_stateful_mock_webdav(
            vec![
                ("/root/same.txt", b"hello".to_vec()),
                ("/root/changed.txt", b"remote".to_vec()),
                ("/root/remote_only.txt", b"xyz".to_vec()),
            ],
            12,
        );

        let local_dir =
            std::env::temp_dir().join(format!("cleardiff-rem-cmp-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&local_dir).unwrap();
        fs::write(local_dir.join("same.txt"), b"hello").unwrap();
        fs::write(local_dir.join("changed.txt"), b"local!").unwrap();
        fs::write(local_dir.join("local_only.txt"), b"abc").unwrap();

        let progress_hits = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let hits_cb = Arc::clone(&progress_hits);
        let cb = move |n: u64, _rel: &str| {
            hits_cb.store(n, AtomicOrdering::Relaxed);
        };

        let res = compare_sides_with_remote_cancellable(
            SideSource::Local(local_dir.clone()),
            SideSource::Remote {
                profile: profile.clone(),
                secret: RemoteSecret::default(),
                sub_path: String::new(),
            },
            &FolderCompareOptions {
                criteria: CompareCriteria::Binary,
                ..Default::default()
            },
            None,
            Some(&cb),
        )
        .unwrap();

        assert_eq!(res.stats.same_files, 1);
        assert_eq!(res.stats.diff_files, 1);
        assert_eq!(res.stats.left_orphan_files, 1);
        assert_eq!(res.stats.right_orphan_files, 1);
        assert!(progress_hits.load(AtomicOrdering::Relaxed) >= 4);

        // Pre-cancelled flag must immediately abort with structured cancellation error
        let cancelled = Arc::new(AtomicBool::new(true));
        let cancel_err = compare_sides_with_remote_cancellable(
            SideSource::Local(local_dir.clone()),
            SideSource::Remote {
                profile,
                secret: RemoteSecret::default(),
                sub_path: String::new(),
            },
            &FolderCompareOptions::default(),
            Some(cancelled),
            None,
        )
        .unwrap_err();
        assert!(cancel_err.contains("[CLEARDIFF_CANCELLED]"), "{cancel_err}");

        let _ = fs::remove_dir_all(&local_dir);
    }

    #[test]
    fn remote_sync_with_backup_recursive_copy_three_way_merge_and_snapshot_work() {
        let tmp =
            std::env::temp_dir().join(format!("cleardiff-rem-life-{}", uuid::Uuid::new_v4()));
        let local_dir = tmp.join("local");
        let base_dir = tmp.join("base");
        let copy_dst = tmp.join("copied_down");
        let backup_dir = tmp.join("backups");
        let snap_path = tmp.join("remote_baseline.cdsnap");
        fs::create_dir_all(local_dir.join("sub")).unwrap();
        fs::create_dir_all(&base_dir).unwrap();

        fs::write(local_dir.join("shared.txt"), b"line1-left\nline2\nline3\n").unwrap();
        fs::write(local_dir.join("sub/new.txt"), b"uploaded-sub").unwrap();
        fs::write(base_dir.join("shared.txt"), b"line1\nline2\nline3\n").unwrap();

        let (profile, store) = spawn_stateful_mock_webdav(
            vec![
                ("/root/shared.txt", b"line1\nline2\nline3-right\n".to_vec()),
                ("/root/extra_remote.txt", b"old-remote-file".to_vec()),
            ],
            64,
        );

        let local_src = SideSource::Local(local_dir.clone());
        let base_src = SideSource::Local(base_dir.clone());
        let remote_src = SideSource::Remote {
            profile: profile.clone(),
            secret: RemoteSecret::default(),
            sub_path: String::new(),
        };

        // 1. Remote 3-way folder merge detects auto-mergeable text conflict cleanly
        let merge_plan = compare_remote_folders_three_way(
            local_src.clone(),
            base_src,
            remote_src.clone(),
            &FolderCompareOptions::default(),
            None,
        )
        .unwrap();
        let shared = merge_plan
            .entries
            .iter()
            .find(|e| e.rel_path == "shared.txt")
            .unwrap();
        assert_eq!(shared.status, FolderMergeStatus::Conflict);
        assert_eq!(shared.action, FolderMergeAction::MergeText);
        assert_eq!(shared.auto_mergeable, Some(true));

        // 2. Remote Snapshot (.cdsnap compatible) with real CRC32 & SHA-256
        let snap = save_remote_snapshot(
            &profile,
            &RemoteSecret::default(),
            "",
            &snap_path,
            true,
            &FolderCompareOptions::default(),
            None,
        )
        .unwrap();
        assert_eq!(snap.format, SNAPSHOT_FORMAT);
        assert!(snap
            .entries
            .iter()
            .any(|e| e.rel_path == "extra_remote.txt" && e.sha256.is_some() && e.crc32.is_some()));
        // Verify saved .cdsnap loads cleanly into cleardiff_fs::compare_folders
        let snap_cmp =
            cleardiff_fs::compare_folders(&snap_path, &local_dir, &FolderCompareOptions::default())
                .unwrap();
        assert!(snap_cmp.left_is_archive);

        // 3. Remote Folder Sync (Mirror L->R) with backup_dir saves overwritten & deleted remote files
        let cmp = compare_sides_with_remote(
            local_src.clone(),
            remote_src.clone(),
            &FolderCompareOptions {
                criteria: CompareCriteria::Binary,
                ..Default::default()
            },
        )
        .unwrap();
        let plan = plan_remote_folder_sync(&cmp, SyncPreset::MirrorLeftToRight);
        let sync_res = execute_remote_folder_sync(
            &local_src,
            &remote_src,
            &plan.items,
            &RemoteFolderSyncOptions {
                preset: SyncPreset::MirrorLeftToRight,
                dry_run: false,
                backup_dir: Some(backup_dir.to_string_lossy().into_owned()),
                permanent_delete: true,
                preserve_mtime: true,
            },
            None,
            None,
        )
        .unwrap();
        assert!(sync_res.errors.is_empty(), "errors: {:?}", sync_res.errors);
        assert_eq!(sync_res.copied_files, 2);
        assert_eq!(sync_res.deleted_items, 1);
        assert_eq!(sync_res.backed_up_count, 2); // shared.txt overwritten + extra_remote.txt deleted
        assert!(store.lock().unwrap().contains_key("/root/sub/new.txt"));
        assert!(!store.lock().unwrap().contains_key("/root/extra_remote.txt"));

        // 4. Recursive copy Remote -> Local preserves directory hierarchy
        let copy_res = copy_remote_recursive(
            &remote_src,
            &SideSource::Local(copy_dst.clone()),
            None,
            None,
        )
        .unwrap();
        assert!(copy_res.errors.is_empty(), "errors: {:?}", copy_res.errors);
        assert_eq!(copy_res.files_copied, 2);
        assert_eq!(
            fs::read(copy_dst.join("sub/new.txt")).unwrap(),
            b"uploaded-sub"
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn smb_and_svn_protocol_serde_roundtrip_and_connect_remote_wiring_work() {
        assert_eq!(
            serde_json::to_string(&RemoteProtocol::Smb).unwrap(),
            "\"smb\""
        );
        assert_eq!(
            serde_json::to_string(&RemoteProtocol::Svn).unwrap(),
            "\"svn\""
        );
        for alias in ["\"smb\"", "\"cifs\"", "\"smb2\"", "\"smb3\""] {
            assert_eq!(
                serde_json::from_str::<RemoteProtocol>(alias).unwrap(),
                RemoteProtocol::Smb
            );
        }
        for alias in ["\"svn\"", "\"subversion\""] {
            assert_eq!(
                serde_json::from_str::<RemoteProtocol>(alias).unwrap(),
                RemoteProtocol::Svn
            );
        }
        assert_eq!(RemoteProtocol::Smb.default_port(), 445);
        assert_eq!(RemoteProtocol::Svn.default_port(), 3690);
        assert_eq!(RemoteProtocol::Smb.label(), "SMB");
        assert_eq!(RemoteProtocol::Svn.label(), "SVN");
        assert!(!RemoteProtocol::Smb.is_cloud());
        assert!(!RemoteProtocol::Svn.is_cloud());

        let smb_profile = RemoteProfile {
            id: "lan-smb".into(),
            name: "LAN NAS".into(),
            protocol: RemoteProtocol::Smb,
            host: "smb://192.168.1.10/shared/docs".into(),
            ..Default::default()
        };
        assert!(connect_remote(&smb_profile, &RemoteSecret::default()).is_ok());

        let svn_profile = RemoteProfile {
            id: "corp-svn".into(),
            name: "Corp SVN".into(),
            protocol: RemoteProtocol::Svn,
            host: "https://svn.example.com/repos/trunk".into(),
            ..Default::default()
        };
        let svn_backend = connect_remote(&svn_profile, &RemoteSecret::default()).unwrap();
        assert!(svn_backend
            .write_bytes("file.txt", b"x")
            .unwrap_err()
            .contains("read-only"));
    }

    #[test]
    fn read_remote_file_range_helper_streams_chunks_end_to_end() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let data = b"0123456789ABCDEF";
            for stream in listener.incoming().take(2).flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                if reader.read_line(&mut first).is_err() {
                    continue;
                }
                let mut range_hdr = String::new();
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" || h == "\n" {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':') {
                        if k.eq_ignore_ascii_case("Range") {
                            range_hdr = v.trim().to_string();
                        }
                    }
                }
                let (start, end) = range_hdr
                    .strip_prefix("bytes=")
                    .and_then(|r| r.split_once('-'))
                    .and_then(|(s, e)| Some((s.parse::<usize>().ok()?, e.parse::<usize>().ok()?)))
                    .unwrap_or((0, 0));
                let clamped_end = end.min(data.len() - 1);
                let slice = &data[start..=clamped_end];
                let mut sock = stream;
                let hdr = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{clamped_end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    data.len(),
                    slice.len()
                );
                let _ = sock.write_all(hdr.as_bytes());
                let _ = sock.write_all(slice);
                let _ = sock.flush();
                let _ = sock.shutdown(Shutdown::Write);
            }
        });

        let profile = RemoteProfile {
            id: "range-root".into(),
            name: "Mock Range Root".into(),
            protocol: RemoteProtocol::Webdav,
            host: format!("http://{addr}"),
            port: addr.port(),
            base_path: "files".into(),
            use_tls: false,
            ..Default::default()
        };
        let secret = RemoteSecret::default();

        let first_chunk = read_remote_file_range(&profile, &secret, "data.bin", 0, 10).unwrap();
        assert_eq!(first_chunk.bytes, b"0123456789");
        assert_eq!(first_chunk.total_size, Some(16));
        assert!(!first_chunk.eof);

        let second_chunk = read_remote_file_range(&profile, &secret, "data.bin", 10, 10).unwrap();
        assert_eq!(second_chunk.bytes, b"ABCDEF");
        assert_eq!(second_chunk.total_size, Some(16));
        assert!(second_chunk.eof);
    }
}
