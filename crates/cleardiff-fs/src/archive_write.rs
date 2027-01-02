//! Atomic in-place write-back engine for ZIP family archives (`.zip`, `.jar`, `.war`, `.apk`, etc.),
//! TAR containers (`.tar`, `.tar.gz`, `.tgz`, `.tar.xz`, `.txz`), 7-Zip archives (`.7z`), and
//! standalone single-file GZIP archives (`.gz`).
//!
//! Unmodified plaintext ZIP entries are streamed verbatim with [`zip::ZipWriter::raw_copy_file`] so
//! original compression ratios, CRC32 checksums, timestamps, and Unix permissions are preserved
//! without re-compressing untouched files. Rebuilt archives are written to a unique sibling
//! temporary file, `fsync`'d, closed, and atomically renamed over the target with optional `.bak`
//! backup and automatic rollback on error.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{Datelike, Local, Timelike};
use cleardiff_core::{
    archive_kind_from_name, clean_display_path, validate_path, ArchiveKind, CoreError, CoreResult,
};
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::{Compression, GzBuilder};
use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::archive::{
    decompress_xz_bounded, encrypted_archive_err, gzip_inner_name, invalidate_zip_handle_cache,
    map_sevenz_error, map_zip_open_error, normalize_archive_rel,
    read_archive_entry_bytes_with_password, read_nested_archive_entry_bytes, BoundedArchiveReader,
    MAX_ARCHIVE_ENTRIES, MAX_ARCHIVE_ENTRY_BYTES, MAX_ARCHIVE_SCAN_BYTES, MAX_XZ_DECOMPRESS_BYTES,
};
use crate::ops::is_symlink_or_reparse;

static ZIP_WRITE_TMP_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Summary returned after an atomic ZIP archive write-back operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveWriteSummary {
    pub archive_path: String,
    pub entries_written: usize,
    pub entries_updated: usize,
    pub entries_added: usize,
    pub entries_deleted: usize,
    pub entries_preserved: usize,
    pub total_entries: usize,
    pub archive_size_bytes: u64,
}

/// A single mutation to apply inside an atomic [`apply_zip_mutations`] batch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ArchiveMutation {
    #[serde(rename_all = "camelCase")]
    WriteBytes { inner_path: String, data: Vec<u8> },
    #[serde(rename_all = "camelCase")]
    CopyFile {
        inner_path: String,
        src_path: PathBuf,
    },
    #[serde(rename_all = "camelCase")]
    Delete { inner_path: String },
    #[serde(rename_all = "camelCase")]
    CreateDir { inner_path: String },
}

/// Bulk batch operation supported by [`apply_zip_batch_ops`], including direct archive-to-archive
/// copying (`CopyFromArchive`) and single-pass renames (`Rename`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ZipBatchOp {
    #[serde(rename_all = "camelCase")]
    WriteBytes { entry_rel: String, bytes: Vec<u8> },
    #[serde(rename_all = "camelCase")]
    CopyFromLocal {
        src_path: PathBuf,
        entry_rel: String,
    },
    #[serde(rename_all = "camelCase")]
    CopyFromArchive {
        src_archive_path: PathBuf,
        src_entry_rel: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        src_password: Option<String>,
        dst_entry_rel: String,
    },
    #[serde(rename_all = "camelCase")]
    Delete { entry_rel: String },
    #[serde(rename_all = "camelCase")]
    Rename { old_rel: String, new_rel: String },
    #[serde(rename_all = "camelCase")]
    CreateDir { entry_rel: String },
}

/// Detailed report returned by [`apply_zip_batch_ops`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZipMutationReport {
    pub archive_path: String,
    pub entries_written: usize,
    pub entries_updated: usize,
    pub entries_added: usize,
    pub entries_deleted: usize,
    pub entries_renamed: usize,
    pub entries_preserved: usize,
    pub total_entries: usize,
    pub archive_size_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_path: Option<String>,
}

enum PlannedUpsert {
    Bytes {
        data: Vec<u8>,
        mtime: zip::DateTime,
    },
    File {
        src_path: PathBuf,
        expected_size: u64,
        mtime: zip::DateTime,
        unix_mode: Option<u32>,
    },
    Dir {
        mtime: zip::DateTime,
    },
}

/// Validates and normalizes an archive inner entry path, rejecting traversal (`..`),
/// absolute paths, Windows drive letters, NUL / ASCII control characters, and excessive depth.
pub fn validate_zip_inner_path(raw: &str) -> CoreResult<String> {
    if raw.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(CoreError::PermissionDenied(format!(
            "压缩包条目路径包含非法控制字符 / Archive entry path contains invalid control characters: {raw}"
        )));
    }
    normalize_archive_rel(raw).ok_or_else(|| {
        CoreError::PermissionDenied(format!(
            "非法的压缩包条目路径 / Invalid or unsafe archive entry path: {raw}"
        ))
    })
}

fn system_time_to_zip_datetime(st: SystemTime) -> zip::DateTime {
    let dt: chrono::DateTime<Local> = st.into();
    let year = dt.year().clamp(1980, 2107) as u16;
    zip::DateTime::from_date_and_time(
        year,
        dt.month() as u8,
        dt.day() as u8,
        dt.hour() as u8,
        dt.minute() as u8,
        dt.second().min(59) as u8,
    )
    .unwrap_or_default()
}

fn is_same_file_path(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => a == b,
    }
}

fn validate_zip_archive_target(archive_path: &Path) -> CoreResult<bool> {
    validate_path(archive_path)?;
    let kind = archive_path
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(archive_kind_from_name);
    if kind != Some(ArchiveKind::Zip) {
        return Err(CoreError::InvalidInput(format!(
            "仅支持对 ZIP 格式压缩包执行原地写回 / In-place archive write-back only supports ZIP containers: {}",
            clean_display_path(archive_path)
        )));
    }
    match std::fs::symlink_metadata(archive_path) {
        Ok(meta) => {
            if is_symlink_or_reparse(&meta) {
                return Err(CoreError::PermissionDenied(format!(
                    "拒绝通过符号链接覆盖压缩包 / Refusing to overwrite archive through symlink: {}",
                    clean_display_path(archive_path)
                )));
            }
            if !meta.is_file() {
                return Err(CoreError::InvalidInput(format!(
                    "目标压缩包路径不是普通文件 / Archive target is not a regular file: {}",
                    clean_display_path(archive_path)
                )));
            }
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(CoreError::Io(e)),
    }
}

fn validate_copy_source(src_path: &Path, archive_path: &Path) -> CoreResult<(u64, SystemTime, Option<u32>)> {
    validate_path(src_path)?;
    if cleardiff_core::split_archive_virtual_path(&src_path.to_string_lossy()).is_some() {
        return Err(CoreError::InvalidInput(format!(
            "源文件不能是虚拟压缩包路径 / Source path cannot be a virtual archive path: {}",
            clean_display_path(src_path)
        )));
    }
    let meta = std::fs::symlink_metadata(src_path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            CoreError::NotFound(clean_display_path(src_path))
        } else {
            CoreError::Io(e)
        }
    })?;
    if is_symlink_or_reparse(&meta) {
        return Err(CoreError::PermissionDenied(format!(
            "拒绝将符号链接写入压缩包 / Refusing to copy symlink into archive: {}",
            clean_display_path(src_path)
        )));
    }
    if !meta.is_file() {
        return Err(CoreError::InvalidInput(format!(
            "源文件必须是普通文件 / Source path must be a regular file: {}",
            clean_display_path(src_path)
        )));
    }
    if archive_path.exists() && is_same_file_path(src_path, archive_path) {
        return Err(CoreError::InvalidInput(format!(
            "无法将压缩包自身复制到其内部 / Cannot copy archive into itself: {}",
            clean_display_path(src_path)
        )));
    }
    let len = meta.len();
    if len > MAX_ARCHIVE_ENTRY_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "源文件体积超出压缩包单条目上限 ({} MB): {}",
            MAX_ARCHIVE_ENTRY_BYTES / (1024 * 1024),
            clean_display_path(src_path)
        )));
    }
    let mtime = meta.modified().unwrap_or_else(|_| SystemTime::now());
    #[cfg(unix)]
    let unix_mode = {
        use std::os::unix::fs::PermissionsExt;
        Some(meta.permissions().mode() & 0o777)
    };
    #[cfg(not(unix))]
    let unix_mode = None;
    Ok((len, mtime, unix_mode))
}

fn matches_deleted(norm: &str, deleted: &BTreeSet<String>) -> bool {
    if deleted.contains(norm) {
        return true;
    }
    for d in deleted {
        if norm.len() > d.len()
            && norm.starts_with(d.as_str())
            && norm.as_bytes()[d.len()] == b'/'
        {
            return true;
        }
    }
    false
}

fn allocate_sibling_temp(parent: &Path) -> CoreResult<(PathBuf, File)> {
    let pid = std::process::id();
    for _ in 0..64 {
        let seq = ZIP_WRITE_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".cleardiff-zip-{pid}-{seq}.tmp"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(f) => return Ok((candidate, f)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(CoreError::Io(e)),
        }
    }
    Err(CoreError::Io(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "无法为压缩包原子写回分配临时文件 / Failed to allocate unique temporary archive file",
    )))
}

fn write_planned_entry<W: Write + std::io::Seek>(
    dst_zip: &mut ZipWriter<W>,
    norm_path: &str,
    upsert: &PlannedUpsert,
    preferred_method: Option<CompressionMethod>,
    existing_unix_mode: Option<u32>,
    password: Option<&str>,
    cumulative_uncompressed: &mut u64,
) -> CoreResult<()> {
    let active_pw = password.filter(|p| !p.is_empty());
    let method = if active_pw.is_some() {
        CompressionMethod::Deflated
    } else {
        match preferred_method {
            Some(CompressionMethod::Stored) => CompressionMethod::Stored,
            _ => CompressionMethod::Deflated,
        }
    };

    match upsert {
        PlannedUpsert::Dir { mtime } => {
            let mut opts = SimpleFileOptions::default()
                .compression_method(CompressionMethod::Stored)
                .last_modified_time(*mtime);
            if let Some(mode) = existing_unix_mode {
                opts = opts.unix_permissions(mode);
            }
            let dir_name = if norm_path.ends_with('/') {
                norm_path.to_string()
            } else {
                format!("{norm_path}/")
            };
            dst_zip
                .add_directory(dir_name, opts)
                .map_err(|e| CoreError::Internal(format!("写入 ZIP 目录条目失败 ({norm_path}): {e}")))?;
            Ok(())
        }
        PlannedUpsert::Bytes { data, mtime } => {
            let len = data.len() as u64;
            if len > MAX_ARCHIVE_ENTRY_BYTES {
                return Err(CoreError::FileTooLarge(format!(
                    "压缩包条目体积超出安全上限 ({} MB): {norm_path}",
                    MAX_ARCHIVE_ENTRY_BYTES / (1024 * 1024)
                )));
            }
            let next_total = cumulative_uncompressed.saturating_add(len);
            if next_total > MAX_ARCHIVE_SCAN_BYTES {
                return Err(CoreError::FileTooLarge(format!(
                    "压缩包累计未压缩体积超出安全上限 ({} MB)",
                    MAX_ARCHIVE_SCAN_BYTES / (1024 * 1024)
                )));
            }
            *cumulative_uncompressed = next_total;

            let mut opts = SimpleFileOptions::default()
                .compression_method(method)
                .last_modified_time(*mtime)
                .large_file(len > 0xffff_fffe);
            if let Some(mode) = existing_unix_mode {
                opts = opts.unix_permissions(mode);
            }
            if let Some(pw) = active_pw {
                opts = opts.with_aes_encryption(zip::AesMode::Aes256, pw);
            }
            dst_zip
                .start_file(norm_path, opts)
                .map_err(|e| CoreError::Internal(format!("创建 ZIP 条目失败 ({norm_path}): {e}")))?;
            dst_zip.write_all(data)?;
            Ok(())
        }
        PlannedUpsert::File {
            src_path,
            expected_size,
            mtime,
            unix_mode,
        } => {
            let mut opts = SimpleFileOptions::default()
                .compression_method(method)
                .last_modified_time(*mtime)
                .large_file(*expected_size > 0xffff_fffe);
            if let Some(mode) = unix_mode.or(existing_unix_mode) {
                opts = opts.unix_permissions(mode);
            }
            if let Some(pw) = active_pw {
                opts = opts.with_aes_encryption(zip::AesMode::Aes256, pw);
            }
            dst_zip
                .start_file(norm_path, opts)
                .map_err(|e| CoreError::Internal(format!("创建 ZIP 条目失败 ({norm_path}): {e}")))?;

            let mut src_file = File::open(src_path)?;
            let mut buf = [0u8; 64 * 1024];
            let mut entry_written = 0u64;
            loop {
                let n = src_file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                entry_written = entry_written.saturating_add(n as u64);
                if entry_written > MAX_ARCHIVE_ENTRY_BYTES {
                    return Err(CoreError::FileTooLarge(format!(
                        "源文件体积超出压缩包单条目上限 ({} MB): {}",
                        MAX_ARCHIVE_ENTRY_BYTES / (1024 * 1024),
                        clean_display_path(src_path)
                    )));
                }
                let next_total = cumulative_uncompressed.saturating_add(n as u64);
                if next_total > MAX_ARCHIVE_SCAN_BYTES {
                    return Err(CoreError::FileTooLarge(format!(
                        "压缩包累计未压缩体积超出安全上限 ({} MB)",
                        MAX_ARCHIVE_SCAN_BYTES / (1024 * 1024)
                    )));
                }
                *cumulative_uncompressed = next_total;
                dst_zip.write_all(&buf[..n])?;
            }
            Ok(())
        }
    }
}

struct ZipBuildCounts {
    updated: usize,
    added: usize,
    deleted: usize,
    preserved: usize,
    total: usize,
}

fn apply_zip_mutations_inner(
    archive_path: &Path,
    ops: &[ArchiveMutation],
    require_delete_match: bool,
) -> CoreResult<ArchiveWriteSummary> {
    let exists = validate_zip_archive_target(archive_path)?;
    if ops.is_empty() {
        return Err(CoreError::InvalidInput(
            "压缩包变更操作列表不能为空 / Archive mutation list cannot be empty".into(),
        ));
    }

    let now_zip = system_time_to_zip_datetime(SystemTime::now());
    let mut deleted_paths: BTreeSet<String> = BTreeSet::new();
    let mut upserts: BTreeMap<String, PlannedUpsert> = BTreeMap::new();

    for op in ops {
        match op {
            ArchiveMutation::WriteBytes { inner_path, data } => {
                let norm = validate_zip_inner_path(inner_path)?;
                if data.len() as u64 > MAX_ARCHIVE_ENTRY_BYTES {
                    return Err(CoreError::FileTooLarge(format!(
                        "压缩包条目体积超出安全上限 ({} MB): {norm}",
                        MAX_ARCHIVE_ENTRY_BYTES / (1024 * 1024)
                    )));
                }
                deleted_paths.remove(&norm);
                upserts.insert(
                    norm,
                    PlannedUpsert::Bytes {
                        data: data.clone(),
                        mtime: now_zip,
                    },
                );
            }
            ArchiveMutation::CopyFile {
                inner_path,
                src_path,
            } => {
                let norm = validate_zip_inner_path(inner_path)?;
                let (expected_size, mtime, unix_mode) =
                    validate_copy_source(src_path, archive_path)?;
                deleted_paths.remove(&norm);
                upserts.insert(
                    norm,
                    PlannedUpsert::File {
                        src_path: src_path.clone(),
                        expected_size,
                        mtime: system_time_to_zip_datetime(mtime),
                        unix_mode,
                    },
                );
            }
            ArchiveMutation::CreateDir { inner_path } => {
                let norm = validate_zip_inner_path(inner_path)?;
                deleted_paths.remove(&norm);
                upserts.insert(norm, PlannedUpsert::Dir { mtime: now_zip });
            }
            ArchiveMutation::Delete { inner_path } => {
                let norm = validate_zip_inner_path(inner_path)?;
                let prefix = format!("{norm}/");
                upserts.retain(|k, _| k != &norm && !k.starts_with(&prefix));
                deleted_paths.insert(norm);
            }
        }
    }

    if !exists && upserts.is_empty() {
        return Err(CoreError::NotFound(clean_display_path(archive_path)));
    }

    let parent = match archive_path.parent() {
        Some(p) if !p.as_os_str().is_empty() => {
            std::fs::create_dir_all(p)?;
            p
        }
        _ => Path::new("."),
    };

    #[cfg(any(unix, windows))]
    let existing_perms = if exists {
        std::fs::metadata(archive_path).ok().map(|m| m.permissions())
    } else {
        None
    };

    let (tmp_path, tmp_file) = allocate_sibling_temp(parent)?;

    let build_result: CoreResult<ZipBuildCounts> = (|| {
        let mut dst_zip = ZipWriter::new(BufWriter::with_capacity(64 * 1024, tmp_file));
        let mut written_upserts: HashSet<String> = HashSet::new();
        let mut entries_updated = 0usize;
        let mut entries_added = 0usize;
        let mut entries_deleted = 0usize;
        let mut entries_preserved = 0usize;
        let mut total_entries = 0usize;
        let mut cumulative_uncompressed = 0u64;

        if exists {
            let src_file = File::open(archive_path)?;
            let mut src_zip = ZipArchive::new(src_file).map_err(|e| {
                CoreError::ParseError(format!(
                    "无法打开现有 ZIP 压缩包 {}: {e}",
                    clean_display_path(archive_path)
                ))
            })?;
            if src_zip.len() > MAX_ARCHIVE_ENTRIES {
                return Err(CoreError::InvalidInput(format!(
                    "ZIP 压缩包条目数 ({}) 超过安全上限 ({MAX_ARCHIVE_ENTRIES})",
                    src_zip.len()
                )));
            }

            for i in 0..src_zip.len() {
                let entry = src_zip.by_index_raw(i).map_err(|e| {
                    CoreError::ParseError(format!("读取 ZIP 条目 #{i} 失败: {e}"))
                })?;
                let Some(norm) = normalize_archive_rel(entry.name()) else {
                    // Never propagate unsafe zip-slip or malformed entries into the rebuilt archive.
                    continue;
                };

                if let Some(upsert) = upserts.get(&norm) {
                    if written_upserts.insert(norm.clone()) {
                        total_entries += 1;
                        if total_entries > MAX_ARCHIVE_ENTRIES {
                            return Err(CoreError::InvalidInput(format!(
                                "ZIP 压缩包条目数超过安全上限 ({MAX_ARCHIVE_ENTRIES})"
                            )));
                        }
                        let preferred = Some(entry.compression());
                        let old_mode = entry.unix_mode();
                        drop(entry);
                        write_planned_entry(
                            &mut dst_zip,
                            &norm,
                            upsert,
                            preferred,
                            old_mode,
                            None,
                            &mut cumulative_uncompressed,
                        )?;
                        entries_updated += 1;
                    }
                    continue;
                }

                if matches_deleted(&norm, &deleted_paths) {
                    entries_deleted += 1;
                    continue;
                }

                total_entries += 1;
                if total_entries > MAX_ARCHIVE_ENTRIES {
                    return Err(CoreError::InvalidInput(format!(
                        "ZIP 压缩包条目数超过安全上限 ({MAX_ARCHIVE_ENTRIES})"
                    )));
                }
                let entry_size = entry.size();
                let next_total = cumulative_uncompressed.saturating_add(entry_size);
                if next_total > MAX_ARCHIVE_SCAN_BYTES {
                    return Err(CoreError::FileTooLarge(format!(
                        "压缩包累计未压缩体积超出安全上限 ({} MB)",
                        MAX_ARCHIVE_SCAN_BYTES / (1024 * 1024)
                    )));
                }
                cumulative_uncompressed = next_total;

                dst_zip.raw_copy_file(entry).map_err(|e| {
                    CoreError::Internal(format!("原样复制 ZIP 条目失败 ({norm}): {e}"))
                })?;
                entries_preserved += 1;
            }
            // Explicitly close source archive handle before final rename (required on Windows).
            drop(src_zip);
        }

        if require_delete_match && entries_deleted == 0 {
            let missing = deleted_paths.iter().next().cloned().unwrap_or_default();
            return Err(CoreError::NotFound(format!(
                "{}!/{missing}",
                clean_display_path(archive_path)
            )));
        }

        for (norm, upsert) in &upserts {
            if written_upserts.contains(norm) {
                continue;
            }
            total_entries += 1;
            if total_entries > MAX_ARCHIVE_ENTRIES {
                return Err(CoreError::InvalidInput(format!(
                    "ZIP 压缩包条目数超过安全上限 ({MAX_ARCHIVE_ENTRIES})"
                )));
            }
            write_planned_entry(
                &mut dst_zip,
                norm,
                upsert,
                None,
                None,
                None,
                &mut cumulative_uncompressed,
            )?;
            entries_added += 1;
        }

        let mut buf_writer = dst_zip
            .finish()
            .map_err(|e| CoreError::Internal(format!("完成 ZIP 归档写入失败: {e}")))?;
        buf_writer.flush()?;
        let out_file = buf_writer
            .into_inner()
            .map_err(|e| CoreError::Io(e.into_error()))?;
        out_file.sync_all()?;
        drop(out_file);

        Ok(ZipBuildCounts {
            updated: entries_updated,
            added: entries_added,
            deleted: entries_deleted,
            preserved: entries_preserved,
            total: total_entries,
        })
    })();

    let counts = match build_result {
        Ok(c) => c,
        Err(err) => {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(err);
        }
    };

    // Release any thread-local cached ZIP read handle before atomic replace on Windows.
    invalidate_zip_handle_cache(archive_path);

    #[cfg(unix)]
    if let Some(perms) = existing_perms.as_ref() {
        if !perms.readonly() {
            let _ = std::fs::set_permissions(&tmp_path, perms.clone());
        }
    }

    #[cfg(windows)]
    let cleared_readonly = if let Some(ref perms) = existing_perms {
        if perms.readonly() {
            let mut writable = perms.clone();
            #[allow(clippy::permissions_set_readonly_false)]
            writable.set_readonly(false);
            std::fs::set_permissions(archive_path, writable).is_ok()
        } else {
            false
        }
    } else {
        false
    };

    if let Err(err) = std::fs::rename(&tmp_path, archive_path) {
        let _ = std::fs::remove_file(&tmp_path);
        #[cfg(windows)]
        if cleared_readonly {
            if let Some(perms) = existing_perms {
                let _ = std::fs::set_permissions(archive_path, perms);
            }
        }
        return Err(CoreError::Io(err));
    }

    let archive_size_bytes = std::fs::metadata(archive_path).map_or(0, |m| m.len());
    Ok(ArchiveWriteSummary {
        archive_path: clean_display_path(archive_path),
        entries_written: counts.updated + counts.added,
        entries_updated: counts.updated,
        entries_added: counts.added,
        entries_deleted: counts.deleted,
        entries_preserved: counts.preserved,
        total_entries: counts.total,
        archive_size_bytes,
    })
}

/// Atomically updates an existing entry or inserts a new entry inside a ZIP archive while
/// streaming all unmodified entries verbatim via `raw_copy_file`.
pub fn write_zip_entry(
    archive_path: &Path,
    inner_path: &str,
    data: &[u8],
) -> CoreResult<ArchiveWriteSummary> {
    apply_zip_mutations_inner(
        archive_path,
        &[ArchiveMutation::WriteBytes {
            inner_path: inner_path.to_string(),
            data: data.to_vec(),
        }],
        false,
    )
}

/// Atomically removes an entry (or directory prefix) from a ZIP archive while preserving
/// all remaining entries verbatim via `raw_copy_file`.
pub fn delete_zip_entry(archive_path: &Path, inner_path: &str) -> CoreResult<ArchiveWriteSummary> {
    apply_zip_mutations_inner(
        archive_path,
        &[ArchiveMutation::Delete {
            inner_path: inner_path.to_string(),
        }],
        true,
    )
}

/// Atomically streams a local regular file into a ZIP archive at `inner_path`.
pub fn copy_file_into_zip(
    src_path: &Path,
    archive_path: &Path,
    inner_path: &str,
) -> CoreResult<ArchiveWriteSummary> {
    apply_zip_mutations_inner(
        archive_path,
        &[ArchiveMutation::CopyFile {
            inner_path: inner_path.to_string(),
            src_path: src_path.to_path_buf(),
        }],
        false,
    )
}

/// Atomically applies a batch of writes, file copies, directory creations, and deletions
/// to a ZIP archive in a single rebuild pass with rollback on any error.
pub fn apply_zip_mutations(
    archive_path: &Path,
    ops: &[ArchiveMutation],
) -> CoreResult<ArchiveWriteSummary> {
    apply_zip_mutations_inner(archive_path, ops, false)
}

/// Atomically renames a file entry or directory subtree inside a ZIP archive while preserving
/// original compression methods, CRC32 checksums, timestamps, and all untouched entries verbatim.
pub fn rename_zip_entry(
    archive_path: &Path,
    old_inner: &str,
    new_inner: &str,
) -> CoreResult<ArchiveWriteSummary> {
    let exists = validate_zip_archive_target(archive_path)?;
    if !exists {
        return Err(CoreError::NotFound(clean_display_path(archive_path)));
    }
    let old_norm = validate_zip_inner_path(old_inner)?;
    let new_norm = validate_zip_inner_path(new_inner)?;

    let old_prefix = format!("{old_norm}/");
    if new_norm.starts_with(&old_prefix) {
        return Err(CoreError::InvalidInput(format!(
            "不能将压缩包目录重命名到自身子目录内 / Cannot rename archive folder into itself: {old_norm} -> {new_norm}"
        )));
    }

    // Pre-scan central directory to verify source presence and reject destination collisions.
    let existing_norms: Vec<String> = {
        let src_file = File::open(archive_path)?;
        let src_zip = ZipArchive::new(src_file).map_err(|e| {
            CoreError::ParseError(format!(
                "无法打开现有 ZIP 压缩包 {}: {e}",
                clean_display_path(archive_path)
            ))
        })?;
        if src_zip.len() > MAX_ARCHIVE_ENTRIES {
            return Err(CoreError::InvalidInput(format!(
                "ZIP 压缩包条目数 ({}) 超过安全上限 ({MAX_ARCHIVE_ENTRIES})",
                src_zip.len()
            )));
        }
        let mut names = Vec::with_capacity(src_zip.len());
        for i in 0..src_zip.len() {
            if let Some(raw) = src_zip.name_for_index(i) {
                if let Some(norm) = normalize_archive_rel(raw) {
                    names.push(norm);
                }
            }
        }
        names
    };

    let mut matched_any = false;
    let mut non_matching: HashSet<String> = HashSet::new();
    let mut renamed_targets: Vec<String> = Vec::new();
    for norm in &existing_norms {
        if norm == &old_norm {
            matched_any = true;
            renamed_targets.push(new_norm.clone());
        } else if let Some(rest) = norm.strip_prefix(&old_prefix) {
            matched_any = true;
            renamed_targets.push(format!("{new_norm}/{rest}"));
        } else {
            non_matching.insert(norm.clone());
        }
    }

    if !matched_any {
        return Err(CoreError::NotFound(format!(
            "{}!/{old_norm}",
            clean_display_path(archive_path)
        )));
    }

    if old_norm == new_norm {
        let archive_size_bytes = std::fs::metadata(archive_path).map_or(0, |m| m.len());
        return Ok(ArchiveWriteSummary {
            archive_path: clean_display_path(archive_path),
            entries_written: 0,
            entries_updated: 0,
            entries_added: 0,
            entries_deleted: 0,
            entries_preserved: existing_norms.len(),
            total_entries: existing_norms.len(),
            archive_size_bytes,
        });
    }

    for target in &renamed_targets {
        if non_matching.contains(target) {
            return Err(CoreError::InvalidInput(format!(
                "压缩包目标路径已存在 / Target archive entry already exists: {target}"
            )));
        }
    }

    let parent = match archive_path.parent() {
        Some(p) if !p.as_os_str().is_empty() => {
            std::fs::create_dir_all(p)?;
            p
        }
        _ => Path::new("."),
    };

    #[cfg(any(unix, windows))]
    let existing_perms = std::fs::metadata(archive_path).ok().map(|m| m.permissions());

    let (tmp_path, tmp_file) = allocate_sibling_temp(parent)?;

    let build_result: CoreResult<ZipBuildCounts> = (|| {
        let mut dst_zip = ZipWriter::new(BufWriter::with_capacity(64 * 1024, tmp_file));
        let src_file = File::open(archive_path)?;
        let mut src_zip = ZipArchive::new(src_file).map_err(|e| {
            CoreError::ParseError(format!(
                "无法打开现有 ZIP 压缩包 {}: {e}",
                clean_display_path(archive_path)
            ))
        })?;

        let mut entries_renamed = 0usize;
        let mut entries_preserved = 0usize;
        let mut total_entries = 0usize;
        let mut cumulative_uncompressed = 0u64;

        for i in 0..src_zip.len() {
            let entry = src_zip
                .by_index_raw(i)
                .map_err(|e| CoreError::ParseError(format!("读取 ZIP 条目 #{i} 失败: {e}")))?;
            let Some(norm) = normalize_archive_rel(entry.name()) else {
                continue;
            };

            total_entries += 1;
            if total_entries > MAX_ARCHIVE_ENTRIES {
                return Err(CoreError::InvalidInput(format!(
                    "ZIP 压缩包条目数超过安全上限 ({MAX_ARCHIVE_ENTRIES})"
                )));
            }
            let next_total = cumulative_uncompressed.saturating_add(entry.size());
            if next_total > MAX_ARCHIVE_SCAN_BYTES {
                return Err(CoreError::FileTooLarge(format!(
                    "压缩包累计未压缩体积超出安全上限 ({} MB)",
                    MAX_ARCHIVE_SCAN_BYTES / (1024 * 1024)
                )));
            }
            cumulative_uncompressed = next_total;

            let renamed_rel = if norm == old_norm {
                Some(new_norm.clone())
            } else {
                norm.strip_prefix(&old_prefix)
                    .map(|rest| format!("{new_norm}/{rest}"))
            };

            if let Some(target_rel) = renamed_rel {
                let target_name = if entry.is_dir() {
                    format!("{target_rel}/")
                } else {
                    target_rel
                };
                dst_zip.raw_copy_file_rename(entry, target_name).map_err(|e| {
                    CoreError::Internal(format!("重命名 ZIP 条目失败 ({norm}): {e}"))
                })?;
                entries_renamed += 1;
            } else {
                dst_zip.raw_copy_file(entry).map_err(|e| {
                    CoreError::Internal(format!("原样复制 ZIP 条目失败 ({norm}): {e}"))
                })?;
                entries_preserved += 1;
            }
        }
        drop(src_zip);

        let mut buf_writer = dst_zip
            .finish()
            .map_err(|e| CoreError::Internal(format!("完成 ZIP 归档写入失败: {e}")))?;
        buf_writer.flush()?;
        let out_file = buf_writer
            .into_inner()
            .map_err(|e| CoreError::Io(e.into_error()))?;
        out_file.sync_all()?;
        drop(out_file);

        Ok(ZipBuildCounts {
            updated: entries_renamed,
            added: 0,
            deleted: 0,
            preserved: entries_preserved,
            total: total_entries,
        })
    })();

    let counts = match build_result {
        Ok(c) => c,
        Err(err) => {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(err);
        }
    };

    invalidate_zip_handle_cache(archive_path);

    #[cfg(unix)]
    if let Some(perms) = existing_perms.as_ref() {
        if !perms.readonly() {
            let _ = std::fs::set_permissions(&tmp_path, perms.clone());
        }
    }

    #[cfg(windows)]
    let cleared_readonly = if let Some(ref perms) = existing_perms {
        if perms.readonly() {
            let mut writable = perms.clone();
            #[allow(clippy::permissions_set_readonly_false)]
            writable.set_readonly(false);
            std::fs::set_permissions(archive_path, writable).is_ok()
        } else {
            false
        }
    } else {
        false
    };

    if let Err(err) = std::fs::rename(&tmp_path, archive_path) {
        let _ = std::fs::remove_file(&tmp_path);
        #[cfg(windows)]
        if cleared_readonly {
            if let Some(perms) = existing_perms {
                let _ = std::fs::set_permissions(archive_path, perms);
            }
        }
        return Err(CoreError::Io(err));
    }

    let archive_size_bytes = std::fs::metadata(archive_path).map_or(0, |m| m.len());
    Ok(ArchiveWriteSummary {
        archive_path: clean_display_path(archive_path),
        entries_written: counts.updated,
        entries_updated: counts.updated,
        entries_added: 0,
        entries_deleted: 0,
        entries_preserved: counts.preserved,
        total_entries: counts.total,
        archive_size_bytes,
    })
}

enum LogicalZipEntry {
    ExistingRaw {
        src_index: usize,
        orig_norm: String,
        is_dir: bool,
        is_encrypted: bool,
        size: u64,
        preferred_method: CompressionMethod,
        unix_mode: Option<u32>,
        last_modified: zip::DateTime,
    },
    Upsert {
        payload: PlannedUpsert,
        preferred_method: Option<CompressionMethod>,
        existing_unix_mode: Option<u32>,
        origin_src_index: Option<usize>,
    },
}

impl LogicalZipEntry {
    fn origin_index(&self) -> Option<usize> {
        match self {
            Self::ExistingRaw { src_index, .. } => Some(*src_index),
            Self::Upsert {
                origin_src_index, ..
            } => *origin_src_index,
        }
    }

    fn metadata_hints(&self) -> (Option<CompressionMethod>, Option<u32>, Option<usize>) {
        match self {
            Self::ExistingRaw {
                src_index,
                preferred_method,
                unix_mode,
                ..
            } => (Some(*preferred_method), *unix_mode, Some(*src_index)),
            Self::Upsert {
                preferred_method,
                existing_unix_mode,
                origin_src_index,
                ..
            } => (*preferred_method, *existing_unix_mode, *origin_src_index),
        }
    }
}

struct ZipBatchBuildCounts {
    updated: usize,
    added: usize,
    deleted: usize,
    renamed: usize,
    preserved: usize,
    total: usize,
}

fn read_batch_source_archive_bytes(
    src_archive_path: &Path,
    src_entry_rel: &str,
    src_password: Option<&str>,
) -> CoreResult<Vec<u8>> {
    let src_norm = validate_zip_inner_path(src_entry_rel)?;
    let raw_arch = src_archive_path.to_string_lossy();
    if cleardiff_core::split_nested_archive_virtual_path(&raw_arch).is_some() {
        let trimmed = raw_arch.trim_end_matches("!/");
        let vpath = format!("{trimmed}!/{src_norm}");
        read_nested_archive_entry_bytes(&vpath, src_password)
    } else {
        read_archive_entry_bytes_with_password(src_archive_path, &src_norm, src_password)
    }
}

fn commit_temp_archive_atomically(
    tmp_path: &Path,
    target_archive: &Path,
    exists: bool,
    create_bak: bool,
    existing_perms: Option<std::fs::Permissions>,
) -> CoreResult<Option<String>> {
    invalidate_zip_handle_cache(target_archive);

    let backup_path = if create_bak && exists {
        match cleardiff_core::create_bak_backup_if_enabled(target_archive, true) {
            Ok(opt) => opt.map(|p| clean_display_path(&p)),
            Err(err) => {
                let _ = std::fs::remove_file(tmp_path);
                return Err(err);
            }
        }
    } else {
        None
    };

    #[cfg(unix)]
    if let Some(perms) = existing_perms.as_ref() {
        if !perms.readonly() {
            let _ = std::fs::set_permissions(tmp_path, perms.clone());
        }
    }

    #[cfg(windows)]
    let cleared_readonly = if let Some(ref perms) = existing_perms {
        if perms.readonly() {
            let mut writable = perms.clone();
            #[allow(clippy::permissions_set_readonly_false)]
            writable.set_readonly(false);
            std::fs::set_permissions(target_archive, writable).is_ok()
        } else {
            false
        }
    } else {
        false
    };

    if let Err(err) = std::fs::rename(tmp_path, target_archive) {
        let _ = std::fs::remove_file(tmp_path);
        #[cfg(windows)]
        if cleared_readonly {
            if let Some(perms) = existing_perms {
                let _ = std::fs::set_permissions(target_archive, perms);
            }
        }
        return Err(CoreError::Io(err));
    }

    Ok(backup_path)
}

fn read_bounded_reader<R: Read>(
    mut reader: R,
    max_entry_bytes: u64,
    cumulative: &mut u64,
    label: &str,
) -> CoreResult<Vec<u8>> {
    let remaining_total = MAX_ARCHIVE_SCAN_BYTES.saturating_sub(*cumulative);
    let cap = max_entry_bytes.min(remaining_total);
    let mut out = Vec::new();
    let mut limited = Read::by_ref(&mut reader).take(cap.saturating_add(1));
    limited.read_to_end(&mut out)?;
    if out.len() as u64 > max_entry_bytes {
        return Err(CoreError::FileTooLarge(format!(
            "压缩包条目体积超出安全上限 ({} MB): {label}",
            max_entry_bytes / (1024 * 1024)
        )));
    }
    let next_total = cumulative.saturating_add(out.len() as u64);
    if next_total > MAX_ARCHIVE_SCAN_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "压缩包累计未压缩体积超出安全上限 ({} MB)",
            MAX_ARCHIVE_SCAN_BYTES / (1024 * 1024)
        )));
    }
    *cumulative = next_total;
    Ok(out)
}

/// Applies an arbitrary batch of writes, local file copies, archive-to-archive copies
/// (ZIP/TAR/7z/RAR -> ZIP), deletions, directory creations, and renames in ONE SINGLE
/// O(N) atomic ZIP rebuild pass.
///
/// Delegates to [`apply_zip_batch_ops_with_password`] with `password = None`.
pub fn apply_zip_batch_ops(
    target_archive: &Path,
    ops: &[ZipBatchOp],
    create_bak: bool,
) -> CoreResult<ZipMutationReport> {
    apply_zip_batch_ops_with_password(target_archive, ops, None, create_bak)
}

/// Password-aware atomic batch write-back for ZIP containers (`.zip`, `.jar`, `.war`, `.apk`, etc.).
///
/// - When `password` is `Some(pw)` and non-empty, newly written/copied entries are encrypted with
///   AES-256 (`zip::AesMode::Aes256`) + Deflate, and existing entries are cleanly preserved
///   (decrypting & re-encrypting existing encrypted or plaintext file entries so the rebuilt
///   archive remains uniformly encrypted and intact).
/// - When `password` is `None` or empty, untouched plaintext entries are streamed verbatim via
///   `raw_copy_file` / `raw_copy_file_rename` without re-compressing.
pub fn apply_zip_batch_ops_with_password(
    target_archive: &Path,
    ops: &[ZipBatchOp],
    password: Option<&str>,
    create_bak: bool,
) -> CoreResult<ZipMutationReport> {
    let exists = validate_zip_archive_target(target_archive)?;
    if ops.is_empty() {
        return Err(CoreError::InvalidInput(
            "压缩包批量变更操作列表不能为空 / ZIP batch mutation list cannot be empty".into(),
        ));
    }

    let active_pw = password.filter(|p| !p.is_empty());
    let now_zip = system_time_to_zip_datetime(SystemTime::now());
    let mut logical_entries: BTreeMap<String, LogicalZipEntry> = BTreeMap::new();
    let mut original_valid_count = 0usize;

    if exists {
        let src_file = File::open(target_archive)?;
        let mut src_zip = ZipArchive::new(src_file).map_err(|e| {
            CoreError::ParseError(format!(
                "无法打开现有 ZIP 压缩包 {}: {e}",
                clean_display_path(target_archive)
            ))
        })?;
        if src_zip.len() > MAX_ARCHIVE_ENTRIES {
            return Err(CoreError::InvalidInput(format!(
                "ZIP 压缩包条目数 ({}) 超过安全上限 ({MAX_ARCHIVE_ENTRIES})",
                src_zip.len()
            )));
        }
        for i in 0..src_zip.len() {
            let entry = src_zip
                .by_index_raw(i)
                .map_err(|e| CoreError::ParseError(format!("读取 ZIP 条目 #{i} 失败: {e}")))?;
            let Some(norm) = normalize_archive_rel(entry.name()) else {
                continue;
            };
            let is_dir = entry.is_dir();
            let is_encrypted = entry.encrypted();
            let size = entry.size();
            let preferred_method = entry.compression();
            let unix_mode = entry.unix_mode();
            let last_modified = entry.last_modified().unwrap_or(now_zip);
            if logical_entries
                .insert(
                    norm.clone(),
                    LogicalZipEntry::ExistingRaw {
                        src_index: i,
                        orig_norm: norm,
                        is_dir,
                        is_encrypted,
                        size,
                        preferred_method,
                        unix_mode,
                        last_modified,
                    },
                )
                .is_none()
            {
                original_valid_count += 1;
            }
        }
    }

    let mut staged_mem_bytes = 0u64;
    for op in ops {
        match op {
            ZipBatchOp::WriteBytes { entry_rel, bytes } => {
                let norm = validate_zip_inner_path(entry_rel)?;
                let len = bytes.len() as u64;
                if len > MAX_ARCHIVE_ENTRY_BYTES {
                    return Err(CoreError::FileTooLarge(format!(
                        "压缩包条目体积超出安全上限 ({} MB): {norm}",
                        MAX_ARCHIVE_ENTRY_BYTES / (1024 * 1024)
                    )));
                }
                staged_mem_bytes = staged_mem_bytes.saturating_add(len);
                if staged_mem_bytes > MAX_ARCHIVE_SCAN_BYTES {
                    return Err(CoreError::FileTooLarge(format!(
                        "批量写入累计内存字节数超出安全上限 ({} MB)",
                        MAX_ARCHIVE_SCAN_BYTES / (1024 * 1024)
                    )));
                }
                let (preferred_method, existing_unix_mode, origin_src_index) = logical_entries
                    .get(&norm)
                    .map(LogicalZipEntry::metadata_hints)
                    .unwrap_or((None, None, None));
                logical_entries.insert(
                    norm,
                    LogicalZipEntry::Upsert {
                        payload: PlannedUpsert::Bytes {
                            data: bytes.clone(),
                            mtime: now_zip,
                        },
                        preferred_method,
                        existing_unix_mode,
                        origin_src_index,
                    },
                );
            }
            ZipBatchOp::CopyFromLocal {
                src_path,
                entry_rel,
            } => {
                let norm = validate_zip_inner_path(entry_rel)?;
                let (expected_size, mtime, unix_mode) =
                    validate_copy_source(src_path, target_archive)?;
                let (preferred_method, existing_unix_mode, origin_src_index) = logical_entries
                    .get(&norm)
                    .map(LogicalZipEntry::metadata_hints)
                    .unwrap_or((None, None, None));
                logical_entries.insert(
                    norm,
                    LogicalZipEntry::Upsert {
                        payload: PlannedUpsert::File {
                            src_path: src_path.clone(),
                            expected_size,
                            mtime: system_time_to_zip_datetime(mtime),
                            unix_mode,
                        },
                        preferred_method,
                        existing_unix_mode,
                        origin_src_index,
                    },
                );
            }
            ZipBatchOp::CopyFromArchive {
                src_archive_path,
                src_entry_rel,
                src_password,
                dst_entry_rel,
            } => {
                let dst_norm = validate_zip_inner_path(dst_entry_rel)?;
                let bytes = read_batch_source_archive_bytes(
                    src_archive_path,
                    src_entry_rel,
                    src_password.as_deref(),
                )?;
                let len = bytes.len() as u64;
                if len > MAX_ARCHIVE_ENTRY_BYTES {
                    return Err(CoreError::FileTooLarge(format!(
                        "跨压缩包复制条目超出单条目安全上限 ({} MB): {dst_norm}",
                        MAX_ARCHIVE_ENTRY_BYTES / (1024 * 1024)
                    )));
                }
                staged_mem_bytes = staged_mem_bytes.saturating_add(len);
                if staged_mem_bytes > MAX_ARCHIVE_SCAN_BYTES {
                    return Err(CoreError::FileTooLarge(format!(
                        "批量写入累计内存字节数超出安全上限 ({} MB)",
                        MAX_ARCHIVE_SCAN_BYTES / (1024 * 1024)
                    )));
                }
                let (preferred_method, existing_unix_mode, origin_src_index) = logical_entries
                    .get(&dst_norm)
                    .map(LogicalZipEntry::metadata_hints)
                    .unwrap_or((None, None, None));
                logical_entries.insert(
                    dst_norm,
                    LogicalZipEntry::Upsert {
                        payload: PlannedUpsert::Bytes {
                            data: bytes,
                            mtime: now_zip,
                        },
                        preferred_method,
                        existing_unix_mode,
                        origin_src_index,
                    },
                );
            }
            ZipBatchOp::CreateDir { entry_rel } => {
                let norm = validate_zip_inner_path(entry_rel)?;
                let (preferred_method, existing_unix_mode, origin_src_index) = logical_entries
                    .get(&norm)
                    .map(LogicalZipEntry::metadata_hints)
                    .unwrap_or((None, None, None));
                logical_entries.insert(
                    norm,
                    LogicalZipEntry::Upsert {
                        payload: PlannedUpsert::Dir { mtime: now_zip },
                        preferred_method,
                        existing_unix_mode,
                        origin_src_index,
                    },
                );
            }
            ZipBatchOp::Delete { entry_rel } => {
                let norm = validate_zip_inner_path(entry_rel)?;
                let prefix = format!("{norm}/");
                logical_entries.retain(|k, _| k != &norm && !k.starts_with(&prefix));
            }
            ZipBatchOp::Rename { old_rel, new_rel } => {
                let old_norm = validate_zip_inner_path(old_rel)?;
                let new_norm = validate_zip_inner_path(new_rel)?;
                let old_prefix = format!("{old_norm}/");
                if new_norm.starts_with(&old_prefix) {
                    return Err(CoreError::InvalidInput(format!(
                        "不能将压缩包目录重命名到自身子目录内 / Cannot rename archive folder into itself: {old_norm} -> {new_norm}"
                    )));
                }
                let matching_keys: Vec<(String, String)> = logical_entries
                    .keys()
                    .filter_map(|k| {
                        if k == &old_norm {
                            Some((k.clone(), new_norm.clone()))
                        } else {
                            k.strip_prefix(&old_prefix)
                                .map(|rest| (k.clone(), format!("{new_norm}/{rest}")))
                        }
                    })
                    .collect();
                if matching_keys.is_empty() {
                    return Err(CoreError::NotFound(format!(
                        "{}!/{old_norm}",
                        clean_display_path(target_archive)
                    )));
                }
                if old_norm == new_norm {
                    continue;
                }
                let moving_from: HashSet<&str> =
                    matching_keys.iter().map(|(old_k, _)| old_k.as_str()).collect();
                for (_, dst_k) in &matching_keys {
                    if logical_entries.contains_key(dst_k) && !moving_from.contains(dst_k.as_str()) {
                        return Err(CoreError::InvalidInput(format!(
                            "压缩包目标路径已存在 / Target archive entry already exists: {dst_k}"
                        )));
                    }
                }
                let mut moved: Vec<(String, LogicalZipEntry)> =
                    Vec::with_capacity(matching_keys.len());
                for (old_k, new_k) in matching_keys {
                    if let Some(val) = logical_entries.remove(&old_k) {
                        moved.push((new_k, val));
                    }
                }
                for (new_k, val) in moved {
                    logical_entries.insert(new_k, val);
                }
            }
        }
    }

    if !exists && logical_entries.is_empty() {
        return Err(CoreError::NotFound(clean_display_path(target_archive)));
    }
    if logical_entries.len() > MAX_ARCHIVE_ENTRIES {
        return Err(CoreError::InvalidInput(format!(
            "ZIP 压缩包条目数 ({}) 超过安全上限 ({MAX_ARCHIVE_ENTRIES})",
            logical_entries.len()
        )));
    }

    let parent = match target_archive.parent() {
        Some(p) if !p.as_os_str().is_empty() => {
            std::fs::create_dir_all(p)?;
            p
        }
        _ => Path::new("."),
    };

    #[cfg(any(unix, windows))]
    let existing_perms = if exists {
        std::fs::metadata(target_archive)
            .ok()
            .map(|m| m.permissions())
    } else {
        None
    };

    let (tmp_path, tmp_file) = allocate_sibling_temp(parent)?;

    let build_result: CoreResult<ZipBatchBuildCounts> = (|| {
        let mut dst_zip = ZipWriter::new(BufWriter::with_capacity(64 * 1024, tmp_file));
        let mut src_zip_opt = if exists {
            let src_file = File::open(target_archive)?;
            Some(ZipArchive::new(src_file).map_err(|e| {
                CoreError::ParseError(format!(
                    "无法打开现有 ZIP 压缩包 {}: {e}",
                    clean_display_path(target_archive)
                ))
            })?)
        } else {
            None
        };

        let mut surviving_origins: HashSet<usize> = HashSet::new();
        let mut entries_updated = 0usize;
        let mut entries_added = 0usize;
        let mut entries_renamed = 0usize;
        let mut entries_preserved = 0usize;
        let mut total_entries = 0usize;
        let mut cumulative_uncompressed = 0u64;

        for (target_key, logical) in &logical_entries {
            if let Some(orig_idx) = logical.origin_index() {
                surviving_origins.insert(orig_idx);
            }
            total_entries += 1;
            if total_entries > MAX_ARCHIVE_ENTRIES {
                return Err(CoreError::InvalidInput(format!(
                    "ZIP 压缩包条目数超过安全上限 ({MAX_ARCHIVE_ENTRIES})"
                )));
            }

            match logical {
                LogicalZipEntry::ExistingRaw {
                    src_index,
                    orig_norm,
                    is_dir,
                    is_encrypted,
                    size,
                    unix_mode,
                    last_modified,
                    ..
                } => {
                    let src_zip = src_zip_opt.as_mut().ok_or_else(|| {
                        CoreError::Internal("missing source archive during batch rebuild".into())
                    })?;

                    if *is_dir || (!*is_encrypted && active_pw.is_none()) {
                        let next_total = cumulative_uncompressed.saturating_add(*size);
                        if next_total > MAX_ARCHIVE_SCAN_BYTES {
                            return Err(CoreError::FileTooLarge(format!(
                                "压缩包累计未压缩体积超出安全上限 ({} MB)",
                                MAX_ARCHIVE_SCAN_BYTES / (1024 * 1024)
                            )));
                        }
                        cumulative_uncompressed = next_total;

                        let entry = src_zip.by_index_raw(*src_index).map_err(|e| {
                            CoreError::ParseError(format!("读取 ZIP 条目 #{src_index} 失败: {e}"))
                        })?;
                        if target_key == orig_norm {
                            dst_zip.raw_copy_file(entry).map_err(|e| {
                                CoreError::Internal(format!(
                                    "原样复制 ZIP 条目失败 ({orig_norm}): {e}"
                                ))
                            })?;
                            entries_preserved += 1;
                        } else {
                            let target_name = if *is_dir {
                                format!("{target_key}/")
                            } else {
                                target_key.clone()
                            };
                            dst_zip
                                .raw_copy_file_rename(entry, target_name)
                                .map_err(|e| {
                                    CoreError::Internal(format!(
                                        "重命名 ZIP 条目失败 ({orig_norm} -> {target_key}): {e}"
                                    ))
                                })?;
                            entries_renamed += 1;
                        }
                    } else {
                        let label = format!("{}!/{orig_norm}", clean_display_path(target_archive));
                        let Some(pw) = active_pw else {
                            return Err(encrypted_archive_err(&label, false));
                        };
                        let plain_bytes = if *is_encrypted {
                            let entry = src_zip
                                .by_index_decrypt(*src_index, pw.as_bytes())
                                .map_err(|e| map_zip_open_error(e, &label, true))?;
                            match read_bounded_reader(
                                entry,
                                MAX_ARCHIVE_ENTRY_BYTES,
                                &mut cumulative_uncompressed,
                                &label,
                            ) {
                                Ok(bytes) => bytes,
                                Err(CoreError::Io(e))
                                    if e.kind() == std::io::ErrorKind::InvalidData =>
                                {
                                    return Err(encrypted_archive_err(&label, true));
                                }
                                Err(other) => return Err(other),
                            }
                        } else {
                            let entry = src_zip
                                .by_index(*src_index)
                                .map_err(|e| map_zip_open_error(e, &label, false))?;
                            read_bounded_reader(
                                entry,
                                MAX_ARCHIVE_ENTRY_BYTES,
                                &mut cumulative_uncompressed,
                                &label,
                            )?
                        };

                        let mut opts = SimpleFileOptions::default()
                            .compression_method(CompressionMethod::Deflated)
                            .last_modified_time(*last_modified)
                            .large_file(plain_bytes.len() as u64 > 0xffff_fffe)
                            .with_aes_encryption(zip::AesMode::Aes256, pw);
                        if let Some(mode) = *unix_mode {
                            opts = opts.unix_permissions(mode);
                        }
                        dst_zip.start_file(target_key, opts).map_err(|e| {
                            CoreError::Internal(format!(
                                "写入加密 ZIP 条目失败 ({target_key}): {e}"
                            ))
                        })?;
                        dst_zip.write_all(&plain_bytes)?;
                        if target_key == orig_norm {
                            entries_preserved += 1;
                        } else {
                            entries_renamed += 1;
                        }
                    }
                }
                LogicalZipEntry::Upsert {
                    payload,
                    preferred_method,
                    existing_unix_mode,
                    origin_src_index,
                } => {
                    write_planned_entry(
                        &mut dst_zip,
                        target_key,
                        payload,
                        *preferred_method,
                        *existing_unix_mode,
                        active_pw,
                        &mut cumulative_uncompressed,
                    )?;
                    if origin_src_index.is_some() {
                        entries_updated += 1;
                    } else {
                        entries_added += 1;
                    }
                }
            }
        }
        drop(src_zip_opt);

        let mut buf_writer = dst_zip
            .finish()
            .map_err(|e| CoreError::Internal(format!("完成 ZIP 归档写入失败: {e}")))?;
        buf_writer.flush()?;
        let out_file = buf_writer
            .into_inner()
            .map_err(|e| CoreError::Io(e.into_error()))?;
        out_file.sync_all()?;
        drop(out_file);

        let entries_deleted = original_valid_count.saturating_sub(surviving_origins.len());
        Ok(ZipBatchBuildCounts {
            updated: entries_updated,
            added: entries_added,
            deleted: entries_deleted,
            renamed: entries_renamed,
            preserved: entries_preserved,
            total: total_entries,
        })
    })();

    let counts = match build_result {
        Ok(c) => c,
        Err(err) => {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(err);
        }
    };

    let backup_path = commit_temp_archive_atomically(
        &tmp_path,
        target_archive,
        exists,
        create_bak,
        existing_perms,
    )?;

    let archive_size_bytes = std::fs::metadata(target_archive).map_or(0, |m| m.len());
    Ok(ZipMutationReport {
        archive_path: clean_display_path(target_archive),
        entries_written: counts.updated + counts.added,
        entries_updated: counts.updated,
        entries_added: counts.added,
        entries_deleted: counts.deleted,
        entries_renamed: counts.renamed,
        entries_preserved: counts.preserved,
        total_entries: counts.total,
        archive_size_bytes,
        backup_path,
    })
}

fn validate_archive_target_kinds(
    archive_path: &Path,
    allowed: &[ArchiveKind],
    unsupported_msg: &str,
) -> CoreResult<(bool, ArchiveKind)> {
    validate_path(archive_path)?;
    let kind = archive_path
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(archive_kind_from_name);
    let Some(kind) = kind.filter(|k| allowed.contains(k)) else {
        return Err(CoreError::InvalidInput(format!(
            "{unsupported_msg}: {}",
            clean_display_path(archive_path)
        )));
    };
    match std::fs::symlink_metadata(archive_path) {
        Ok(meta) => {
            if is_symlink_or_reparse(&meta) {
                return Err(CoreError::PermissionDenied(format!(
                    "拒绝通过符号链接覆盖压缩包 / Refusing to overwrite archive through symlink: {}",
                    clean_display_path(archive_path)
                )));
            }
            if !meta.is_file() {
                return Err(CoreError::InvalidInput(format!(
                    "目标压缩包路径不是普通文件 / Archive target is not a regular file: {}",
                    clean_display_path(archive_path)
                )));
            }
            Ok((true, kind))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((false, kind)),
        Err(e) => Err(CoreError::Io(e)),
    }
}

fn system_time_to_unix_secs(st: SystemTime) -> u64 {
    st.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

enum TarEntryPayload {
    Bytes(Vec<u8>),
    LocalFile(PathBuf),
    Dir,
}

struct LogicalTarEntry {
    payload: TarEntryPayload,
    mtime_secs: u64,
    mode: u32,
    origin_id: Option<usize>,
    orig_norm: Option<String>,
    modified: bool,
}

fn read_existing_tar_entries<R: Read>(
    reader: R,
    archive_display: &str,
    now_secs: u64,
) -> CoreResult<(BTreeMap<String, LogicalTarEntry>, usize, u64)> {
    let mut tar = tar::Archive::new(BoundedArchiveReader::new(reader, MAX_ARCHIVE_SCAN_BYTES));
    let entries = tar.entries().map_err(|e| {
        CoreError::ParseError(format!("无法读取 TAR 压缩包 {archive_display}: {e}"))
    })?;

    let mut logical: BTreeMap<String, LogicalTarEntry> = BTreeMap::new();
    let mut original_valid_count = 0usize;
    let mut total_bytes = 0u64;
    let mut seen = 0usize;

    for entry_res in entries {
        seen += 1;
        if seen > MAX_ARCHIVE_ENTRIES {
            return Err(CoreError::InvalidInput(format!(
                "TAR 压缩包条目数超出安全上限 ({MAX_ARCHIVE_ENTRIES})"
            )));
        }
        let mut entry = entry_res.map_err(|e| {
            CoreError::ParseError(format!("解析 TAR 条目失败 {archive_display}: {e}"))
        })?;
        let entry_type = entry.header().entry_type();
        let is_dir = entry_type.is_dir();
        if !is_dir && !entry_type.is_file() {
            continue;
        }
        let raw_path = entry
            .path()
            .map_err(|e| CoreError::ParseError(format!("无效 TAR 条目路径: {e}")))?
            .to_string_lossy()
            .into_owned();
        let Some(norm) = normalize_archive_rel(&raw_path) else {
            continue;
        };
        let mtime_secs = entry.header().mtime().unwrap_or(now_secs);
        let default_mode = if is_dir { 0o755 } else { 0o644 };
        let mode = entry
            .header()
            .mode()
            .ok()
            .map(|m| m & 0o7777)
            .filter(|&m| m != 0)
            .unwrap_or(default_mode);

        let payload = if is_dir {
            TarEntryPayload::Dir
        } else {
            let label = format!("{archive_display}!/{norm}");
            let bytes =
                read_bounded_reader(&mut entry, MAX_ARCHIVE_ENTRY_BYTES, &mut total_bytes, &label)?;
            TarEntryPayload::Bytes(bytes)
        };

        let origin_id = original_valid_count;
        let existed = logical
            .insert(
                norm.clone(),
                LogicalTarEntry {
                    payload,
                    mtime_secs,
                    mode,
                    origin_id: Some(origin_id),
                    orig_norm: Some(norm),
                    modified: false,
                },
            )
            .is_some();
        if !existed {
            original_valid_count += 1;
        }
    }

    Ok((logical, original_valid_count, total_bytes))
}

fn write_tar_entries<W: Write>(
    writer: W,
    logical: &BTreeMap<String, LogicalTarEntry>,
    original_valid_count: usize,
) -> CoreResult<(W, ZipBatchBuildCounts)> {
    let mut builder = tar::Builder::new(writer);
    let mut surviving_origins: HashSet<usize> = HashSet::new();
    let mut entries_updated = 0usize;
    let mut entries_added = 0usize;
    let mut entries_renamed = 0usize;
    let mut entries_preserved = 0usize;
    let mut total_entries = 0usize;
    let mut cumulative_uncompressed = 0u64;

    for (target_key, item) in logical {
        if let Some(orig_id) = item.origin_id {
            surviving_origins.insert(orig_id);
        }
        total_entries += 1;
        if total_entries > MAX_ARCHIVE_ENTRIES {
            return Err(CoreError::InvalidInput(format!(
                "TAR 压缩包条目数超过安全上限 ({MAX_ARCHIVE_ENTRIES})"
            )));
        }

        let mut header = tar::Header::new_gnu();
        header.set_mtime(item.mtime_secs);
        header.set_mode(item.mode);

        match &item.payload {
            TarEntryPayload::Dir => {
                header.set_entry_type(tar::EntryType::Directory);
                header.set_size(0);
                header.set_cksum();
                let dir_name = if target_key.ends_with('/') {
                    target_key.clone()
                } else {
                    format!("{target_key}/")
                };
                builder
                    .append_data(&mut header, &dir_name, std::io::empty())
                    .map_err(|e| {
                        CoreError::Internal(format!("写入 TAR 目录条目失败 ({target_key}): {e}"))
                    })?;
            }
            TarEntryPayload::Bytes(data) => {
                let len = data.len() as u64;
                if len > MAX_ARCHIVE_ENTRY_BYTES {
                    return Err(CoreError::FileTooLarge(format!(
                        "TAR 条目体积超出安全上限 ({} MB): {target_key}",
                        MAX_ARCHIVE_ENTRY_BYTES / (1024 * 1024)
                    )));
                }
                let next_total = cumulative_uncompressed.saturating_add(len);
                if next_total > MAX_ARCHIVE_SCAN_BYTES {
                    return Err(CoreError::FileTooLarge(format!(
                        "TAR 累计未压缩体积超出安全上限 ({} MB)",
                        MAX_ARCHIVE_SCAN_BYTES / (1024 * 1024)
                    )));
                }
                cumulative_uncompressed = next_total;

                header.set_entry_type(tar::EntryType::Regular);
                header.set_size(len);
                header.set_cksum();
                builder
                    .append_data(&mut header, target_key, data.as_slice())
                    .map_err(|e| {
                        CoreError::Internal(format!("写入 TAR 文件条目失败 ({target_key}): {e}"))
                    })?;
            }
            TarEntryPayload::LocalFile(src_path) => {
                let src_file = File::open(src_path)?;
                let data = read_bounded_reader(
                    src_file,
                    MAX_ARCHIVE_ENTRY_BYTES,
                    &mut cumulative_uncompressed,
                    &clean_display_path(src_path),
                )?;
                header.set_entry_type(tar::EntryType::Regular);
                header.set_size(data.len() as u64);
                header.set_cksum();
                builder
                    .append_data(&mut header, target_key, data.as_slice())
                    .map_err(|e| {
                        CoreError::Internal(format!("写入 TAR 本地文件条目失败 ({target_key}): {e}"))
                    })?;
            }
        }

        if item.modified {
            if item.origin_id.is_some() {
                entries_updated += 1;
            } else {
                entries_added += 1;
            }
        } else if item.orig_norm.as_deref() == Some(target_key.as_str()) {
            entries_preserved += 1;
        } else {
            entries_renamed += 1;
        }
    }

    let inner = builder
        .into_inner()
        .map_err(|e| CoreError::Internal(format!("完成 TAR 归档写入失败: {e}")))?;
    let entries_deleted = original_valid_count.saturating_sub(surviving_origins.len());
    Ok((
        inner,
        ZipBatchBuildCounts {
            updated: entries_updated,
            added: entries_added,
            deleted: entries_deleted,
            renamed: entries_renamed,
            preserved: entries_preserved,
            total: total_entries,
        },
    ))
}

/// Atomically rebuilds a `.tar`, `.tar.gz`/`.tgz`, or `.tar.xz`/`.txz` archive applying a batch of
/// `WriteBytes`, `CopyFromLocal`, `CopyFromArchive`, `Delete`, `Rename`, and `CreateDir`
/// operations with optional `.bak` backup and rollback on error.
pub fn apply_tar_batch_ops(
    target_archive: &Path,
    ops: &[ZipBatchOp],
    create_bak: bool,
) -> CoreResult<ZipMutationReport> {
    let (exists, kind) = validate_archive_target_kinds(
        target_archive,
        &[ArchiveKind::Tar, ArchiveKind::TarGz, ArchiveKind::TarXz],
        "仅支持对 TAR / TAR.GZ / TAR.XZ 压缩包执行原地写回 / In-place TAR write-back only supports .tar, .tar.gz/.tgz, and .tar.xz/.txz",
    )?;
    if ops.is_empty() {
        return Err(CoreError::InvalidInput(
            "压缩包批量变更操作列表不能为空 / TAR batch mutation list cannot be empty".into(),
        ));
    }

    let now_secs = system_time_to_unix_secs(SystemTime::now());
    let archive_display = clean_display_path(target_archive);

    let (mut logical_entries, original_valid_count, mut staged_mem_bytes) = if exists {
        let src_file = File::open(target_archive)?;
        let reader = BufReader::with_capacity(64 * 1024, src_file);
        match kind {
            ArchiveKind::Tar => read_existing_tar_entries(reader, &archive_display, now_secs)?,
            ArchiveKind::TarGz => {
                let gz = GzDecoder::new(reader);
                read_existing_tar_entries(gz, &archive_display, now_secs)?
            }
            ArchiveKind::TarXz => {
                let tar_bytes =
                    decompress_xz_bounded(reader, MAX_XZ_DECOMPRESS_BYTES, &archive_display)?;
                read_existing_tar_entries(
                    std::io::Cursor::new(tar_bytes),
                    &archive_display,
                    now_secs,
                )?
            }
            _ => unreachable!(),
        }
    } else {
        (BTreeMap::new(), 0, 0)
    };

    for op in ops {
        match op {
            ZipBatchOp::WriteBytes { entry_rel, bytes } => {
                let norm = validate_zip_inner_path(entry_rel)?;
                let len = bytes.len() as u64;
                if len > MAX_ARCHIVE_ENTRY_BYTES {
                    return Err(CoreError::FileTooLarge(format!(
                        "压缩包条目体积超出安全上限 ({} MB): {norm}",
                        MAX_ARCHIVE_ENTRY_BYTES / (1024 * 1024)
                    )));
                }
                staged_mem_bytes = staged_mem_bytes.saturating_add(len);
                if staged_mem_bytes > MAX_ARCHIVE_SCAN_BYTES {
                    return Err(CoreError::FileTooLarge(format!(
                        "批量写入累计内存字节数超出安全上限 ({} MB)",
                        MAX_ARCHIVE_SCAN_BYTES / (1024 * 1024)
                    )));
                }
                let prev = logical_entries.get(&norm);
                let origin_id = prev.and_then(|e| e.origin_id);
                let orig_norm = prev.and_then(|e| e.orig_norm.clone());
                let mode = prev.map_or(0o644, |e| e.mode);
                logical_entries.insert(
                    norm,
                    LogicalTarEntry {
                        payload: TarEntryPayload::Bytes(bytes.clone()),
                        mtime_secs: now_secs,
                        mode,
                        origin_id,
                        orig_norm,
                        modified: true,
                    },
                );
            }
            ZipBatchOp::CopyFromLocal {
                src_path,
                entry_rel,
            } => {
                let norm = validate_zip_inner_path(entry_rel)?;
                let (_expected_size, mtime, unix_mode) =
                    validate_copy_source(src_path, target_archive)?;
                let prev = logical_entries.get(&norm);
                let origin_id = prev.and_then(|e| e.origin_id);
                let orig_norm = prev.and_then(|e| e.orig_norm.clone());
                let mode = unix_mode.or_else(|| prev.map(|e| e.mode)).unwrap_or(0o644);
                logical_entries.insert(
                    norm,
                    LogicalTarEntry {
                        payload: TarEntryPayload::LocalFile(src_path.clone()),
                        mtime_secs: system_time_to_unix_secs(mtime),
                        mode,
                        origin_id,
                        orig_norm,
                        modified: true,
                    },
                );
            }
            ZipBatchOp::CopyFromArchive {
                src_archive_path,
                src_entry_rel,
                src_password,
                dst_entry_rel,
            } => {
                let dst_norm = validate_zip_inner_path(dst_entry_rel)?;
                let bytes = read_batch_source_archive_bytes(
                    src_archive_path,
                    src_entry_rel,
                    src_password.as_deref(),
                )?;
                let len = bytes.len() as u64;
                if len > MAX_ARCHIVE_ENTRY_BYTES {
                    return Err(CoreError::FileTooLarge(format!(
                        "跨压缩包复制条目超出单条目安全上限 ({} MB): {dst_norm}",
                        MAX_ARCHIVE_ENTRY_BYTES / (1024 * 1024)
                    )));
                }
                staged_mem_bytes = staged_mem_bytes.saturating_add(len);
                if staged_mem_bytes > MAX_ARCHIVE_SCAN_BYTES {
                    return Err(CoreError::FileTooLarge(format!(
                        "批量写入累计内存字节数超出安全上限 ({} MB)",
                        MAX_ARCHIVE_SCAN_BYTES / (1024 * 1024)
                    )));
                }
                let prev = logical_entries.get(&dst_norm);
                let origin_id = prev.and_then(|e| e.origin_id);
                let orig_norm = prev.and_then(|e| e.orig_norm.clone());
                let mode = prev.map_or(0o644, |e| e.mode);
                logical_entries.insert(
                    dst_norm,
                    LogicalTarEntry {
                        payload: TarEntryPayload::Bytes(bytes),
                        mtime_secs: now_secs,
                        mode,
                        origin_id,
                        orig_norm,
                        modified: true,
                    },
                );
            }
            ZipBatchOp::CreateDir { entry_rel } => {
                let norm = validate_zip_inner_path(entry_rel)?;
                let prev = logical_entries.get(&norm);
                let origin_id = prev.and_then(|e| e.origin_id);
                let orig_norm = prev.and_then(|e| e.orig_norm.clone());
                let mode = prev.map_or(0o755, |e| e.mode);
                logical_entries.insert(
                    norm,
                    LogicalTarEntry {
                        payload: TarEntryPayload::Dir,
                        mtime_secs: now_secs,
                        mode,
                        origin_id,
                        orig_norm,
                        modified: true,
                    },
                );
            }
            ZipBatchOp::Delete { entry_rel } => {
                let norm = validate_zip_inner_path(entry_rel)?;
                let prefix = format!("{norm}/");
                logical_entries.retain(|k, _| k != &norm && !k.starts_with(&prefix));
            }
            ZipBatchOp::Rename { old_rel, new_rel } => {
                let old_norm = validate_zip_inner_path(old_rel)?;
                let new_norm = validate_zip_inner_path(new_rel)?;
                let old_prefix = format!("{old_norm}/");
                if new_norm.starts_with(&old_prefix) {
                    return Err(CoreError::InvalidInput(format!(
                        "不能将压缩包目录重命名到自身子目录内 / Cannot rename archive folder into itself: {old_norm} -> {new_norm}"
                    )));
                }
                let matching_keys: Vec<(String, String)> = logical_entries
                    .keys()
                    .filter_map(|k| {
                        if k == &old_norm {
                            Some((k.clone(), new_norm.clone()))
                        } else {
                            k.strip_prefix(&old_prefix)
                                .map(|rest| (k.clone(), format!("{new_norm}/{rest}")))
                        }
                    })
                    .collect();
                if matching_keys.is_empty() {
                    return Err(CoreError::NotFound(format!("{archive_display}!/{old_norm}")));
                }
                if old_norm == new_norm {
                    continue;
                }
                let moving_from: HashSet<&str> =
                    matching_keys.iter().map(|(old_k, _)| old_k.as_str()).collect();
                for (_, dst_k) in &matching_keys {
                    if logical_entries.contains_key(dst_k) && !moving_from.contains(dst_k.as_str()) {
                        return Err(CoreError::InvalidInput(format!(
                            "压缩包目标路径已存在 / Target archive entry already exists: {dst_k}"
                        )));
                    }
                }
                let mut moved: Vec<(String, LogicalTarEntry)> =
                    Vec::with_capacity(matching_keys.len());
                for (old_k, new_k) in matching_keys {
                    if let Some(val) = logical_entries.remove(&old_k) {
                        moved.push((new_k, val));
                    }
                }
                for (new_k, val) in moved {
                    logical_entries.insert(new_k, val);
                }
            }
        }
    }

    if !exists && logical_entries.is_empty() {
        return Err(CoreError::NotFound(archive_display));
    }
    if logical_entries.len() > MAX_ARCHIVE_ENTRIES {
        return Err(CoreError::InvalidInput(format!(
            "TAR 压缩包条目数 ({}) 超过安全上限 ({MAX_ARCHIVE_ENTRIES})",
            logical_entries.len()
        )));
    }

    let parent = match target_archive.parent() {
        Some(p) if !p.as_os_str().is_empty() => {
            std::fs::create_dir_all(p)?;
            p
        }
        _ => Path::new("."),
    };

    #[cfg(any(unix, windows))]
    let existing_perms = if exists {
        std::fs::metadata(target_archive)
            .ok()
            .map(|m| m.permissions())
    } else {
        None
    };

    let (tmp_path, tmp_file) = allocate_sibling_temp(parent)?;

    let build_result: CoreResult<ZipBatchBuildCounts> = (|| {
        let mut buf_writer = BufWriter::with_capacity(64 * 1024, tmp_file);
        let (mut finished_buf, counts) = match kind {
            ArchiveKind::Tar => {
                write_tar_entries(buf_writer, &logical_entries, original_valid_count)?
            }
            ArchiveKind::TarGz => {
                let gz = GzEncoder::new(buf_writer, Compression::default());
                let (gz, counts) = write_tar_entries(gz, &logical_entries, original_valid_count)?;
                let inner_buf = gz
                    .finish()
                    .map_err(|e| CoreError::Internal(format!("完成 TAR.GZ 压缩写入失败: {e}")))?;
                (inner_buf, counts)
            }
            ArchiveKind::TarXz => {
                struct BoundedTarVec {
                    buf: Vec<u8>,
                    limit: u64,
                }
                impl Write for BoundedTarVec {
                    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
                        let next = (self.buf.len() as u64).saturating_add(data.len() as u64);
                        if next > self.limit {
                            return Err(std::io::Error::new(
                                std::io::ErrorKind::InvalidData,
                                "TAR.XZ 归档缓存超出安全上限 / TAR.XZ archive buffer limit exceeded",
                            ));
                        }
                        self.buf.extend_from_slice(data);
                        Ok(data.len())
                    }
                    fn flush(&mut self) -> std::io::Result<()> {
                        Ok(())
                    }
                }
                let bounded_tar = BoundedTarVec {
                    buf: Vec::new(),
                    limit: MAX_XZ_DECOMPRESS_BYTES,
                };
                let (tar_sink, counts) =
                    write_tar_entries(bounded_tar, &logical_entries, original_valid_count)?;
                let mut cursor = std::io::Cursor::new(tar_sink.buf);
                lzma_rs::xz_compress(&mut cursor, &mut buf_writer).map_err(|e| {
                    CoreError::Internal(format!("完成 TAR.XZ 压缩写入失败: {e}"))
                })?;
                (buf_writer, counts)
            }
            _ => unreachable!(),
        };
        finished_buf.flush()?;
        let out_file = finished_buf
            .into_inner()
            .map_err(|e| CoreError::Io(e.into_error()))?;
        out_file.sync_all()?;
        drop(out_file);
        Ok(counts)
    })();

    let counts = match build_result {
        Ok(c) => c,
        Err(err) => {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(err);
        }
    };

    let backup_path = commit_temp_archive_atomically(
        &tmp_path,
        target_archive,
        exists,
        create_bak,
        existing_perms,
    )?;

    let archive_size_bytes = std::fs::metadata(target_archive).map_or(0, |m| m.len());
    Ok(ZipMutationReport {
        archive_path: archive_display,
        entries_written: counts.updated + counts.added,
        entries_updated: counts.updated,
        entries_added: counts.added,
        entries_deleted: counts.deleted,
        entries_renamed: counts.renamed,
        entries_preserved: counts.preserved,
        total_entries: counts.total,
        archive_size_bytes,
        backup_path,
    })
}

/// Private RAII staging directory for `.7z` extraction & recompression. Automatically deleted
/// when dropped (on success, error, or panic) so decrypted files never linger on disk.
struct SevenzStageDir {
    root: PathBuf,
    next_obj_id: u64,
}

impl SevenzStageDir {
    fn create() -> CoreResult<Self> {
        let pid = std::process::id();
        let base = std::env::temp_dir();
        for _ in 0..64 {
            let seq = ZIP_WRITE_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let candidate = base.join(format!(".cleardiff-7z-stage-{pid}-{seq}"));
            match std::fs::create_dir(&candidate) {
                Ok(()) => {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let _ = std::fs::set_permissions(
                            &candidate,
                            std::fs::Permissions::from_mode(0o700),
                        );
                    }
                    return Ok(Self {
                        root: candidate,
                        next_obj_id: 1,
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(CoreError::Io(e)),
            }
        }
        Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "无法为 7z 归档写回分配私有临时目录 / Failed to allocate private staging dir for 7z",
        )))
    }

    fn alloc_object_path(&mut self) -> PathBuf {
        let id = self.next_obj_id;
        self.next_obj_id = self.next_obj_id.saturating_add(1);
        self.root.join(format!("obj_{id}.dat"))
    }
}

impl Drop for SevenzStageDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

enum SevenzPayload {
    StagedFile(PathBuf),
    Dir,
}

struct LogicalSevenzEntry {
    payload: SevenzPayload,
    mtime: Option<SystemTime>,
    origin_id: Option<usize>,
    orig_norm: Option<String>,
    modified: bool,
}

fn stream_to_staged_file<R: Read + ?Sized>(
    reader: &mut R,
    dst_path: &Path,
    cumulative: &mut u64,
    label: &str,
    had_password: bool,
) -> CoreResult<u64> {
    let mut out = File::create(dst_path)?;
    let mut buf = [0u8; 64 * 1024];
    let mut entry_bytes = 0u64;
    loop {
        let n = reader.read(&mut buf).map_err(|e| {
            if had_password {
                encrypted_archive_err(label, true)
            } else {
                CoreError::Io(e)
            }
        })?;
        if n == 0 {
            break;
        }
        entry_bytes = entry_bytes.saturating_add(n as u64);
        if entry_bytes > MAX_ARCHIVE_ENTRY_BYTES {
            return Err(CoreError::FileTooLarge(format!(
                "7Z 条目体积超出安全上限 ({} MB): {label}",
                MAX_ARCHIVE_ENTRY_BYTES / (1024 * 1024)
            )));
        }
        let next_total = cumulative.saturating_add(n as u64);
        if next_total > MAX_ARCHIVE_SCAN_BYTES {
            return Err(CoreError::FileTooLarge(format!(
                "7Z 累计解压体积超出安全上限 ({} MB)",
                MAX_ARCHIVE_SCAN_BYTES / (1024 * 1024)
            )));
        }
        *cumulative = next_total;
        out.write_all(&buf[..n])?;
    }
    out.flush()?;
    Ok(entry_bytes)
}

/// Atomically rebuilds a `.7z` archive by extracting existing entries into a private RAII
/// staging directory, applying `ops`, recompressing via `sevenz-rust` (LZMA2, plus AES-256
/// encryption when `password` is `Some(pw)` and non-empty), and swapping atomically with
/// optional `.bak` backup.
pub fn apply_sevenz_batch_ops(
    target_archive: &Path,
    ops: &[ZipBatchOp],
    password: Option<&str>,
    create_bak: bool,
) -> CoreResult<ZipMutationReport> {
    let (exists, _kind) = validate_archive_target_kinds(
        target_archive,
        &[ArchiveKind::SevenZ],
        "仅支持对 7Z 压缩包执行原地写回 / In-place 7z write-back only supports .7z containers",
    )?;
    if ops.is_empty() {
        return Err(CoreError::InvalidInput(
            "压缩包批量变更操作列表不能为空 / 7z batch mutation list cannot be empty".into(),
        ));
    }

    let active_pw = password.filter(|p| !p.is_empty());
    let had_password = active_pw.is_some();
    let archive_display = clean_display_path(target_archive);
    let mut stage = SevenzStageDir::create()?;
    let mut logical_entries: BTreeMap<String, LogicalSevenzEntry> = BTreeMap::new();
    let mut original_valid_count = 0usize;
    let mut cumulative_staged_bytes = 0u64;

    if exists {
        let pw = active_pw
            .map(sevenz_rust::Password::from)
            .unwrap_or_else(sevenz_rust::Password::empty);
        let mut reader = sevenz_rust::SevenZReader::open(target_archive, pw)
            .map_err(|e| map_sevenz_error(e, &archive_display, had_password))?;
        let existing_count = reader.archive().files.len();
        if existing_count > MAX_ARCHIVE_ENTRIES {
            return Err(CoreError::InvalidInput(format!(
                "7Z 压缩包条目数 ({existing_count}) 超过安全上限 ({MAX_ARCHIVE_ENTRIES})"
            )));
        }

        let mut extract_err: Option<CoreError> = None;
        reader
            .for_each_entries(|entry, data| {
                if entry.is_anti_item() {
                    return Ok(true);
                }
                let is_dir = entry.is_directory();
                let Some(norm) = normalize_archive_rel(entry.name()) else {
                    if !is_dir {
                        let remaining =
                            MAX_ARCHIVE_SCAN_BYTES.saturating_sub(cumulative_staged_bytes);
                        if entry.size() > remaining {
                            extract_err = Some(CoreError::FileTooLarge(format!(
                                "7Z 累计解压体积超出安全上限 ({} MB)",
                                MAX_ARCHIVE_SCAN_BYTES / (1024 * 1024)
                            )));
                            return Ok(false);
                        }
                        let mut sink_buf = [0u8; 32 * 1024];
                        loop {
                            match data.read(&mut sink_buf) {
                                Ok(0) => break,
                                Ok(n) => {
                                    cumulative_staged_bytes =
                                        cumulative_staged_bytes.saturating_add(n as u64);
                                    if cumulative_staged_bytes > MAX_ARCHIVE_SCAN_BYTES {
                                        extract_err = Some(CoreError::FileTooLarge(format!(
                                            "7Z 累计解压体积超出安全上限 ({} MB)",
                                            MAX_ARCHIVE_SCAN_BYTES / (1024 * 1024)
                                        )));
                                        return Ok(false);
                                    }
                                }
                                Err(e) => {
                                    extract_err = Some(if had_password {
                                        encrypted_archive_err(&archive_display, true)
                                    } else {
                                        CoreError::Io(e)
                                    });
                                    return Ok(false);
                                }
                            }
                        }
                    }
                    return Ok(true);
                };

                let mtime = if entry.has_last_modified_date {
                    let nanos = entry.last_modified_date().to_unix_time_nanos();
                    if nanos >= 0 {
                        Some(UNIX_EPOCH + Duration::from_nanos(nanos as u64))
                    } else {
                        None
                    }
                } else {
                    None
                };

                let payload = if is_dir {
                    SevenzPayload::Dir
                } else {
                    let obj_path = stage.alloc_object_path();
                    let label = format!("{archive_display}!/{norm}");
                    if let Err(err) = stream_to_staged_file(
                        data,
                        &obj_path,
                        &mut cumulative_staged_bytes,
                        &label,
                        had_password,
                    ) {
                        extract_err = Some(err);
                        return Ok(false);
                    }
                    SevenzPayload::StagedFile(obj_path)
                };

                let origin_id = original_valid_count;
                let existed = logical_entries
                    .insert(
                        norm.clone(),
                        LogicalSevenzEntry {
                            payload,
                            mtime,
                            origin_id: Some(origin_id),
                            orig_norm: Some(norm),
                            modified: false,
                        },
                    )
                    .is_some();
                if !existed {
                    original_valid_count += 1;
                }
                Ok(true)
            })
            .map_err(|e| map_sevenz_error(e, &archive_display, had_password))?;
        drop(reader);

        if let Some(err) = extract_err {
            return Err(err);
        }
    }

    let now = SystemTime::now();
    for op in ops {
        match op {
            ZipBatchOp::WriteBytes { entry_rel, bytes } => {
                let norm = validate_zip_inner_path(entry_rel)?;
                let len = bytes.len() as u64;
                if len > MAX_ARCHIVE_ENTRY_BYTES {
                    return Err(CoreError::FileTooLarge(format!(
                        "压缩包条目体积超出安全上限 ({} MB): {norm}",
                        MAX_ARCHIVE_ENTRY_BYTES / (1024 * 1024)
                    )));
                }
                let next_total = cumulative_staged_bytes.saturating_add(len);
                if next_total > MAX_ARCHIVE_SCAN_BYTES {
                    return Err(CoreError::FileTooLarge(format!(
                        "7Z 累计写入体积超出安全上限 ({} MB)",
                        MAX_ARCHIVE_SCAN_BYTES / (1024 * 1024)
                    )));
                }
                cumulative_staged_bytes = next_total;

                let obj_path = stage.alloc_object_path();
                std::fs::write(&obj_path, bytes)?;
                let prev = logical_entries.get(&norm);
                let origin_id = prev.and_then(|e| e.origin_id);
                let orig_norm = prev.and_then(|e| e.orig_norm.clone());
                logical_entries.insert(
                    norm,
                    LogicalSevenzEntry {
                        payload: SevenzPayload::StagedFile(obj_path),
                        mtime: Some(now),
                        origin_id,
                        orig_norm,
                        modified: true,
                    },
                );
            }
            ZipBatchOp::CopyFromLocal {
                src_path,
                entry_rel,
            } => {
                let norm = validate_zip_inner_path(entry_rel)?;
                let (_expected_size, mtime, _unix_mode) =
                    validate_copy_source(src_path, target_archive)?;
                let obj_path = stage.alloc_object_path();
                let mut src_file = File::open(src_path)?;
                stream_to_staged_file(
                    &mut src_file,
                    &obj_path,
                    &mut cumulative_staged_bytes,
                    &clean_display_path(src_path),
                    false,
                )?;
                let prev = logical_entries.get(&norm);
                let origin_id = prev.and_then(|e| e.origin_id);
                let orig_norm = prev.and_then(|e| e.orig_norm.clone());
                logical_entries.insert(
                    norm,
                    LogicalSevenzEntry {
                        payload: SevenzPayload::StagedFile(obj_path),
                        mtime: Some(mtime),
                        origin_id,
                        orig_norm,
                        modified: true,
                    },
                );
            }
            ZipBatchOp::CopyFromArchive {
                src_archive_path,
                src_entry_rel,
                src_password,
                dst_entry_rel,
            } => {
                let dst_norm = validate_zip_inner_path(dst_entry_rel)?;
                let bytes = read_batch_source_archive_bytes(
                    src_archive_path,
                    src_entry_rel,
                    src_password.as_deref(),
                )?;
                let len = bytes.len() as u64;
                if len > MAX_ARCHIVE_ENTRY_BYTES {
                    return Err(CoreError::FileTooLarge(format!(
                        "跨压缩包复制条目超出单条目安全上限 ({} MB): {dst_norm}",
                        MAX_ARCHIVE_ENTRY_BYTES / (1024 * 1024)
                    )));
                }
                let next_total = cumulative_staged_bytes.saturating_add(len);
                if next_total > MAX_ARCHIVE_SCAN_BYTES {
                    return Err(CoreError::FileTooLarge(format!(
                        "7Z 累计写入体积超出安全上限 ({} MB)",
                        MAX_ARCHIVE_SCAN_BYTES / (1024 * 1024)
                    )));
                }
                cumulative_staged_bytes = next_total;

                let obj_path = stage.alloc_object_path();
                std::fs::write(&obj_path, &bytes)?;
                let prev = logical_entries.get(&dst_norm);
                let origin_id = prev.and_then(|e| e.origin_id);
                let orig_norm = prev.and_then(|e| e.orig_norm.clone());
                logical_entries.insert(
                    dst_norm,
                    LogicalSevenzEntry {
                        payload: SevenzPayload::StagedFile(obj_path),
                        mtime: Some(now),
                        origin_id,
                        orig_norm,
                        modified: true,
                    },
                );
            }
            ZipBatchOp::CreateDir { entry_rel } => {
                let norm = validate_zip_inner_path(entry_rel)?;
                let prev = logical_entries.get(&norm);
                let origin_id = prev.and_then(|e| e.origin_id);
                let orig_norm = prev.and_then(|e| e.orig_norm.clone());
                logical_entries.insert(
                    norm,
                    LogicalSevenzEntry {
                        payload: SevenzPayload::Dir,
                        mtime: Some(now),
                        origin_id,
                        orig_norm,
                        modified: true,
                    },
                );
            }
            ZipBatchOp::Delete { entry_rel } => {
                let norm = validate_zip_inner_path(entry_rel)?;
                let prefix = format!("{norm}/");
                logical_entries.retain(|k, _| k != &norm && !k.starts_with(&prefix));
            }
            ZipBatchOp::Rename { old_rel, new_rel } => {
                let old_norm = validate_zip_inner_path(old_rel)?;
                let new_norm = validate_zip_inner_path(new_rel)?;
                let old_prefix = format!("{old_norm}/");
                if new_norm.starts_with(&old_prefix) {
                    return Err(CoreError::InvalidInput(format!(
                        "不能将压缩包目录重命名到自身子目录内 / Cannot rename archive folder into itself: {old_norm} -> {new_norm}"
                    )));
                }
                let matching_keys: Vec<(String, String)> = logical_entries
                    .keys()
                    .filter_map(|k| {
                        if k == &old_norm {
                            Some((k.clone(), new_norm.clone()))
                        } else {
                            k.strip_prefix(&old_prefix)
                                .map(|rest| (k.clone(), format!("{new_norm}/{rest}")))
                        }
                    })
                    .collect();
                if matching_keys.is_empty() {
                    return Err(CoreError::NotFound(format!("{archive_display}!/{old_norm}")));
                }
                if old_norm == new_norm {
                    continue;
                }
                let moving_from: HashSet<&str> =
                    matching_keys.iter().map(|(old_k, _)| old_k.as_str()).collect();
                for (_, dst_k) in &matching_keys {
                    if logical_entries.contains_key(dst_k) && !moving_from.contains(dst_k.as_str()) {
                        return Err(CoreError::InvalidInput(format!(
                            "压缩包目标路径已存在 / Target archive entry already exists: {dst_k}"
                        )));
                    }
                }
                let mut moved: Vec<(String, LogicalSevenzEntry)> =
                    Vec::with_capacity(matching_keys.len());
                for (old_k, new_k) in matching_keys {
                    if let Some(val) = logical_entries.remove(&old_k) {
                        moved.push((new_k, val));
                    }
                }
                for (new_k, val) in moved {
                    logical_entries.insert(new_k, val);
                }
            }
        }
    }

    if !exists && logical_entries.is_empty() {
        return Err(CoreError::NotFound(archive_display));
    }
    if logical_entries.len() > MAX_ARCHIVE_ENTRIES {
        return Err(CoreError::InvalidInput(format!(
            "7Z 压缩包条目数 ({}) 超过安全上限 ({MAX_ARCHIVE_ENTRIES})",
            logical_entries.len()
        )));
    }

    let parent = match target_archive.parent() {
        Some(p) if !p.as_os_str().is_empty() => {
            std::fs::create_dir_all(p)?;
            p
        }
        _ => Path::new("."),
    };

    #[cfg(any(unix, windows))]
    let existing_perms = if exists {
        std::fs::metadata(target_archive)
            .ok()
            .map(|m| m.permissions())
    } else {
        None
    };

    let (tmp_path, tmp_file) = allocate_sibling_temp(parent)?;

    let build_result: CoreResult<ZipBatchBuildCounts> = (|| {
        let mut sz_writer = sevenz_rust::SevenZWriter::new(BufWriter::with_capacity(
            64 * 1024,
            tmp_file,
        ))
        .map_err(|e| CoreError::Internal(format!("初始化 7Z 写入器失败: {e}")))?;

        if let Some(pw) = active_pw {
            sz_writer.set_content_methods(vec![
                sevenz_rust::AesEncoderOptions::new(sevenz_rust::Password::from(pw)).into(),
                sevenz_rust::SevenZMethod::LZMA2.into(),
            ]);
        }

        let mut surviving_origins: HashSet<usize> = HashSet::new();
        let mut entries_updated = 0usize;
        let mut entries_added = 0usize;
        let mut entries_renamed = 0usize;
        let mut entries_preserved = 0usize;
        let mut total_entries = 0usize;

        for (target_key, item) in &logical_entries {
            if let Some(orig_id) = item.origin_id {
                surviving_origins.insert(orig_id);
            }
            total_entries += 1;

            let is_dir = matches!(item.payload, SevenzPayload::Dir);
            let mut sz_entry = sevenz_rust::SevenZArchiveEntry::default();
            sz_entry.name = target_key.clone();
            sz_entry.has_stream = !is_dir;
            sz_entry.is_directory = is_dir;
            if let Some(mtime) = item.mtime {
                if let Ok(nt) = mtime.try_into() {
                    sz_entry.last_modified_date = nt;
                    sz_entry.has_last_modified_date = sz_entry.last_modified_date.to_raw() > 0;
                }
            }

            match &item.payload {
                SevenzPayload::Dir => {
                    sz_writer
                        .push_archive_entry::<&[u8]>(sz_entry, None)
                        .map_err(|e| {
                            CoreError::Internal(format!("写入 7Z 目录条目失败 ({target_key}): {e}"))
                        })?;
                }
                SevenzPayload::StagedFile(obj_path) => {
                    let f = File::open(obj_path)?;
                    sz_writer
                        .push_archive_entry(sz_entry, Some(f))
                        .map_err(|e| {
                            CoreError::Internal(format!("写入 7Z 文件条目失败 ({target_key}): {e}"))
                        })?;
                }
            }

            if item.modified {
                if item.origin_id.is_some() {
                    entries_updated += 1;
                } else {
                    entries_added += 1;
                }
            } else if item.orig_norm.as_deref() == Some(target_key.as_str()) {
                entries_preserved += 1;
            } else {
                entries_renamed += 1;
            }
        }

        let mut buf_writer = sz_writer
            .finish()
            .map_err(|e| CoreError::Internal(format!("完成 7Z 归档写入失败: {e}")))?;
        buf_writer.flush()?;
        let out_file = buf_writer
            .into_inner()
            .map_err(|e| CoreError::Io(e.into_error()))?;
        out_file.sync_all()?;
        drop(out_file);

        let entries_deleted = original_valid_count.saturating_sub(surviving_origins.len());
        Ok(ZipBatchBuildCounts {
            updated: entries_updated,
            added: entries_added,
            deleted: entries_deleted,
            renamed: entries_renamed,
            preserved: entries_preserved,
            total: total_entries,
        })
    })();

    // Ensure staging directory is dropped even before returning.
    drop(stage);

    let counts = match build_result {
        Ok(c) => c,
        Err(err) => {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(err);
        }
    };

    let backup_path = commit_temp_archive_atomically(
        &tmp_path,
        target_archive,
        exists,
        create_bak,
        existing_perms,
    )?;

    let archive_size_bytes = std::fs::metadata(target_archive).map_or(0, |m| m.len());
    Ok(ZipMutationReport {
        archive_path: archive_display,
        entries_written: counts.updated + counts.added,
        entries_updated: counts.updated,
        entries_added: counts.added,
        entries_deleted: counts.deleted,
        entries_renamed: counts.renamed,
        entries_preserved: counts.preserved,
        total_entries: counts.total,
        archive_size_bytes,
        backup_path,
    })
}

enum GzipPayload {
    ExistingOriginal,
    Bytes(Vec<u8>),
    LocalFile(PathBuf),
}

fn validate_gzip_flat_entry_name(raw: &str) -> CoreResult<String> {
    let norm = validate_zip_inner_path(raw)?;
    if norm.contains('/') {
        return Err(CoreError::InvalidInput(format!(
            "单文件 .gz 压缩包仅支持单个平铺文件条目，不支持子目录路径 / Standalone .gz archive only supports a single flat file entry (no subdirectories): {norm}"
        )));
    }
    Ok(norm)
}

/// Atomically creates or updates a standalone single-file `.gz` archive using
/// [`flate2::write::GzEncoder`], preserving optional header filename (`FNAME`) and mtime with
/// optional `.bak` backup and full rollback on error.
pub fn apply_gzip_batch_ops(
    target_archive: &Path,
    ops: &[ZipBatchOp],
    create_bak: bool,
) -> CoreResult<ZipMutationReport> {
    let (exists, _kind) = validate_archive_target_kinds(
        target_archive,
        &[ArchiveKind::Gzip],
        "仅支持对单文件 .gz 压缩包执行原地写回 / In-place GZIP write-back only supports standalone .gz files",
    )?;
    if ops.is_empty() {
        return Err(CoreError::InvalidInput(
            "压缩包批量变更操作列表不能为空 / GZIP batch mutation list cannot be empty".into(),
        ));
    }

    let archive_display = clean_display_path(target_archive);
    let now_secs = system_time_to_unix_secs(SystemTime::now()).min(u64::from(u32::MAX)) as u32;

    let (orig_inner_name, orig_mtime_secs) = if exists {
        let src_file = File::open(target_archive)?;
        let decoder = GzDecoder::new(BufReader::with_capacity(64 * 1024, src_file));
        let header = decoder.header().ok_or_else(|| {
            CoreError::ParseError(format!(
                "无法解析现有 GZIP 文件头 / Invalid GZIP header: {archive_display}"
            ))
        })?;
        let header_name = header.filename().map(|b| b.to_vec());
        let header_mtime = header.mtime();
        (
            gzip_inner_name(target_archive, header_name.as_deref()),
            header_mtime,
        )
    } else {
        (gzip_inner_name(target_archive, None), now_secs)
    };

    let mut present = exists;
    let mut entry_name = orig_inner_name.clone();
    let mut mtime_secs = orig_mtime_secs;
    let mut payload = GzipPayload::ExistingOriginal;
    let mut modified = false;
    let mut renamed = false;

    for op in ops {
        match op {
            ZipBatchOp::WriteBytes { entry_rel, bytes } => {
                let norm = validate_gzip_flat_entry_name(entry_rel)?;
                if bytes.len() as u64 > MAX_ARCHIVE_ENTRY_BYTES {
                    return Err(CoreError::FileTooLarge(format!(
                        "压缩包条目体积超出安全上限 ({} MB): {norm}",
                        MAX_ARCHIVE_ENTRY_BYTES / (1024 * 1024)
                    )));
                }
                entry_name = norm;
                mtime_secs = now_secs;
                payload = GzipPayload::Bytes(bytes.clone());
                present = true;
                modified = true;
            }
            ZipBatchOp::CopyFromLocal {
                src_path,
                entry_rel,
            } => {
                let norm = validate_gzip_flat_entry_name(entry_rel)?;
                let (_expected_size, mtime, _unix_mode) =
                    validate_copy_source(src_path, target_archive)?;
                entry_name = norm;
                mtime_secs = system_time_to_unix_secs(mtime).min(u64::from(u32::MAX)) as u32;
                payload = GzipPayload::LocalFile(src_path.clone());
                present = true;
                modified = true;
            }
            ZipBatchOp::CopyFromArchive {
                src_archive_path,
                src_entry_rel,
                src_password,
                dst_entry_rel,
            } => {
                let dst_norm = validate_gzip_flat_entry_name(dst_entry_rel)?;
                let bytes = read_batch_source_archive_bytes(
                    src_archive_path,
                    src_entry_rel,
                    src_password.as_deref(),
                )?;
                if bytes.len() as u64 > MAX_ARCHIVE_ENTRY_BYTES {
                    return Err(CoreError::FileTooLarge(format!(
                        "跨压缩包复制条目超出单条目安全上限 ({} MB): {dst_norm}",
                        MAX_ARCHIVE_ENTRY_BYTES / (1024 * 1024)
                    )));
                }
                entry_name = dst_norm;
                mtime_secs = now_secs;
                payload = GzipPayload::Bytes(bytes);
                present = true;
                modified = true;
            }
            ZipBatchOp::Rename { old_rel, new_rel } => {
                let old_norm = validate_gzip_flat_entry_name(old_rel)?;
                let new_norm = validate_gzip_flat_entry_name(new_rel)?;
                if !present || entry_name != old_norm {
                    return Err(CoreError::NotFound(format!(
                        "{archive_display}!/{old_norm}"
                    )));
                }
                if entry_name != new_norm {
                    entry_name = new_norm;
                    renamed = true;
                }
            }
            ZipBatchOp::Delete { entry_rel } => {
                let norm = validate_gzip_flat_entry_name(entry_rel)?;
                if present && entry_name == norm {
                    present = false;
                }
            }
            ZipBatchOp::CreateDir { entry_rel } => {
                return Err(CoreError::InvalidInput(format!(
                    "单文件 .gz 压缩包不支持创建目录 / Standalone .gz archive does not support directories: {entry_rel}"
                )));
            }
        }
    }

    if !present {
        return Err(CoreError::InvalidInput(format!(
            "单文件 .gz 压缩包必须保留一个有效文件载荷 / Standalone .gz archive must contain a single file payload: {archive_display}"
        )));
    }

    let parent = match target_archive.parent() {
        Some(p) if !p.as_os_str().is_empty() => {
            std::fs::create_dir_all(p)?;
            p
        }
        _ => Path::new("."),
    };

    #[cfg(any(unix, windows))]
    let existing_perms = if exists {
        std::fs::metadata(target_archive)
            .ok()
            .map(|m| m.permissions())
    } else {
        None
    };

    let (tmp_path, tmp_file) = allocate_sibling_temp(parent)?;

    let build_result: CoreResult<()> = (|| {
        let buf_writer = BufWriter::with_capacity(64 * 1024, tmp_file);
        let mut encoder: GzEncoder<BufWriter<File>> = GzBuilder::new()
            .filename(entry_name.as_bytes())
            .mtime(mtime_secs)
            .write(buf_writer, Compression::default());

        match &payload {
            GzipPayload::Bytes(data) => {
                encoder.write_all(data)?;
            }
            GzipPayload::LocalFile(src_path) => {
                let mut src_file = File::open(src_path)?;
                let mut buf = [0u8; 64 * 1024];
                let mut written = 0u64;
                loop {
                    let n = src_file.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    written = written.saturating_add(n as u64);
                    if written > MAX_ARCHIVE_ENTRY_BYTES {
                        return Err(CoreError::FileTooLarge(format!(
                            "源文件体积超出压缩包单条目上限 ({} MB): {}",
                            MAX_ARCHIVE_ENTRY_BYTES / (1024 * 1024),
                            clean_display_path(src_path)
                        )));
                    }
                    encoder.write_all(&buf[..n])?;
                }
            }
            GzipPayload::ExistingOriginal => {
                let src_file = File::open(target_archive)?;
                let mut decoder = GzDecoder::new(BufReader::with_capacity(64 * 1024, src_file));
                let mut buf = [0u8; 64 * 1024];
                let mut written = 0u64;
                loop {
                    let n = decoder.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    written = written.saturating_add(n as u64);
                    if written > MAX_ARCHIVE_ENTRY_BYTES {
                        return Err(CoreError::FileTooLarge(format!(
                            "GZIP 条目体积超出安全上限 ({} MB): {archive_display}",
                            MAX_ARCHIVE_ENTRY_BYTES / (1024 * 1024)
                        )));
                    }
                    encoder.write_all(&buf[..n])?;
                }
            }
        }

        let mut finished_buf = encoder
            .finish()
            .map_err(|e| CoreError::Internal(format!("完成 GZIP 压缩写入失败: {e}")))?;
        finished_buf.flush()?;
        let out_file = finished_buf
            .into_inner()
            .map_err(|e| CoreError::Io(e.into_error()))?;
        out_file.sync_all()?;
        drop(out_file);
        Ok(())
    })();

    if let Err(err) = build_result {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }

    let backup_path = commit_temp_archive_atomically(
        &tmp_path,
        target_archive,
        exists,
        create_bak,
        existing_perms,
    )?;

    let archive_size_bytes = std::fs::metadata(target_archive).map_or(0, |m| m.len());
    let (entries_updated, entries_added, entries_renamed, entries_preserved) = if !exists {
        (0, 1, 0, 0)
    } else if modified {
        (1, 0, 0, 0)
    } else if renamed && entry_name != orig_inner_name {
        (0, 0, 1, 0)
    } else {
        (0, 0, 0, 1)
    };

    Ok(ZipMutationReport {
        archive_path: archive_display,
        entries_written: entries_updated + entries_added,
        entries_updated,
        entries_added,
        entries_deleted: 0,
        entries_renamed,
        entries_preserved,
        total_entries: 1,
        archive_size_bytes,
        backup_path,
    })
}

/// Unified atomic archive batch write-back dispatcher supporting `.zip`/`.jar`/`.war`/`.apk`,
/// `.tar`, `.tar.gz`/`.tgz`, `.tar.xz`/`.txz`, `.7z`, and standalone `.gz` seamlessly.
///
/// Returns a clear [`CoreError::InvalidInput`] error for read-only archive formats such as
/// `.rar`, `.tar.bz2`, and `.tar.zst`.
pub fn apply_archive_batch_ops_any(
    target_archive: &Path,
    ops: &[ZipBatchOp],
    password: Option<&str>,
    create_bak: bool,
) -> CoreResult<ZipMutationReport> {
    validate_path(target_archive)?;
    let kind = target_archive
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(archive_kind_from_name);
    match kind {
        Some(ArchiveKind::Zip) => {
            apply_zip_batch_ops_with_password(target_archive, ops, password, create_bak)
        }
        Some(ArchiveKind::Tar | ArchiveKind::TarGz | ArchiveKind::TarXz) => {
            apply_tar_batch_ops(target_archive, ops, create_bak)
        }
        Some(ArchiveKind::SevenZ) => {
            apply_sevenz_batch_ops(target_archive, ops, password, create_bak)
        }
        Some(ArchiveKind::Gzip) => apply_gzip_batch_ops(target_archive, ops, create_bak),
        Some(ArchiveKind::Rar | ArchiveKind::TarBz2 | ArchiveKind::TarZst) => {
            Err(CoreError::InvalidInput(format!(
                "该压缩包格式为只读，原地写回目前支持 .zip/.jar/.war、.tar、.tar.gz/.tgz、.tar.xz/.txz、.7z 与 .gz / Archive format is read-only (in-place write-back supports .zip, .tar, .tar.gz/.tgz, .tar.xz/.txz, .7z, and .gz): {}",
                clean_display_path(target_archive)
            )))
        }
        None => Err(CoreError::InvalidInput(format!(
            "不支持的压缩包格式 / Unsupported archive format for in-place write-back: {}",
            clean_display_path(target_archive)
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::{read_archive_entry_bytes, ARCHIVE_ENCRYPTED_ERROR_TAG};

    fn make_temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cleardiff_zip_write_{tag}_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn create_sample_zip(path: &Path) {
        let file = File::create(path).unwrap();
        let mut writer = ZipWriter::new(file);
        let stored_opts = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Stored)
            .last_modified_time(zip::DateTime::from_date_and_time(2025, 5, 10, 12, 30, 0).unwrap());
        writer.start_file("keep_stored.bin", stored_opts).unwrap();
        writer.write_all(b"\x00\x01\x02\x03STORED_PAYLOAD").unwrap();

        let deflated_opts = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .last_modified_time(zip::DateTime::from_date_and_time(2025, 6, 15, 8, 0, 0).unwrap());
        writer.start_file("docs/readme.txt", deflated_opts).unwrap();
        writer.write_all(b"Original README content\n").unwrap();

        writer.start_file("obsolete.log", deflated_opts).unwrap();
        writer.write_all(b"old log line\n").unwrap();
        writer.finish().unwrap();
    }

    #[test]
    fn write_zip_entry_updates_existing_and_preserves_unmodified_compression_and_metadata() {
        let tmp = make_temp_dir("update");
        let zip_path = tmp.join("pkg.zip");
        create_sample_zip(&zip_path);

        // Prime thread-local ZIP read handle cache before writing back to verify cache invalidation.
        assert_eq!(
            read_archive_entry_bytes(&zip_path, "docs/readme.txt").unwrap(),
            b"Original README content\n"
        );

        let summary =
            write_zip_entry(&zip_path, "docs/readme.txt", b"Updated README v2\n").unwrap();
        assert_eq!(summary.entries_updated, 1);
        assert_eq!(summary.entries_added, 0);
        assert_eq!(summary.entries_deleted, 0);
        assert_eq!(summary.entries_preserved, 2);
        assert_eq!(summary.total_entries, 3);
        assert!(summary.archive_size_bytes > 0);

        // Updated entry reflects new content
        assert_eq!(
            read_archive_entry_bytes(&zip_path, "docs/readme.txt").unwrap(),
            b"Updated README v2\n"
        );
        // Untouched entry preserved verbatim (bytes, compression method Stored, and timestamp)
        let f = File::open(&zip_path).unwrap();
        let mut arch = ZipArchive::new(f).unwrap();
        let stored = arch.by_name("keep_stored.bin").unwrap();
        assert_eq!(stored.compression(), CompressionMethod::Stored);
        let dt = stored.last_modified().unwrap();
        assert_eq!((dt.year(), dt.month(), dt.day()), (2025, 5, 10));
        drop(stored);
        drop(arch);
        assert_eq!(
            read_archive_entry_bytes(&zip_path, "keep_stored.bin").unwrap(),
            b"\x00\x01\x02\x03STORED_PAYLOAD"
        );

        // Verify no leftover temp files
        let leftovers: Vec<_> = std::fs::read_dir(&tmp)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(".cleardiff-zip-"))
            .collect();
        assert!(leftovers.is_empty());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn write_add_copy_and_delete_entries_work_atomically() {
        let tmp = make_temp_dir("crud");
        let zip_path = tmp.join("bundle.zip");
        create_sample_zip(&zip_path);

        // Add new entry
        let add_sum = write_zip_entry(&zip_path, "nested/added.txt", b"brand new").unwrap();
        assert_eq!(add_sum.entries_added, 1);
        assert_eq!(add_sum.entries_updated, 0);
        assert_eq!(add_sum.total_entries, 4);
        assert_eq!(
            read_archive_entry_bytes(&zip_path, "nested/added.txt").unwrap(),
            b"brand new"
        );

        // Copy local file into ZIP
        let local_src = tmp.join("config.json");
        std::fs::write(&local_src, br#"{"env":"prod"}"#).unwrap();
        let copy_sum = copy_file_into_zip(&local_src, &zip_path, "cfg/config.json").unwrap();
        assert_eq!(copy_sum.entries_added, 1);
        assert_eq!(copy_sum.total_entries, 5);
        assert_eq!(
            read_archive_entry_bytes(&zip_path, "cfg/config.json").unwrap(),
            br#"{"env":"prod"}"#
        );

        // Delete existing entry
        let del_sum = delete_zip_entry(&zip_path, "obsolete.log").unwrap();
        assert_eq!(del_sum.entries_deleted, 1);
        assert_eq!(del_sum.total_entries, 4);
        assert!(read_archive_entry_bytes(&zip_path, "obsolete.log").is_err());

        // Deleting missing entry fails with NotFound without corrupting archive
        let missing_err = delete_zip_entry(&zip_path, "does_not_exist.txt").unwrap_err();
        assert!(matches!(missing_err, CoreError::NotFound(_)));
        assert_eq!(
            read_archive_entry_bytes(&zip_path, "nested/added.txt").unwrap(),
            b"brand new"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn apply_zip_mutations_performs_atomic_batch_rebuild() {
        let tmp = make_temp_dir("batch");
        let zip_path = tmp.join("release.zip");
        create_sample_zip(&zip_path);

        let extra_src = tmp.join("notes.md");
        std::fs::write(&extra_src, b"# Release Notes\n").unwrap();

        let summary = apply_zip_mutations(
            &zip_path,
            &[
                ArchiveMutation::WriteBytes {
                    inner_path: "docs/readme.txt".into(),
                    data: b"v3 readme".to_vec(),
                },
                ArchiveMutation::CopyFile {
                    inner_path: "docs/notes.md".into(),
                    src_path: extra_src,
                },
                ArchiveMutation::Delete {
                    inner_path: "obsolete.log".into(),
                },
                ArchiveMutation::WriteBytes {
                    inner_path: "temp.txt".into(),
                    data: b"transient".to_vec(),
                },
                ArchiveMutation::Delete {
                    inner_path: "temp.txt".into(),
                },
            ],
        )
        .unwrap();

        assert_eq!(summary.entries_updated, 1);
        assert_eq!(summary.entries_added, 1);
        assert_eq!(summary.entries_deleted, 1);
        assert_eq!(summary.entries_preserved, 1);
        assert_eq!(summary.total_entries, 3);
        assert_eq!(
            read_archive_entry_bytes(&zip_path, "docs/readme.txt").unwrap(),
            b"v3 readme"
        );
        assert_eq!(
            read_archive_entry_bytes(&zip_path, "docs/notes.md").unwrap(),
            b"# Release Notes\n"
        );
        assert!(read_archive_entry_bytes(&zip_path, "obsolete.log").is_err());
        assert!(read_archive_entry_bytes(&zip_path, "temp.txt").is_err());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn rejects_zip_slip_control_chars_non_zip_and_self_copy() {
        let tmp = make_temp_dir("security");
        let zip_path = tmp.join("secure.zip");
        create_sample_zip(&zip_path);

        for bad in [
            "../escape.txt",
            "a/../../escape.txt",
            "/etc/passwd",
            "\\Windows\\win.ini",
            "C:/secret.txt",
            "bad\0name.txt",
            "bad\nname.txt",
            "",
        ] {
            assert!(
                write_zip_entry(&zip_path, bad, b"x").is_err(),
                "expected rejection for inner path: {bad:?}"
            );
            assert!(
                delete_zip_entry(&zip_path, bad).is_err(),
                "expected delete rejection for inner path: {bad:?}"
            );
        }

        // Reject copying the archive into itself
        assert!(copy_file_into_zip(&zip_path, &zip_path, "self.zip").is_err());

        // Reject unsupported archive format (.tar)
        let tar_path = tmp.join("not_a_zip.tar");
        assert!(write_zip_entry(&tar_path, "a.txt", b"hi").is_err());

        // Verify original archive stayed completely intact
        assert_eq!(
            read_archive_entry_bytes(&zip_path, "docs/readme.txt").unwrap(),
            b"Original README content\n"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn rename_zip_entry_preserves_compression_renames_subtrees_and_rejects_collisions() {
        let tmp = make_temp_dir("rename");
        let zip_path = tmp.join("rename_test.zip");
        create_sample_zip(&zip_path);

        // Rename single Stored file -> verify compression method, timestamp, and content preserved
        let sum = rename_zip_entry(&zip_path, "keep_stored.bin", "assets/kept.bin").unwrap();
        assert_eq!(sum.entries_updated, 1);
        assert_eq!(sum.entries_preserved, 2);
        assert_eq!(sum.total_entries, 3);
        assert!(read_archive_entry_bytes(&zip_path, "keep_stored.bin").is_err());
        assert_eq!(
            read_archive_entry_bytes(&zip_path, "assets/kept.bin").unwrap(),
            b"\x00\x01\x02\x03STORED_PAYLOAD"
        );
        {
            let f = File::open(&zip_path).unwrap();
            let mut arch = ZipArchive::new(f).unwrap();
            let entry = arch.by_name("assets/kept.bin").unwrap();
            assert_eq!(entry.compression(), CompressionMethod::Stored);
        }

        // Rename directory prefix subtree (`docs` -> `manual`)
        let dir_sum = rename_zip_entry(&zip_path, "docs", "manual").unwrap();
        assert_eq!(dir_sum.entries_updated, 1);
        assert_eq!(
            read_archive_entry_bytes(&zip_path, "manual/readme.txt").unwrap(),
            b"Original README content\n"
        );
        assert!(read_archive_entry_bytes(&zip_path, "docs/readme.txt").is_err());

        // Reject destination collision, missing source, and self-descendant move
        assert!(rename_zip_entry(&zip_path, "obsolete.log", "manual/readme.txt").is_err());
        assert!(matches!(
            rename_zip_entry(&zip_path, "nonexistent.txt", "new.txt"),
            Err(CoreError::NotFound(_))
        ));
        assert!(rename_zip_entry(&zip_path, "manual", "manual/sub").is_err());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn apply_zip_batch_ops_combines_archive_to_archive_copy_rename_delete_and_bak() {
        let tmp = make_temp_dir("batch_v19");
        let left_zip = tmp.join("left.zip");
        let right_zip = tmp.join("right.zip");
        create_sample_zip(&right_zip);

        // Build source ZIP with an encrypted entry and a normal entry
        {
            let file = File::create(&left_zip).unwrap();
            let mut writer = ZipWriter::new(file);
            let opts = SimpleFileOptions::default();
            writer.start_file("from_left/hello.txt", opts).unwrap();
            writer.write_all(b"LEFT_ZIP_CONTENT").unwrap();
            let enc_opts = SimpleFileOptions::default()
                .compression_method(CompressionMethod::Deflated)
                .with_aes_encryption(zip::AesMode::Aes256, "pass123");
            writer.start_file("secret/key.txt", enc_opts).unwrap();
            writer.write_all(b"SECRET_FROM_LEFT").unwrap();
            writer.finish().unwrap();
        }

        // Build a local file to copy in as well
        let local_file = tmp.join("local.json");
        std::fs::write(&local_file, br#"{"v":19}"#).unwrap();

        let original_right_bytes = std::fs::read(&right_zip).unwrap();

        let report = apply_zip_batch_ops(
            &right_zip,
            &[
                ZipBatchOp::Rename {
                    old_rel: "docs".into(),
                    new_rel: "manual".into(),
                },
                ZipBatchOp::WriteBytes {
                    entry_rel: "inline/new.txt".into(),
                    bytes: b"written bytes".to_vec(),
                },
                ZipBatchOp::CopyFromLocal {
                    src_path: local_file,
                    entry_rel: "cfg/local.json".into(),
                },
                ZipBatchOp::CopyFromArchive {
                    src_archive_path: left_zip.clone(),
                    src_entry_rel: "from_left/hello.txt".into(),
                    src_password: None,
                    dst_entry_rel: "imported/hello.txt".into(),
                },
                ZipBatchOp::CopyFromArchive {
                    src_archive_path: left_zip,
                    src_entry_rel: "secret/key.txt".into(),
                    src_password: Some("pass123".into()),
                    dst_entry_rel: "imported/key.txt".into(),
                },
                ZipBatchOp::Delete {
                    entry_rel: "obsolete.log".into(),
                },
            ],
            true,
        )
        .unwrap();

        assert_eq!(report.entries_preserved, 1); // keep_stored.bin
        assert_eq!(report.entries_renamed, 1); // docs/readme.txt -> manual/readme.txt
        assert_eq!(report.entries_deleted, 1); // obsolete.log
        assert_eq!(report.entries_added, 4); // inline/new.txt, cfg/local.json, imported/hello.txt, imported/key.txt
        assert_eq!(report.entries_updated, 0);
        assert_eq!(report.total_entries, 6);
        assert!(report.backup_path.is_some());

        // Verify .bak preserves exact original archive bytes
        let bak_path = PathBuf::from(report.backup_path.as_ref().unwrap());
        assert_eq!(std::fs::read(&bak_path).unwrap(), original_right_bytes);

        // Verify contents and untouched Stored compression preserved
        assert_eq!(
            read_archive_entry_bytes(&right_zip, "manual/readme.txt").unwrap(),
            b"Original README content\n"
        );
        assert_eq!(
            read_archive_entry_bytes(&right_zip, "imported/hello.txt").unwrap(),
            b"LEFT_ZIP_CONTENT"
        );
        assert_eq!(
            read_archive_entry_bytes(&right_zip, "imported/key.txt").unwrap(),
            b"SECRET_FROM_LEFT"
        );
        assert_eq!(
            read_archive_entry_bytes(&right_zip, "cfg/local.json").unwrap(),
            br#"{"v":19}"#
        );
        assert_eq!(
            read_archive_entry_bytes(&right_zip, "inline/new.txt").unwrap(),
            b"written bytes"
        );
        assert!(read_archive_entry_bytes(&right_zip, "obsolete.log").is_err());
        {
            let f = File::open(&right_zip).unwrap();
            let mut arch = ZipArchive::new(f).unwrap();
            let kept = arch.by_name("keep_stored.bin").unwrap();
            assert_eq!(kept.compression(), CompressionMethod::Stored);
        }

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn encrypted_zip_batch_write_back_round_trips_and_guards_wrong_or_missing_password() {
        let tmp = make_temp_dir("enc_zip_v110");
        let enc_zip = tmp.join("vault.zip");
        let local_secret = tmp.join("local.key");
        std::fs::write(&local_secret, b"LOCAL_AES_KEY_MATERIAL").unwrap();

        // 1. Create a brand-new AES-256 encrypted ZIP archive
        let create_rep = apply_zip_batch_ops_with_password(
            &enc_zip,
            &[
                ZipBatchOp::WriteBytes {
                    entry_rel: "keep/secret.txt".into(),
                    bytes: b"ORIGINAL_SECRET_V1".to_vec(),
                },
                ZipBatchOp::WriteBytes {
                    entry_rel: "docs/note.txt".into(),
                    bytes: b"TO_BE_RENAMED".to_vec(),
                },
                ZipBatchOp::WriteBytes {
                    entry_rel: "drop.tmp".into(),
                    bytes: b"obsolete".to_vec(),
                },
            ],
            Some("vault-pw-110!"),
            false,
        )
        .unwrap();
        assert_eq!(create_rep.entries_added, 3);
        assert_eq!(create_rep.total_entries, 3);

        // Must NOT be readable without password or with wrong password
        let err_no_pw = read_archive_entry_bytes(&enc_zip, "keep/secret.txt").unwrap_err();
        assert!(
            err_no_pw.to_string().contains(ARCHIVE_ENCRYPTED_ERROR_TAG),
            "got: {err_no_pw}"
        );
        let err_bad_pw = read_archive_entry_bytes_with_password(
            &enc_zip,
            "keep/secret.txt",
            Some("wrong-password"),
        )
        .unwrap_err();
        assert!(
            err_bad_pw.to_string().contains(ARCHIVE_ENCRYPTED_ERROR_TAG),
            "got: {err_bad_pw}"
        );

        let before_bytes = std::fs::read(&enc_zip).unwrap();

        // Modifying encrypted ZIP with missing or wrong password must fail cleanly without corruption
        let write_no_pw = apply_zip_batch_ops_with_password(
            &enc_zip,
            &[ZipBatchOp::WriteBytes {
                entry_rel: "extra.txt".into(),
                bytes: b"nope".to_vec(),
            }],
            None,
            false,
        )
        .unwrap_err();
        assert!(
            write_no_pw.to_string().contains(ARCHIVE_ENCRYPTED_ERROR_TAG),
            "got: {write_no_pw}"
        );
        let write_bad_pw = apply_zip_batch_ops_with_password(
            &enc_zip,
            &[ZipBatchOp::WriteBytes {
                entry_rel: "extra.txt".into(),
                bytes: b"nope".to_vec(),
            }],
            Some("wrong-password"),
            false,
        )
        .unwrap_err();
        assert!(
            write_bad_pw
                .to_string()
                .contains(ARCHIVE_ENCRYPTED_ERROR_TAG),
            "got: {write_bad_pw}"
        );
        assert_eq!(std::fs::read(&enc_zip).unwrap(), before_bytes);

        // 2. Mutate encrypted ZIP with correct password: preserve + rename + update + copy + delete + bak
        let mod_rep = apply_zip_batch_ops_with_password(
            &enc_zip,
            &[
                ZipBatchOp::Rename {
                    old_rel: "docs".into(),
                    new_rel: "manual".into(),
                },
                ZipBatchOp::CopyFromLocal {
                    src_path: local_secret,
                    entry_rel: "keys/local.key".into(),
                },
                ZipBatchOp::WriteBytes {
                    entry_rel: "added.txt".into(),
                    bytes: b"BRAND_NEW_SECRET".to_vec(),
                },
                ZipBatchOp::Delete {
                    entry_rel: "drop.tmp".into(),
                },
            ],
            Some("vault-pw-110!"),
            true,
        )
        .unwrap();
        assert_eq!(mod_rep.entries_preserved, 1);
        assert_eq!(mod_rep.entries_renamed, 1);
        assert_eq!(mod_rep.entries_added, 2);
        assert_eq!(mod_rep.entries_deleted, 1);
        assert_eq!(mod_rep.total_entries, 4);
        assert!(mod_rep.backup_path.is_some());
        assert_eq!(
            std::fs::read(mod_rep.backup_path.as_ref().unwrap()).unwrap(),
            before_bytes
        );

        // Every single surviving & new entry must remain AES-256 encrypted and decrypt cleanly!
        for (entry, expected) in [
            ("keep/secret.txt", b"ORIGINAL_SECRET_V1".as_slice()),
            ("manual/note.txt", b"TO_BE_RENAMED".as_slice()),
            ("keys/local.key", b"LOCAL_AES_KEY_MATERIAL".as_slice()),
            ("added.txt", b"BRAND_NEW_SECRET".as_slice()),
        ] {
            assert!(
                read_archive_entry_bytes(&enc_zip, entry)
                    .unwrap_err()
                    .to_string()
                    .contains(ARCHIVE_ENCRYPTED_ERROR_TAG),
                "entry {entry} must remain encrypted"
            );
            assert_eq!(
                read_archive_entry_bytes_with_password(&enc_zip, entry, Some("vault-pw-110!"))
                    .unwrap(),
                expected
            );
        }
        assert!(
            read_archive_entry_bytes_with_password(&enc_zip, "drop.tmp", Some("vault-pw-110!"))
                .is_err()
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn tar_and_tar_gz_batch_write_back_supports_full_mutations_and_bak() {
        let tmp = make_temp_dir("tar_v110");
        let src_zip = tmp.join("source.zip");
        create_sample_zip(&src_zip);
        let local_cfg = tmp.join("settings.toml");
        std::fs::write(&local_cfg, b"mode = \"strict\"\n").unwrap();

        for name in ["bundle.tar", "bundle.tar.gz", "bundle.tgz"] {
            let tar_path = tmp.join(name);

            // Create initial archive via batch ops
            let init = apply_tar_batch_ops(
                &tar_path,
                &[
                    ZipBatchOp::WriteBytes {
                        entry_rel: "keep.txt".into(),
                        bytes: b"untouched tar data".to_vec(),
                    },
                    ZipBatchOp::WriteBytes {
                        entry_rel: "docs/guide.md".into(),
                        bytes: b"# Guide v1\n".to_vec(),
                    },
                    ZipBatchOp::WriteBytes {
                        entry_rel: "remove_me.log".into(),
                        bytes: b"old log".to_vec(),
                    },
                ],
                false,
            )
            .unwrap();
            assert_eq!(init.entries_added, 3);
            assert_eq!(init.total_entries, 3);
            let orig_bytes = std::fs::read(&tar_path).unwrap();

            // Mutate existing archive: update, copy local, copy from ZIP, create dir, rename, delete + .bak
            let rep = apply_tar_batch_ops(
                &tar_path,
                &[
                    ZipBatchOp::WriteBytes {
                        entry_rel: "docs/guide.md".into(),
                        bytes: b"# Guide v2\n".to_vec(),
                    },
                    ZipBatchOp::Rename {
                        old_rel: "docs".into(),
                        new_rel: "manual".into(),
                    },
                    ZipBatchOp::CopyFromLocal {
                        src_path: local_cfg.clone(),
                        entry_rel: "cfg/settings.toml".into(),
                    },
                    ZipBatchOp::CopyFromArchive {
                        src_archive_path: src_zip.clone(),
                        src_entry_rel: "docs/readme.txt".into(),
                        src_password: None,
                        dst_entry_rel: "imported/readme.txt".into(),
                    },
                    ZipBatchOp::CreateDir {
                        entry_rel: "empty_dir".into(),
                    },
                    ZipBatchOp::Delete {
                        entry_rel: "remove_me.log".into(),
                    },
                ],
                true,
            )
            .unwrap();

            assert_eq!(rep.entries_preserved, 1); // keep.txt
            assert_eq!(rep.entries_updated, 1); // docs/guide.md -> manual/guide.md (updated)
            assert_eq!(rep.entries_added, 3); // cfg/settings.toml, imported/readme.txt, empty_dir
            assert_eq!(rep.entries_deleted, 1); // remove_me.log
            assert_eq!(rep.total_entries, 5);
            assert_eq!(
                std::fs::read(rep.backup_path.as_ref().unwrap()).unwrap(),
                orig_bytes
            );

            assert_eq!(
                read_archive_entry_bytes(&tar_path, "keep.txt").unwrap(),
                b"untouched tar data"
            );
            assert_eq!(
                read_archive_entry_bytes(&tar_path, "manual/guide.md").unwrap(),
                b"# Guide v2\n"
            );
            assert_eq!(
                read_archive_entry_bytes(&tar_path, "cfg/settings.toml").unwrap(),
                b"mode = \"strict\"\n"
            );
            assert_eq!(
                read_archive_entry_bytes(&tar_path, "imported/readme.txt").unwrap(),
                b"Original README content\n"
            );
            assert!(read_archive_entry_bytes(&tar_path, "remove_me.log").is_err());

            // Zip-Slip path must fail without modifying archive
            let snapshot = std::fs::read(&tar_path).unwrap();
            assert!(apply_tar_batch_ops(
                &tar_path,
                &[ZipBatchOp::WriteBytes {
                    entry_rel: "../escape.txt".into(),
                    bytes: b"bad".to_vec(),
                }],
                false,
            )
            .is_err());
            assert_eq!(std::fs::read(&tar_path).unwrap(), snapshot);
        }

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn sevenz_batch_write_back_plain_and_encrypted_round_trips_cleanly() {
        let tmp = make_temp_dir("sevenz_v110");
        let src_zip = tmp.join("source.zip");
        create_sample_zip(&src_zip);
        let local_file = tmp.join("payload.bin");
        std::fs::write(&local_file, b"\x00\x11\x22\x33\x44").unwrap();

        // 1. Plaintext 7z: build initial archive, then batch-mutate with .bak
        let plain_7z = tmp.join("pack.7z");
        let init_rep = apply_sevenz_batch_ops(
            &plain_7z,
            &[
                ZipBatchOp::WriteBytes {
                    entry_rel: "keep.txt".into(),
                    bytes: b"preserved-7z".to_vec(),
                },
                ZipBatchOp::WriteBytes {
                    entry_rel: "old/a.txt".into(),
                    bytes: b"alpha".to_vec(),
                },
                ZipBatchOp::WriteBytes {
                    entry_rel: "trash.txt".into(),
                    bytes: b"delete-me".to_vec(),
                },
            ],
            None,
            false,
        )
        .unwrap();
        assert_eq!(init_rep.entries_added, 3);
        let orig_plain = std::fs::read(&plain_7z).unwrap();

        let mod_rep = apply_sevenz_batch_ops(
            &plain_7z,
            &[
                ZipBatchOp::Rename {
                    old_rel: "old".into(),
                    new_rel: "renamed".into(),
                },
                ZipBatchOp::WriteBytes {
                    entry_rel: "empty.txt".into(),
                    bytes: Vec::new(),
                },
                ZipBatchOp::CopyFromLocal {
                    src_path: local_file.clone(),
                    entry_rel: "bin/payload.bin".into(),
                },
                ZipBatchOp::CopyFromArchive {
                    src_archive_path: src_zip,
                    src_entry_rel: "keep_stored.bin".into(),
                    src_password: None,
                    dst_entry_rel: "imported/stored.bin".into(),
                },
                ZipBatchOp::Delete {
                    entry_rel: "trash.txt".into(),
                },
            ],
            None,
            true,
        )
        .unwrap();
        assert_eq!(mod_rep.entries_preserved, 1);
        assert_eq!(mod_rep.entries_renamed, 1);
        assert_eq!(mod_rep.entries_added, 3);
        assert_eq!(mod_rep.entries_deleted, 1);
        assert_eq!(mod_rep.total_entries, 5);
        assert_eq!(
            std::fs::read(mod_rep.backup_path.as_ref().unwrap()).unwrap(),
            orig_plain
        );

        assert_eq!(
            read_archive_entry_bytes(&plain_7z, "keep.txt").unwrap(),
            b"preserved-7z"
        );
        assert_eq!(
            read_archive_entry_bytes(&plain_7z, "renamed/a.txt").unwrap(),
            b"alpha"
        );
        assert_eq!(
            read_archive_entry_bytes(&plain_7z, "empty.txt").unwrap(),
            b""
        );
        assert_eq!(
            read_archive_entry_bytes(&plain_7z, "bin/payload.bin").unwrap(),
            b"\x00\x11\x22\x33\x44"
        );
        assert_eq!(
            read_archive_entry_bytes(&plain_7z, "imported/stored.bin").unwrap(),
            b"\x00\x01\x02\x03STORED_PAYLOAD"
        );
        assert!(read_archive_entry_bytes(&plain_7z, "trash.txt").is_err());

        // 2. AES-256 encrypted 7z write-back & round-trip
        let enc_7z = tmp.join("secret.7z");
        apply_sevenz_batch_ops(
            &enc_7z,
            &[ZipBatchOp::WriteBytes {
                entry_rel: "vault/token.txt".into(),
                bytes: b"7Z_SECRET_V1".to_vec(),
            }],
            Some("7z-pass-110!"),
            false,
        )
        .unwrap();

        // Missing or wrong password must fail with ARCHIVE_ENCRYPTED_ERROR_TAG
        assert!(read_archive_entry_bytes(&enc_7z, "vault/token.txt")
            .unwrap_err()
            .to_string()
            .contains(ARCHIVE_ENCRYPTED_ERROR_TAG));
        assert!(apply_sevenz_batch_ops(
            &enc_7z,
            &[ZipBatchOp::WriteBytes {
                entry_rel: "vault/extra.txt".into(),
                bytes: b"nope".to_vec(),
            }],
            Some("wrong-7z-pw"),
            false,
        )
        .unwrap_err()
        .to_string()
        .contains(ARCHIVE_ENCRYPTED_ERROR_TAG));

        // Correct password updates & appends cleanly
        let enc_mod = apply_sevenz_batch_ops(
            &enc_7z,
            &[ZipBatchOp::WriteBytes {
                entry_rel: "vault/extra.txt".into(),
                bytes: b"7Z_SECRET_V2".to_vec(),
            }],
            Some("7z-pass-110!"),
            false,
        )
        .unwrap();
        assert_eq!(enc_mod.entries_preserved, 1);
        assert_eq!(enc_mod.entries_added, 1);
        assert_eq!(
            read_archive_entry_bytes_with_password(&enc_7z, "vault/token.txt", Some("7z-pass-110!"))
                .unwrap(),
            b"7Z_SECRET_V1"
        );
        assert_eq!(
            read_archive_entry_bytes_with_password(&enc_7z, "vault/extra.txt", Some("7z-pass-110!"))
                .unwrap(),
            b"7Z_SECRET_V2"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn apply_archive_batch_ops_any_dispatches_supported_and_rejects_readonly_formats() {
        let tmp = make_temp_dir("any_v110");
        let ops = [ZipBatchOp::WriteBytes {
            entry_rel: "hello.txt".into(),
            bytes: b"unified dispatch".to_vec(),
        }];

        for (fname, pw) in [
            ("a.zip", None),
            ("b.jar", Some("jar-pw")),
            ("c.tar", None),
            ("d.tar.gz", None),
            ("e.tgz", None),
            ("f.7z", Some("7z-pw")),
            ("g.tar.xz", None),
            ("h.txz", None),
            ("i.gz", None),
        ] {
            let p = tmp.join(fname);
            let rep = apply_archive_batch_ops_any(&p, &ops, pw, false).unwrap();
            assert_eq!(rep.entries_added, 1, "failed for {fname}");
            assert_eq!(
                read_archive_entry_bytes_with_password(&p, "hello.txt", pw).unwrap(),
                b"unified dispatch",
                "round-trip failed for {fname}"
            );
        }

        for ro_name in ["ro.rar", "ro.tar.bz2", "ro.tar.zst", "unknown.txt"] {
            let err = apply_archive_batch_ops_any(&tmp.join(ro_name), &ops, None, false)
                .unwrap_err();
            assert!(
                matches!(err, CoreError::InvalidInput(_)),
                "expected InvalidInput for {ro_name}, got: {err:?}"
            );
        }

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn tar_xz_and_txz_atomic_batch_write_back_round_trips_and_creates_bak() {
        let tmp = make_temp_dir("tar_xz_v112");
        let src_zip = tmp.join("source.zip");
        create_sample_zip(&src_zip);
        let local_file = tmp.join("notes.txt");
        std::fs::write(&local_file, b"local xz payload\n").unwrap();

        for name in ["release.tar.xz", "release.txz"] {
            let xz_path = tmp.join(name);

            // 1. Create initial .tar.xz / .txz via apply_tar_batch_ops
            let init = apply_tar_batch_ops(
                &xz_path,
                &[
                    ZipBatchOp::WriteBytes {
                        entry_rel: "keep.txt".into(),
                        bytes: b"untouched xz data".to_vec(),
                    },
                    ZipBatchOp::WriteBytes {
                        entry_rel: "docs/readme.md".into(),
                        bytes: b"# v1\n".to_vec(),
                    },
                    ZipBatchOp::WriteBytes {
                        entry_rel: "drop.log".into(),
                        bytes: b"obsolete".to_vec(),
                    },
                ],
                false,
            )
            .unwrap();
            assert_eq!(init.entries_added, 3);
            assert_eq!(init.total_entries, 3);
            let orig_bytes = std::fs::read(&xz_path).unwrap();
            // Verify real XZ magic header (`\xfd7zXZ\x00`)
            assert_eq!(&orig_bytes[..6], b"\xfd7zXZ\x00");

            // 2. Atomic batch mutation via unified dispatcher with .bak backup
            let rep = apply_archive_batch_ops_any(
                &xz_path,
                &[
                    ZipBatchOp::WriteBytes {
                        entry_rel: "docs/readme.md".into(),
                        bytes: b"# v2 updated\n".to_vec(),
                    },
                    ZipBatchOp::Rename {
                        old_rel: "docs".into(),
                        new_rel: "manual".into(),
                    },
                    ZipBatchOp::CopyFromLocal {
                        src_path: local_file.clone(),
                        entry_rel: "extra/notes.txt".into(),
                    },
                    ZipBatchOp::CopyFromArchive {
                        src_archive_path: src_zip.clone(),
                        src_entry_rel: "docs/readme.txt".into(),
                        src_password: None,
                        dst_entry_rel: "imported/readme.txt".into(),
                    },
                    ZipBatchOp::CreateDir {
                        entry_rel: "empty_dir".into(),
                    },
                    ZipBatchOp::Delete {
                        entry_rel: "drop.log".into(),
                    },
                ],
                None,
                true,
            )
            .unwrap();

            assert_eq!(rep.entries_preserved, 1);
            assert_eq!(rep.entries_updated, 1);
            assert_eq!(rep.entries_added, 3);
            assert_eq!(rep.entries_deleted, 1);
            assert_eq!(rep.total_entries, 5);
            assert_eq!(
                std::fs::read(rep.backup_path.as_ref().unwrap()).unwrap(),
                orig_bytes
            );

            assert_eq!(
                read_archive_entry_bytes(&xz_path, "keep.txt").unwrap(),
                b"untouched xz data"
            );
            assert_eq!(
                read_archive_entry_bytes(&xz_path, "manual/readme.md").unwrap(),
                b"# v2 updated\n"
            );
            assert_eq!(
                read_archive_entry_bytes(&xz_path, "extra/notes.txt").unwrap(),
                b"local xz payload\n"
            );
            assert_eq!(
                read_archive_entry_bytes(&xz_path, "imported/readme.txt").unwrap(),
                b"Original README content\n"
            );
            assert!(read_archive_entry_bytes(&xz_path, "drop.log").is_err());

            // Zip-Slip path rejected without altering archive bytes
            let snap = std::fs::read(&xz_path).unwrap();
            assert!(apply_tar_batch_ops(
                &xz_path,
                &[ZipBatchOp::WriteBytes {
                    entry_rel: "../escape.txt".into(),
                    bytes: b"bad".to_vec(),
                }],
                false,
            )
            .is_err());
            assert_eq!(std::fs::read(&xz_path).unwrap(), snap);
        }

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn gzip_atomic_write_back_round_trips_updates_renames_and_creates_bak() {
        let tmp = make_temp_dir("gzip_v113");
        let gz_path = tmp.join("payload.txt.gz");
        let src_zip = tmp.join("source.zip");
        create_sample_zip(&src_zip);
        let local_file = tmp.join("local.log");
        std::fs::write(&local_file, b"local gzip payload v3\n").unwrap();

        // 1. Create initial .gz atomically via apply_gzip_batch_ops
        let created = apply_gzip_batch_ops(
            &gz_path,
            &[ZipBatchOp::WriteBytes {
                entry_rel: "payload.txt".into(),
                bytes: b"initial gzip body v1\n".to_vec(),
            }],
            false,
        )
        .unwrap();
        assert_eq!(created.entries_added, 1);
        assert_eq!(created.entries_updated, 0);
        assert_eq!(created.entries_written, 1);
        assert_eq!(created.total_entries, 1);
        assert!(created.backup_path.is_none());

        let v1_raw = std::fs::read(&gz_path).unwrap();
        assert_eq!(&v1_raw[..2], b"\x1f\x8b");
        assert_eq!(
            read_archive_entry_bytes(&gz_path, "payload.txt").unwrap(),
            b"initial gzip body v1\n"
        );

        // 2. Update via unified apply_archive_batch_ops_any with .bak backup
        let updated = apply_archive_batch_ops_any(
            &gz_path,
            &[ZipBatchOp::WriteBytes {
                entry_rel: "payload.txt".into(),
                bytes: b"updated gzip body v2\n".to_vec(),
            }],
            None,
            true,
        )
        .unwrap();
        assert_eq!(updated.entries_updated, 1);
        assert_eq!(updated.entries_added, 0);
        assert_eq!(updated.total_entries, 1);
        assert_eq!(
            std::fs::read(updated.backup_path.as_ref().unwrap()).unwrap(),
            v1_raw
        );
        assert_eq!(
            read_archive_entry_bytes(&gz_path, "payload.txt").unwrap(),
            b"updated gzip body v2\n"
        );

        // 3. Header rename preserves compressed payload cleanly
        let renamed = apply_gzip_batch_ops(
            &gz_path,
            &[ZipBatchOp::Rename {
                old_rel: "payload.txt".into(),
                new_rel: "renamed.txt".into(),
            }],
            false,
        )
        .unwrap();
        assert_eq!(renamed.entries_renamed, 1);
        assert_eq!(renamed.entries_written, 0);
        assert_eq!(
            read_archive_entry_bytes(&gz_path, "renamed.txt").unwrap(),
            b"updated gzip body v2\n"
        );

        // 4. CopyFromLocal and CopyFromArchive overwrite atomically
        let from_local = apply_gzip_batch_ops(
            &gz_path,
            &[ZipBatchOp::CopyFromLocal {
                src_path: local_file,
                entry_rel: "local.log".into(),
            }],
            false,
        )
        .unwrap();
        assert_eq!(from_local.entries_updated, 1);
        assert_eq!(
            read_archive_entry_bytes(&gz_path, "local.log").unwrap(),
            b"local gzip payload v3\n"
        );

        let from_arch = apply_gzip_batch_ops(
            &gz_path,
            &[ZipBatchOp::CopyFromArchive {
                src_archive_path: src_zip,
                src_entry_rel: "docs/readme.txt".into(),
                src_password: None,
                dst_entry_rel: "readme.txt".into(),
            }],
            false,
        )
        .unwrap();
        assert_eq!(from_arch.entries_updated, 1);
        assert_eq!(
            read_archive_entry_bytes(&gz_path, "readme.txt").unwrap(),
            b"Original README content\n"
        );

        // 5. Invalid ops (nested subpath, CreateDir, traversal, empty delete) roll back without altering bytes
        let snap = std::fs::read(&gz_path).unwrap();
        assert!(apply_gzip_batch_ops(
            &gz_path,
            &[ZipBatchOp::WriteBytes {
                entry_rel: "sub/nested.txt".into(),
                bytes: b"nope".to_vec(),
            }],
            false,
        )
        .is_err());
        assert!(apply_gzip_batch_ops(
            &gz_path,
            &[ZipBatchOp::CreateDir {
                entry_rel: "dir".into(),
            }],
            false,
        )
        .is_err());
        assert!(apply_gzip_batch_ops(
            &gz_path,
            &[ZipBatchOp::Delete {
                entry_rel: "readme.txt".into(),
            }],
            false,
        )
        .is_err());
        assert_eq!(std::fs::read(&gz_path).unwrap(), snap);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
