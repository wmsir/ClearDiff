//! Atomic in-place write-back engine for ZIP family archives (`.zip`, `.jar`, `.war`, `.apk`, etc.).
//!
//! Unmodified entries are streamed verbatim with [`zip::ZipWriter::raw_copy_file`] so original
//! compression ratios, CRC32 checksums, timestamps, and Unix permissions are preserved without
//! re-compressing untouched files. The rebuilt archive is written to a unique sibling temporary
//! file, `fsync`'d, closed, and atomically renamed over the target with automatic rollback on error.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use chrono::{Datelike, Local, Timelike};
use cleardiff_core::{
    archive_kind_from_name, clean_display_path, validate_path, ArchiveKind, CoreError, CoreResult,
};
use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::archive::{
    invalidate_zip_handle_cache, normalize_archive_rel, MAX_ARCHIVE_ENTRIES,
    MAX_ARCHIVE_ENTRY_BYTES, MAX_ARCHIVE_SCAN_BYTES,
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
    cumulative_uncompressed: &mut u64,
) -> CoreResult<()> {
    let method = match preferred_method {
        Some(CompressionMethod::Stored) => CompressionMethod::Stored,
        _ => CompressionMethod::Deflated,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::read_archive_entry_bytes;
    use std::time::UNIX_EPOCH;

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
}
