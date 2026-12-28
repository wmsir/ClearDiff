//! Unified remote storage & comparison engine for ClearDiff.
//!
//! Supports FTP, Explicit FTPS, SFTP, WebDAV, S3 / S3-compatible object storage,
//! and Cloud drives (OneDrive, Dropbox, Google Drive, Aliyun Drive, Baidu Netdisk)
//! via virtual `remote://<profile_id>/<subpath>` URIs that plug cleanly into ClearDiff's
//! native `FolderCompareResult` and `TextFileDocument` models, plus resumable
//! cross-protocol Remote-to-Remote synchronization.

pub mod cloud;
pub mod ftp;
pub mod resume;
pub mod s3;
pub mod sftp;
pub mod types;
pub mod webdav;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Instant, UNIX_EPOCH};

use cleardiff_core::{
    apply_document_extraction_with_options, clean_display_path, decode_bytes,
    detect_language_from_path, encode_text, is_probably_binary, DocumentExtractOptions,
    LineEnding, TextFileDocument,
};
use cleardiff_diff::diff_texts;
use cleardiff_fs::{
    CompareCriteria, FolderCompareOptions, FolderCompareResult, FolderCompareStats,
    FolderDiffStatus, FolderEntryNode, SideFileMeta,
};
use globset::{Glob, GlobSet, GlobSetBuilder};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

pub use cloud::{
    connect_cloud, encode_dropbox_api_arg, is_loopback_url, validate_cloud_url, AliyunDriveClient,
    BaiduNetdiskClient, DropboxClient, GoogleDriveClient, OneDriveClient,
};
pub use resume::{
    resumable_transfer_file, sync_remote_to_remote, CheckpointFileEntry, CheckpointFileStatus,
    RemoteSyncDirection, RemoteSyncOpKind, RemoteSyncPlanItem, RemoteToRemoteSyncRequest,
    RemoteToRemoteSyncResult, ResumableTransferOptions, ResumableTransferReport, SyncCheckpoint,
    TransferDirection, TransferEndpoint, CHECKPOINT_SCHEMA_VERSION, DEFAULT_CHECKPOINT_FILENAME,
    MAX_TRANSFER_RETRIES,
};
pub use types::{
    build_remote_uri, is_remote_uri, join_remote_paths, normalize_remote_rel_path,
    parse_remote_uri, RemoteBackend, RemoteConnectionConfig, RemoteEntry, RemoteProfile,
    RemoteProtocol, RemoteReader, RemoteSecret, RemoteTestResult, MAX_REMOTE_ENTRIES,
    MAX_REMOTE_FILE_BYTES, REMOTE_URI_SCHEME,
};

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

/// Compares any combination of Local/Remote/Cloud folders (alias to [`compare_sides_with_remote`]).
pub fn compare_remote_folders(
    left: SideSource,
    right: SideSource,
    options: &FolderCompareOptions,
) -> Result<FolderCompareResult, String> {
    compare_sides_with_remote(left, right, options)
}

#[allow(clippy::large_enum_variant)]
pub enum SideSource {
    Local(PathBuf),
    Remote {
        profile: RemoteProfile,
        secret: RemoteSecret,
        sub_path: String,
    },
}

struct ScannedItem {
    meta: SideFileMeta,
    rel_for_fetch: String,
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

fn scan_local_side(
    root: &Path,
    options: &FolderCompareOptions,
) -> Result<BTreeMap<String, ScannedItem>, String> {
    if !root.is_dir() {
        return Err(format!("本地目录不存在: {}", root.display()));
    }
    let mut map = BTreeMap::new();
    let mut walker = WalkDir::new(root).follow_links(options.follow_symlinks);
    if let Some(md) = options.max_depth {
        walker = walker.max_depth(md.saturating_add(1));
    }
    for entry in walker.into_iter().flatten() {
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
        let modified_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        map.insert(
            rel.clone(),
            ScannedItem {
                meta: SideFileMeta {
                    full_path: clean_display_path(entry.path()),
                    size: if meta.is_dir() { 0 } else { meta.len() },
                    modified_ms,
                    is_dir: meta.is_dir(),
                    is_archive_entry: false,
                    crc32: None,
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
) -> Result<BTreeMap<String, ScannedItem>, String> {
    let entries = backend.list_recursive(sub_path, options.max_depth)?;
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
                },
                rel_for_fetch: full_sub,
            },
        );
    }
    Ok(map)
}

fn read_local_bounded(path: &str) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let file = fs::File::open(path)
        .map_err(|e| format!("读取本地文件失败 ({path}): {e}"))?;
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
    let left_backend: Option<Box<dyn RemoteBackend>> = match &left {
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

    // Scan both sides concurrently so Remote <-> Local and Remote <-> Remote halve wall-clock time.
    let (left_res, right_res) = std::thread::scope(|s| {
        let lh = s.spawn(|| match &left {
            SideSource::Local(p) => Ok((clean_display_path(p), scan_local_side(p, options)?)),
            SideSource::Remote {
                profile, sub_path, ..
            } => Ok((
                build_remote_uri(&profile.id, sub_path),
                scan_remote_side(
                    profile,
                    left_backend.as_deref().unwrap(),
                    sub_path,
                    options,
                )?,
            )),
        });
        let rh = s.spawn(|| match &right {
            SideSource::Local(p) => Ok((clean_display_path(p), scan_local_side(p, options)?)),
            SideSource::Remote {
                profile, sub_path, ..
            } => Ok((
                build_remote_uri(&profile.id, sub_path),
                scan_remote_side(
                    profile,
                    right_backend.as_deref().unwrap(),
                    sub_path,
                    options,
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

    for rel in all_keys {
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
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{Shutdown, TcpListener};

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
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(5).flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                if reader.read_line(&mut first).is_err() {
                    continue;
                }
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
                    let mut req_body = vec![0u8; content_len];
                    let _ = reader.read_exact(&mut req_body);
                }
                let parts: Vec<&str> = first.split_whitespace().collect();
                let mut sock = stream;
                if parts.first() == Some(&"PROPFIND") {
                    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<d:multistatus xmlns:d="DAV:">
  <d:response><d:href>/root/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop></d:propstat></d:response>
  <d:response><d:href>/root/same.txt</d:href><d:propstat><d:prop><d:resourcetype/><d:getcontentlength>5</d:getcontentlength></d:prop></d:propstat></d:response>
  <d:response><d:href>/root/changed.txt</d:href><d:propstat><d:prop><d:resourcetype/><d:getcontentlength>6</d:getcontentlength></d:prop></d:propstat></d:response>
  <d:response><d:href>/root/remote_only.txt</d:href><d:propstat><d:prop><d:resourcetype/><d:getcontentlength>3</d:getcontentlength></d:prop></d:propstat></d:response>
</d:multistatus>"#;
                    let resp = format!(
                        "HTTP/1.1 207 Multi-Status\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        xml.len(),
                        xml
                    );
                    let _ = sock.write_all(resp.as_bytes());
                } else if parts.get(1) == Some(&"/root/same.txt") {
                    let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello");
                } else if parts.get(1) == Some(&"/root/changed.txt") {
                    let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nremote");
                }
                let _ = sock.flush();
                let _ = sock.shutdown(Shutdown::Write);
            }
        });

        let local_dir =
            std::env::temp_dir().join(format!("cleardiff-rem-cmp-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&local_dir).unwrap();
        fs::write(local_dir.join("same.txt"), b"hello").unwrap();
        fs::write(local_dir.join("changed.txt"), b"local!").unwrap();
        fs::write(local_dir.join("local_only.txt"), b"abc").unwrap();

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
        let res = compare_sides_with_remote(
            SideSource::Local(local_dir.clone()),
            SideSource::Remote {
                profile,
                secret: RemoteSecret::default(),
                sub_path: String::new(),
            },
            &FolderCompareOptions {
                criteria: CompareCriteria::Binary,
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(res.stats.same_files, 1);
        assert_eq!(res.stats.diff_files, 1);
        assert_eq!(res.stats.left_orphan_files, 1);
        assert_eq!(res.stats.right_orphan_files, 1);
        let _ = fs::remove_dir_all(&local_dir);
    }
}
