use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use cleardiff_core::{
    archive_kind, archive_kind_from_name, clean_display_path, is_probably_binary, validate_path,
    ArchiveKind, CoreError, CoreResult,
};
use flate2::read::GzDecoder;
use globset::GlobSet;
use sha2::{Digest, Sha256};

use crate::compare::{ScannedItem, SideFileMeta};

/// Maximum uncompressed bytes read from a single archive entry (128 MiB) to guard against
/// decompression bombs.
pub const MAX_ARCHIVE_ENTRY_BYTES: u64 = 128 * 1024 * 1024;
/// Maximum cumulative uncompressed bytes scanned across an entire archive (1 GiB).
pub const MAX_ARCHIVE_SCAN_BYTES: u64 = 1024 * 1024 * 1024;
/// Maximum archive entries scanned to prevent entry-flood OOM.
pub const MAX_ARCHIVE_ENTRIES: usize = 100_000;
/// Maximum archive entry path nesting depth to prevent O(D^2) parent amplification.
pub const MAX_ARCHIVE_DEPTH: usize = 64;

/// A `Read` wrapper enforcing a strict cumulative decompressed byte budget across an archive.
struct BoundedArchiveReader<R> {
    inner: R,
    remaining: u64,
}

impl<R> BoundedArchiveReader<R> {
    fn new(inner: R, limit: u64) -> Self {
        Self {
            inner,
            remaining: limit,
        }
    }
}

impl<R: Read> Read for BoundedArchiveReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n as u64 > self.remaining {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "压缩包累计解压字节数超出安全上限 (1 GB) / Cumulative archive decompression limit exceeded",
            ));
        }
        self.remaining -= n as u64;
        Ok(n)
    }
}

/// Normalizes an archive entry path to a safe forward-slash relative path, returning `None`
/// for empty paths, absolute paths, Windows drive prefixes, NUL bytes, excessive nesting depth,
/// or `.` / `..` segments.
pub(crate) fn normalize_archive_rel(raw: &str) -> Option<String> {
    if raw.contains('\0') {
        return None;
    }
    let replaced = raw.replace('\\', "/");
    let mut s = replaced.as_str();
    // Reject absolute archive paths before trimming leading slashes
    if s.starts_with('/') {
        return None;
    }
    // Strip harmless leading "./" segments common in tarballs
    while let Some(rest) = s.strip_prefix("./") {
        s = rest;
    }
    let s = s.trim_end_matches('/');
    if s.is_empty() || s.starts_with('/') {
        return None;
    }
    // Reject Windows drive letters like "C:/..."
    let bytes = s.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return None;
    }
    let mut clean_parts: Vec<&str> = Vec::new();
    for seg in s.split('/') {
        if seg.is_empty() {
            continue;
        }
        if seg == "." || seg == ".." {
            return None;
        }
        clean_parts.push(seg);
        if clean_parts.len() > MAX_ARCHIVE_DEPTH {
            return None;
        }
    }
    if clean_parts.is_empty() {
        return None;
    }
    Some(clean_parts.join("/"))
}

fn read_bounded<R: Read>(mut reader: R, max_bytes: u64, label: &str) -> CoreResult<Vec<u8>> {
    let mut limited = reader.by_ref().take(max_bytes + 1);
    let mut buf = Vec::new();
    limited.read_to_end(&mut buf)?;
    if buf.len() as u64 > max_bytes {
        return Err(CoreError::InvalidInput(format!(
            "压缩包条目超出安全读取上限 ({} MB): {label}",
            max_bytes / (1024 * 1024)
        )));
    }
    Ok(buf)
}

/// Computes size, CRC32, SHA-256, and binary-sniff flag in a single streaming pass (`O(entry_size)`).
fn stream_digest_and_binary<R: Read>(
    mut reader: R,
    max_bytes: u64,
) -> CoreResult<(u64, u32, [u8; 32], bool)> {
    let mut crc = crc32fast::Hasher::new();
    let mut sha = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    let mut is_bin = false;
    let mut sniffed = false;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > max_bytes {
            return Err(CoreError::InvalidInput(format!(
                "压缩包条目超出安全扫描上限 ({} MB)",
                max_bytes / (1024 * 1024)
            )));
        }
        if !sniffed {
            is_bin = is_probably_binary(&buf[..n.min(8192)]);
            sniffed = true;
        }
        crc.update(&buf[..n]);
        sha.update(&buf[..n]);
    }
    Ok((total, crc.finalize(), sha.finalize().into(), is_bin))
}

fn is_excluded(rel: &str, exclude_set: Option<&GlobSet>) -> bool {
    let Some(ex) = exclude_set else {
        return false;
    };
    let mut cur = rel;
    loop {
        let name = cur.rsplit('/').next().unwrap_or(cur);
        if ex.is_match(cur) || ex.is_match(name) {
            return true;
        }
        match cur.rsplit_once('/') {
            Some((parent, _)) => cur = parent,
            None => break,
        }
    }
    false
}

fn is_included(rel: &str, is_dir: bool, include_set: Option<&GlobSet>) -> bool {
    if is_dir {
        return true;
    }
    let Some(inc) = include_set else {
        return true;
    };
    let name = rel.rsplit('/').next().unwrap_or(rel);
    inc.is_match(rel) || inc.is_match(name)
}

fn exceeds_depth(rel: &str, max_depth: Option<usize>) -> bool {
    let Some(limit) = max_depth else {
        return false;
    };
    let depth = rel.matches('/').count() + 1;
    depth > limit
}

fn ensure_parent_dirs(
    map: &mut BTreeMap<String, ScannedItem>,
    rel: &str,
    archive_path: &Path,
    archive_display: &str,
) {
    let parts: Vec<&str> = rel.split('/').collect();
    for p_idx in 1..parts.len() {
        let parent_rel = parts[..p_idx].join("/");
        map.entry(parent_rel.clone())
            .or_insert_with(|| ScannedItem {
                rel_path: parent_rel.clone(),
                meta: SideFileMeta {
                    full_path: format!("{archive_display}!/{parent_rel}"),
                    size: 0,
                    modified_ms: 0,
                    is_dir: true,
                    is_archive_entry: true,
                    crc32: None,
                },
                source_root: archive_path.to_path_buf(),
                sha256: None,
                is_binary: None,
            });
    }
}

/// Scans any supported archive container (`.zip`/`.jar`/`.war`, `.tar`, `.tar.gz`/`.tgz`,
/// single-file `.gz`, `.7z`) into a virtual directory tree.
pub(crate) fn scan_archive(
    archive_path: &Path,
    include_set: Option<&GlobSet>,
    exclude_set: Option<&GlobSet>,
    max_depth: Option<usize>,
) -> CoreResult<BTreeMap<String, ScannedItem>> {
    let kind = archive_kind(archive_path).ok_or_else(|| {
        CoreError::InvalidInput(format!(
            "不支持的压缩包格式 / Unsupported archive format: {}",
            archive_path.display()
        ))
    })?;
    match kind {
        ArchiveKind::Zip => scan_zip_archive(archive_path, include_set, exclude_set, max_depth),
        ArchiveKind::Tar => {
            let file = File::open(archive_path)?;
            scan_tar_stream(
                archive_path,
                BoundedArchiveReader::new(
                    BufReader::with_capacity(64 * 1024, file),
                    MAX_ARCHIVE_SCAN_BYTES,
                ),
                include_set,
                exclude_set,
                max_depth,
            )
        }
        ArchiveKind::TarGz => {
            let file = File::open(archive_path)?;
            let decoder = GzDecoder::new(BufReader::with_capacity(64 * 1024, file));
            scan_tar_stream(
                archive_path,
                BoundedArchiveReader::new(decoder, MAX_ARCHIVE_SCAN_BYTES),
                include_set,
                exclude_set,
                max_depth,
            )
        }
        ArchiveKind::Gzip => scan_gzip_single(archive_path, include_set, exclude_set, max_depth),
        ArchiveKind::SevenZ => {
            scan_sevenz_archive(archive_path, include_set, exclude_set, max_depth)
        }
    }
}

fn scan_zip_archive(
    archive_path: &Path,
    include_set: Option<&GlobSet>,
    exclude_set: Option<&GlobSet>,
    max_depth: Option<usize>,
) -> CoreResult<BTreeMap<String, ScannedItem>> {
    let file = File::open(archive_path)?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| {
        CoreError::ParseError(format!(
            "无法读取 ZIP 压缩包 {}: {e}",
            archive_path.display()
        ))
    })?;
    if zip.len() > MAX_ARCHIVE_ENTRIES {
        return Err(CoreError::InvalidInput(format!(
            "ZIP 压缩包条目数 ({}) 超过安全上限 ({MAX_ARCHIVE_ENTRIES})",
            zip.len()
        )));
    }
    let archive_display = clean_display_path(archive_path);
    let mut map = BTreeMap::new();

    for i in 0..zip.len() {
        let Ok(entry) = zip.by_index_raw(i) else {
            continue;
        };
        let Some(trimmed) = normalize_archive_rel(entry.name()) else {
            continue;
        };
        let is_dir = entry.is_dir();
        if exceeds_depth(&trimmed, max_depth)
            || is_excluded(&trimmed, exclude_set)
            || !is_included(&trimmed, is_dir, include_set)
        {
            continue;
        }

        ensure_parent_dirs(&mut map, &trimmed, archive_path, &archive_display);

        let modified_ms = entry
            .last_modified()
            .and_then(|dt| {
                chrono::NaiveDate::from_ymd_opt(
                    i32::from(dt.year()),
                    u32::from(dt.month()),
                    u32::from(dt.day()),
                )
                .and_then(|d| {
                    d.and_hms_opt(
                        u32::from(dt.hour()),
                        u32::from(dt.minute()),
                        u32::from(dt.second()),
                    )
                })
                .map(|ndt| {
                    use chrono::TimeZone;
                    chrono::Local
                        .from_local_datetime(&ndt)
                        .earliest()
                        .map(|local_dt| local_dt.timestamp_millis())
                        .unwrap_or_else(|| ndt.and_utc().timestamp_millis())
                })
            })
            .unwrap_or(0);

        map.insert(
            trimmed.clone(),
            ScannedItem {
                rel_path: trimmed.clone(),
                meta: SideFileMeta {
                    full_path: format!("{archive_display}!/{trimmed}"),
                    size: if is_dir { 0 } else { entry.size() },
                    modified_ms,
                    is_dir,
                    is_archive_entry: true,
                    crc32: if is_dir { None } else { Some(entry.crc32()) },
                },
                source_root: archive_path.to_path_buf(),
                sha256: None,
                is_binary: None,
            },
        );
    }

    Ok(map)
}

fn scan_tar_stream<R: Read>(
    archive_path: &Path,
    reader: R,
    include_set: Option<&GlobSet>,
    exclude_set: Option<&GlobSet>,
    max_depth: Option<usize>,
) -> CoreResult<BTreeMap<String, ScannedItem>> {
    let mut tar = tar::Archive::new(reader);
    let entries = tar.entries().map_err(|e| {
        CoreError::ParseError(format!(
            "无法读取 TAR 压缩包 {}: {e}",
            archive_path.display()
        ))
    })?;
    let archive_display = clean_display_path(archive_path);
    let mut map = BTreeMap::new();
    let mut seen_entries = 0usize;

    for entry_res in entries {
        seen_entries += 1;
        if seen_entries > MAX_ARCHIVE_ENTRIES {
            return Err(CoreError::InvalidInput(format!(
                "TAR 压缩包条目数超出安全上限 ({MAX_ARCHIVE_ENTRIES})"
            )));
        }
        let mut entry = entry_res.map_err(|e| {
            CoreError::ParseError(format!("解析 TAR 条目失败 {}: {e}", archive_path.display()))
        })?;
        let entry_type = entry.header().entry_type();
        let is_dir = entry_type.is_dir();
        if !is_dir && !entry_type.is_file() {
            // Skip symlinks, hardlinks, FIFOs, PAX headers, device nodes safely.
            continue;
        }
        let declared_size = if is_dir { 0 } else { entry.size() };
        if declared_size > MAX_ARCHIVE_ENTRY_BYTES {
            return Err(CoreError::InvalidInput(format!(
                "TAR 压缩包条目超出安全上限 ({} MB)",
                MAX_ARCHIVE_ENTRY_BYTES / (1024 * 1024)
            )));
        }
        let raw_path = entry
            .path()
            .map_err(|e| CoreError::ParseError(format!("无效 TAR 条目路径: {e}")))?
            .to_string_lossy()
            .into_owned();
        let Some(trimmed) = normalize_archive_rel(&raw_path) else {
            continue;
        };
        if exceeds_depth(&trimmed, max_depth)
            || is_excluded(&trimmed, exclude_set)
            || !is_included(&trimmed, is_dir, include_set)
        {
            continue;
        }

        ensure_parent_dirs(&mut map, &trimmed, archive_path, &archive_display);

        let modified_ms = entry
            .header()
            .mtime()
            .ok()
            .map(|s| (s as i64).saturating_mul(1000))
            .unwrap_or(0);

        // Compute CRC32 + SHA-256 + binary-sniff in ONE single streaming pass so Binary/Sha256/
        // Rename/3-Way-Merge never re-decompress the .tar/.tar.gz archive N times!
        let (crc32, sha256, is_binary) = if !is_dir {
            let (_, crc, sha, bin) = stream_digest_and_binary(&mut entry, MAX_ARCHIVE_ENTRY_BYTES)?;
            (Some(crc), Some(sha), Some(bin))
        } else {
            (None, None, None)
        };

        map.insert(
            trimmed.clone(),
            ScannedItem {
                rel_path: trimmed.clone(),
                meta: SideFileMeta {
                    full_path: format!("{archive_display}!/{trimmed}"),
                    size: declared_size,
                    modified_ms,
                    is_dir,
                    is_archive_entry: true,
                    crc32,
                },
                source_root: archive_path.to_path_buf(),
                sha256,
                is_binary,
            },
        );
    }

    Ok(map)
}

fn gzip_inner_name(archive_path: &Path, header_name: Option<&[u8]>) -> String {
    if let Some(raw) = header_name {
        let decoded = String::from_utf8_lossy(raw);
        let cleaned = decoded.replace('\\', "/");
        if let Some(base) = cleaned.rsplit('/').next() {
            if let Some(safe) = normalize_archive_rel(base) {
                return safe;
            }
        }
    }
    if let Some(fname) = archive_path.file_name().and_then(|s| s.to_str()) {
        let lower = fname.to_ascii_lowercase();
        if lower.ends_with(".gz") && fname.len() > 3 {
            let stem = &fname[..fname.len() - 3];
            if let Some(safe) = normalize_archive_rel(stem) {
                return safe;
            }
        }
    }
    "content".into()
}

fn scan_gzip_single(
    archive_path: &Path,
    include_set: Option<&GlobSet>,
    exclude_set: Option<&GlobSet>,
    max_depth: Option<usize>,
) -> CoreResult<BTreeMap<String, ScannedItem>> {
    let file = File::open(archive_path)?;
    let fs_mtime_ms = file
        .metadata()
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);

    let mut decoder = GzDecoder::new(BufReader::with_capacity(64 * 1024, file));
    let header_name = decoder
        .header()
        .and_then(|h| h.filename())
        .map(|b| b.to_vec());
    let header_mtime_ms = decoder
        .header()
        .map(|h| i64::from(h.mtime()).saturating_mul(1000))
        .filter(|&ms| ms > 0)
        .unwrap_or(fs_mtime_ms);

    let inner = gzip_inner_name(archive_path, header_name.as_deref());
    let mut map = BTreeMap::new();
    if exceeds_depth(&inner, max_depth)
        || is_excluded(&inner, exclude_set)
        || !is_included(&inner, false, include_set)
    {
        return Ok(map);
    }

    let (size, crc32, sha256, is_binary) =
        stream_digest_and_binary(&mut decoder, MAX_ARCHIVE_ENTRY_BYTES).map_err(|e| {
            CoreError::ParseError(format!(
                "无法读取 GZIP 文件 {}: {e}",
                archive_path.display()
            ))
        })?;
    let archive_display = clean_display_path(archive_path);

    map.insert(
        inner.clone(),
        ScannedItem {
            rel_path: inner.clone(),
            meta: SideFileMeta {
                full_path: format!("{archive_display}!/{inner}"),
                size,
                modified_ms: header_mtime_ms,
                is_dir: false,
                is_archive_entry: true,
                crc32: Some(crc32),
            },
            source_root: archive_path.to_path_buf(),
            sha256: Some(sha256),
            is_binary: Some(is_binary),
        },
    );

    Ok(map)
}

fn scan_sevenz_archive(
    archive_path: &Path,
    include_set: Option<&GlobSet>,
    exclude_set: Option<&GlobSet>,
    max_depth: Option<usize>,
) -> CoreResult<BTreeMap<String, ScannedItem>> {
    let mut reader = sevenz_rust::SevenZReader::open(archive_path, sevenz_rust::Password::empty())
        .map_err(|e| {
            CoreError::ParseError(format!(
                "无法读取 7Z 压缩包 {}: {e}",
                archive_path.display()
            ))
        })?;
    let total_entries = reader.archive().files.len();
    if total_entries > MAX_ARCHIVE_ENTRIES {
        return Err(CoreError::InvalidInput(format!(
            "7Z 压缩包条目数 ({total_entries}) 超过安全上限 ({MAX_ARCHIVE_ENTRIES})"
        )));
    }
    let archive_display = clean_display_path(archive_path);
    let mut map = BTreeMap::new();
    let mut cumulative_bytes = 0u64;
    let mut scan_err: Option<CoreError> = None;

    // Drains skipped solid-block entries under the cumulative byte budget so `sevenz_rust`
    // never decompresses an ignored/filtered bomb entry unboundedly into `io::sink()`.
    let drain_skipped = |entry_size: u64, data: &mut dyn Read, cum: &mut u64| -> Result<(), CoreError> {
        let remaining = MAX_ARCHIVE_SCAN_BYTES.saturating_sub(*cum);
        if entry_size > remaining {
            return Err(CoreError::InvalidInput(
                "7Z 累计解压字节数超出安全上限 (1 GB)".into(),
            ));
        }
        let mut buf = [0u8; 32 * 1024];
        let mut seen = 0u64;
        loop {
            let n = data.read(&mut buf)?;
            if n == 0 {
                break;
            }
            seen = seen.saturating_add(n as u64);
            if seen > remaining {
                return Err(CoreError::InvalidInput(
                    "7Z 累计解压字节数超出安全上限 (1 GB)".into(),
                ));
            }
        }
        *cum = cum.saturating_add(seen);
        Ok(())
    };

    // Single streaming pass computes SHA-256 + CRC32 + binary-sniff for all entries in O(ArchiveSize),
    // eliminating O(N × ArchiveSize) solid-block re-decompression on Binary/Sha256/Rename/Merge!
    reader
        .for_each_entries(|entry, data| {
            let is_dir = entry.is_directory();
            if entry.is_anti_item() {
                return Ok(true);
            }
            let Some(trimmed) = normalize_archive_rel(entry.name()) else {
                if !is_dir {
                    if let Err(e) = drain_skipped(entry.size(), data, &mut cumulative_bytes) {
                        scan_err = Some(e);
                        return Ok(false);
                    }
                }
                return Ok(true);
            };
            if exceeds_depth(&trimmed, max_depth)
                || is_excluded(&trimmed, exclude_set)
                || !is_included(&trimmed, is_dir, include_set)
            {
                if !is_dir {
                    if let Err(e) = drain_skipped(entry.size(), data, &mut cumulative_bytes) {
                        scan_err = Some(e);
                        return Ok(false);
                    }
                }
                return Ok(true);
            }

            ensure_parent_dirs(&mut map, &trimmed, archive_path, &archive_display);

            let modified_ms = if entry.has_last_modified_date {
                (entry.last_modified_date().to_unix_time_nanos() / 1_000_000) as i64
            } else {
                0
            };
            let declared_size = if is_dir { 0 } else { entry.size() };

            let (crc32, sha256, is_binary) = if !is_dir {
                if declared_size > MAX_ARCHIVE_ENTRY_BYTES {
                    scan_err = Some(CoreError::InvalidInput(format!(
                        "7Z 条目超出安全上限 ({} MB): {trimmed}",
                        MAX_ARCHIVE_ENTRY_BYTES / (1024 * 1024)
                    )));
                    return Ok(false);
                }
                let budget = MAX_ARCHIVE_SCAN_BYTES
                    .saturating_sub(cumulative_bytes)
                    .min(MAX_ARCHIVE_ENTRY_BYTES);
                match stream_digest_and_binary(data, budget) {
                    Ok((sz, crc, sha, bin)) => {
                        cumulative_bytes = cumulative_bytes.saturating_add(sz);
                        if cumulative_bytes > MAX_ARCHIVE_SCAN_BYTES {
                            scan_err = Some(CoreError::InvalidInput(
                                "7Z 累计解压字节数超出安全上限 (1 GB)".into(),
                            ));
                            return Ok(false);
                        }
                        (Some(crc), Some(sha), Some(bin))
                    }
                    Err(e) => {
                        scan_err = Some(e);
                        return Ok(false);
                    }
                }
            } else {
                (None, None, None)
            };

            map.insert(
                trimmed.clone(),
                ScannedItem {
                    rel_path: trimmed.clone(),
                    meta: SideFileMeta {
                        full_path: format!("{archive_display}!/{trimmed}"),
                        size: declared_size,
                        modified_ms,
                        is_dir,
                        is_archive_entry: true,
                        crc32,
                    },
                    source_root: archive_path.to_path_buf(),
                    sha256,
                    is_binary,
                },
            );
            Ok(true)
        })
        .map_err(|e| {
            CoreError::ParseError(format!(
                "扫描 7Z 压缩包失败 {}: {e}",
                archive_path.display()
            ))
        })?;

    if let Some(err) = scan_err {
        return Err(err);
    }
    Ok(map)
}

/// Reads a single file entry from inside any supported archive (`.zip`/`.jar`/`.war`, `.tar`,
/// `.tar.gz`/`.tgz`, single-file `.gz`, `.7z`).
pub fn read_archive_entry_bytes(archive_path: &Path, entry_rel: &str) -> CoreResult<Vec<u8>> {
    validate_path(archive_path)?;
    if !archive_path.is_file() {
        return Err(CoreError::NotFound(archive_path.display().to_string()));
    }
    let target_rel = normalize_archive_rel(entry_rel).ok_or_else(|| {
        CoreError::PermissionDenied(format!(
            "非法的压缩包条目路径 / Invalid archive entry path: {entry_rel}"
        ))
    })?;
    let kind = archive_path
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(archive_kind_from_name)
        .ok_or_else(|| {
            CoreError::InvalidInput(format!(
                "不支持的压缩包格式 / Unsupported archive format: {}",
                archive_path.display()
            ))
        })?;

    match kind {
        ArchiveKind::Zip => read_zip_entry(archive_path, &target_rel),
        ArchiveKind::Tar => {
            let file = File::open(archive_path)?;
            read_tar_entry(
                archive_path,
                BoundedArchiveReader::new(
                    BufReader::with_capacity(64 * 1024, file),
                    MAX_ARCHIVE_SCAN_BYTES,
                ),
                &target_rel,
            )
        }
        ArchiveKind::TarGz => {
            let file = File::open(archive_path)?;
            let decoder = GzDecoder::new(BufReader::with_capacity(64 * 1024, file));
            read_tar_entry(
                archive_path,
                BoundedArchiveReader::new(decoder, MAX_ARCHIVE_SCAN_BYTES),
                &target_rel,
            )
        }
        ArchiveKind::Gzip => read_gzip_entry(archive_path, &target_rel),
        ArchiveKind::SevenZ => read_sevenz_entry(archive_path, &target_rel),
    }
}

struct CachedZipHandle {
    path: PathBuf,
    len: u64,
    mtime_nanos: u128,
    archive: zip::ZipArchive<File>,
}

const ZIP_HANDLE_CACHE_CAP: usize = 4;

thread_local! {
    static ZIP_HANDLE_CACHE: std::cell::RefCell<Vec<CachedZipHandle>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Drops any cached read handle for `archive_path` on the current thread so subsequent
/// atomic in-place rewrites (especially on Windows) never hit file-sharing violations.
pub(crate) fn invalidate_zip_handle_cache(archive_path: &Path) {
    let canon = std::fs::canonicalize(archive_path).ok();
    ZIP_HANDLE_CACHE.with(|cell| {
        cell.borrow_mut().retain(|c| {
            if c.path == archive_path {
                return false;
            }
            if let Some(ref target_canon) = canon {
                if let Ok(cached_canon) = std::fs::canonicalize(&c.path) {
                    return cached_canon != *target_canon;
                }
            }
            true
        });
    });
}

fn zip_file_stamp(archive_path: &Path) -> Option<(u64, u128)> {
    let meta = std::fs::metadata(archive_path).ok()?;
    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some((meta.len(), mtime_nanos))
}

fn read_from_zip_handle(
    zip: &mut zip::ZipArchive<File>,
    archive_path: &Path,
    target_rel: &str,
) -> CoreResult<Vec<u8>> {
    let label = format!("{}!/{target_rel}", archive_path.display());

    // Fast path: direct lookup by canonical relative path
    if let Ok(entry) = zip.by_name(target_rel) {
        if entry.is_dir() {
            return Err(CoreError::InvalidInput(format!(
                "条目是目录而非文件: {label}"
            )));
        }
        return read_bounded(entry, MAX_ARCHIVE_ENTRY_BYTES, &label);
    }

    // Fallback: check entry name from central directory before seeking to local header
    for i in 0..zip.len() {
        let Some(raw_name) = zip.name_for_index(i) else {
            continue;
        };
        if normalize_archive_rel(raw_name).as_deref() != Some(target_rel) {
            continue;
        }
        let Ok(entry) = zip.by_index(i) else {
            continue;
        };
        if entry.is_dir() {
            continue;
        }
        return read_bounded(entry, MAX_ARCHIVE_ENTRY_BYTES, &label);
    }

    Err(CoreError::NotFound(label))
}

fn read_zip_entry(archive_path: &Path, target_rel: &str) -> CoreResult<Vec<u8>> {
    let stamp = zip_file_stamp(archive_path);
    ZIP_HANDLE_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        if let Some((len, mtime_nanos)) = stamp {
            if let Some(pos) = cache.iter().position(|c| {
                c.path == archive_path && c.len == len && c.mtime_nanos == mtime_nanos
            }) {
                if pos > 0 {
                    let item = cache.remove(pos);
                    cache.insert(0, item);
                }
                return read_from_zip_handle(&mut cache[0].archive, archive_path, target_rel);
            }
        }

        let file = File::open(archive_path)?;
        let mut zip = zip::ZipArchive::new(file)
            .map_err(|e| CoreError::ParseError(format!("读取 ZIP 压缩包失败: {e}")))?;
        let result = read_from_zip_handle(&mut zip, archive_path, target_rel);

        if let Some((len, mtime_nanos)) = stamp {
            if let Some(old_pos) = cache.iter().position(|c| c.path == archive_path) {
                cache.remove(old_pos);
            }
            if cache.len() >= ZIP_HANDLE_CACHE_CAP {
                cache.pop();
            }
            cache.insert(
                0,
                CachedZipHandle {
                    path: archive_path.to_path_buf(),
                    len,
                    mtime_nanos,
                    archive: zip,
                },
            );
        }
        result
    })
}

fn read_tar_entry<R: Read>(
    archive_path: &Path,
    reader: R,
    target_rel: &str,
) -> CoreResult<Vec<u8>> {
    let mut tar = tar::Archive::new(reader);
    let label = format!("{}!/{target_rel}", archive_path.display());
    let entries = tar
        .entries()
        .map_err(|e| CoreError::ParseError(format!("读取 TAR 压缩包失败: {e}")))?;

    for entry_res in entries {
        let entry =
            entry_res.map_err(|e| CoreError::ParseError(format!("读取 TAR 条目失败: {e}")))?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let Ok(p) = entry.path() else {
            continue;
        };
        let raw = p.to_string_lossy();
        if normalize_archive_rel(&raw).as_deref() == Some(target_rel) {
            return read_bounded(entry, MAX_ARCHIVE_ENTRY_BYTES, &label);
        }
    }

    Err(CoreError::NotFound(label))
}

fn read_gzip_entry(archive_path: &Path, target_rel: &str) -> CoreResult<Vec<u8>> {
    let file = File::open(archive_path)?;
    let decoder = GzDecoder::new(BufReader::with_capacity(64 * 1024, file));
    let header_name = decoder
        .header()
        .and_then(|h| h.filename())
        .map(|b| b.to_vec());
    let expected = gzip_inner_name(archive_path, header_name.as_deref());
    let label = format!("{}!/{target_rel}", archive_path.display());
    if expected != target_rel {
        return Err(CoreError::NotFound(label));
    }
    read_bounded(decoder, MAX_ARCHIVE_ENTRY_BYTES, &label)
}

fn read_sevenz_entry(archive_path: &Path, target_rel: &str) -> CoreResult<Vec<u8>> {
    let mut reader = sevenz_rust::SevenZReader::open(archive_path, sevenz_rust::Password::empty())
        .map_err(|e| CoreError::ParseError(format!("读取 7Z 压缩包失败: {e}")))?;
    if reader.archive().files.len() > MAX_ARCHIVE_ENTRIES {
        return Err(CoreError::InvalidInput(format!(
            "7Z 压缩包条目数超出上限 ({MAX_ARCHIVE_ENTRIES})"
        )));
    }
    let label = format!("{}!/{target_rel}", archive_path.display());
    let mut found: Option<CoreResult<Vec<u8>>> = None;
    let mut cumulative_bytes = 0u64;

    reader
        .for_each_entries(|entry, data| {
            if entry.is_directory() || entry.is_anti_item() {
                return Ok(true);
            }
            if normalize_archive_rel(entry.name()).as_deref() == Some(target_rel) {
                found = Some(read_bounded(data, MAX_ARCHIVE_ENTRY_BYTES, &label));
                return Ok(false);
            }
            // Enforce cumulative decompressed byte budget across skipped preceding entries
            let remaining = MAX_ARCHIVE_SCAN_BYTES.saturating_sub(cumulative_bytes);
            if entry.size() > remaining {
                found = Some(Err(CoreError::InvalidInput(
                    "7Z 累计解压字节数超出安全上限 (1 GB)".into(),
                )));
                return Ok(false);
            }
            let mut buf = [0u8; 32 * 1024];
            let mut seen = 0u64;
            loop {
                match data.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        seen = seen.saturating_add(n as u64);
                        if seen > remaining {
                            found = Some(Err(CoreError::InvalidInput(
                                "7Z 累计解压字节数超出安全上限 (1 GB)".into(),
                            )));
                            return Ok(false);
                        }
                    }
                    Err(e) => {
                        found = Some(Err(CoreError::Io(e)));
                        return Ok(false);
                    }
                }
            }
            cumulative_bytes = cumulative_bytes.saturating_add(seen);
            Ok(true)
        })
        .map_err(|e| CoreError::ParseError(format!("解压 7Z 条目失败: {e}")))?;

    found.unwrap_or(Err(CoreError::NotFound(label)))
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::path::PathBuf;

    use flate2::write::GzEncoder;
    use flate2::Compression;

    use super::*;
    use crate::compare::{
        compare_folders, CompareCriteria, FolderCompareOptions, FolderDiffStatus,
    };

    fn make_temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cleardiff_arch_{tag}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn build_tar_bytes(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for (path, data) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_mtime(1_700_000_000);
            header.set_cksum();
            builder.append_data(&mut header, path, *data).unwrap();
        }
        builder.into_inner().unwrap()
    }

    fn build_zip_file(dest: &Path, files: &[(&str, &[u8])]) {
        let file = File::create(dest).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        for (path, data) in files {
            writer.start_file(*path, opts).unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap();
    }

    #[test]
    fn normalize_rel_rejects_traversal_but_allows_double_dots_in_name() {
        assert_eq!(
            normalize_archive_rel("src/main.rs").as_deref(),
            Some("src/main.rs")
        );
        assert_eq!(
            normalize_archive_rel("./dir\\sub/file.txt").as_deref(),
            Some("dir/sub/file.txt")
        );
        assert_eq!(
            normalize_archive_rel("v1..v2.txt").as_deref(),
            Some("v1..v2.txt")
        );
        assert_eq!(normalize_archive_rel("../escape.txt"), None);
        assert_eq!(normalize_archive_rel("a/../../b"), None);
        assert_eq!(normalize_archive_rel("C:/Windows/win.ini"), None);
        assert_eq!(normalize_archive_rel("bad\0name"), None);
    }

    #[test]
    fn tar_and_targz_and_tgz_compare_and_read_entries() {
        let tmp = make_temp_dir("tar");
        let folder = tmp.join("folder");
        std::fs::create_dir_all(folder.join("sub")).unwrap();
        std::fs::write(folder.join("readme.txt"), b"hello world\n").unwrap();
        std::fs::write(folder.join("sub/data.bin"), b"\x00\x01\x02\xff").unwrap();
        std::fs::write(folder.join("only_folder.txt"), b"extra").unwrap();

        let tar_bytes = build_tar_bytes(&[
            ("./readme.txt", b"hello world\n"),
            ("sub/data.bin", b"\x00\x01\x02\xfe"),
            ("only_arch.txt", b"inside tar"),
        ]);

        let tar_path = tmp.join("sample.tar");
        std::fs::write(&tar_path, &tar_bytes).unwrap();

        let targz_path = tmp.join("sample.tar.gz");
        {
            let f = File::create(&targz_path).unwrap();
            let mut enc = GzEncoder::new(f, Compression::default());
            enc.write_all(&tar_bytes).unwrap();
            enc.finish().unwrap();
        }

        let tgz_path = tmp.join("sample.tgz");
        std::fs::copy(&targz_path, &tgz_path).unwrap();

        // Reading entries directly (both text & binary)
        assert_eq!(
            read_archive_entry_bytes(&tar_path, "readme.txt").unwrap(),
            b"hello world\n"
        );
        assert_eq!(
            read_archive_entry_bytes(&targz_path, "sub/data.bin").unwrap(),
            b"\x00\x01\x02\xfe"
        );
        assert_eq!(
            read_archive_entry_bytes(&tgz_path, "only_arch.txt").unwrap(),
            b"inside tar"
        );
        assert!(read_archive_entry_bytes(&targz_path, "../secret").is_err());

        // Compare .tar.gz vs real folder using CRC32 & Binary
        for criteria in [CompareCriteria::Crc32, CompareCriteria::Binary] {
            let opts = FolderCompareOptions {
                criteria,
                ..Default::default()
            };
            let cmp = compare_folders(&targz_path, &folder, &opts).unwrap();
            assert!(cmp.left_is_archive);
            assert!(!cmp.right_is_archive);
            assert_eq!(cmp.stats.same_files, 1);
            assert_eq!(
                cmp.stats.diff_files + cmp.stats.left_newer_files + cmp.stats.right_newer_files,
                1
            );
            assert_eq!(cmp.stats.left_orphan_files, 1);
            assert_eq!(cmp.stats.right_orphan_files, 1);
            let readme = cmp
                .entries
                .iter()
                .find(|e| e.rel_path == "readme.txt")
                .unwrap();
            assert_eq!(readme.status, FolderDiffStatus::Same);
            assert!(readme
                .left
                .as_ref()
                .unwrap()
                .full_path
                .ends_with("!/readme.txt"));
        }

        // Compare .tar vs .tgz (should be 100% identical)
        let opts = FolderCompareOptions {
            criteria: CompareCriteria::Sha256,
            ..Default::default()
        };
        let cmp = compare_folders(&tar_path, &tgz_path, &opts).unwrap();
        assert_eq!(cmp.stats.same_files, 3);
        assert_eq!(cmp.stats.diff_files, 0);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn single_gzip_archive_lists_reads_and_compares_with_folder() {
        let tmp = make_temp_dir("gz");
        let gz_path = tmp.join("app.log.gz");
        {
            let f = File::create(&gz_path).unwrap();
            let mut enc = GzEncoder::new(f, Compression::default());
            enc.write_all(b"line1\nline2\n").unwrap();
            enc.finish().unwrap();
        }
        let folder = tmp.join("logs");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("app.log"), b"line1\nline2\n").unwrap();

        let bytes = read_archive_entry_bytes(&gz_path, "app.log").unwrap();
        assert_eq!(bytes, b"line1\nline2\n");
        assert!(read_archive_entry_bytes(&gz_path, "other.log").is_err());

        let opts = FolderCompareOptions {
            criteria: CompareCriteria::Binary,
            ..Default::default()
        };
        let cmp = compare_folders(&gz_path, &folder, &opts).unwrap();
        assert!(cmp.left_is_archive);
        assert_eq!(cmp.stats.same_files, 1);
        assert_eq!(cmp.entries.len(), 1);
        assert_eq!(cmp.entries[0].rel_path, "app.log");
        assert!(cmp.entries[0]
            .left
            .as_ref()
            .unwrap()
            .full_path
            .ends_with("!/app.log"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn sevenz_and_zip_archives_compare_and_read_entries() {
        let tmp = make_temp_dir("7z");
        let src_dir = tmp.join("src");
        std::fs::create_dir_all(src_dir.join("nested")).unwrap();
        std::fs::write(src_dir.join("a.txt"), b"alpha 7z").unwrap();
        std::fs::write(src_dir.join("nested/b.bin"), b"\xde\xad\xbe\xef").unwrap();

        let sz_path = tmp.join("bundle.7z");
        sevenz_rust::compress_to_path(&src_dir, &sz_path).unwrap();

        let zip_path = tmp.join("bundle.zip");
        build_zip_file(
            &zip_path,
            &[
                ("a.txt", b"alpha 7z"),
                ("nested/b.bin", b"\xde\xad\x00\x00"),
                ("v1..v2.txt", b"double dot allowed"),
            ],
        );

        assert_eq!(
            read_archive_entry_bytes(&sz_path, "a.txt").unwrap(),
            b"alpha 7z"
        );
        assert_eq!(
            read_archive_entry_bytes(&sz_path, "nested/b.bin").unwrap(),
            b"\xde\xad\xbe\xef"
        );
        assert_eq!(
            read_archive_entry_bytes(&zip_path, "v1..v2.txt").unwrap(),
            b"double dot allowed"
        );

        let opts = FolderCompareOptions {
            criteria: CompareCriteria::Binary,
            ..Default::default()
        };
        let cmp = compare_folders(&sz_path, &zip_path, &opts).unwrap();
        assert!(cmp.left_is_archive && cmp.right_is_archive);
        assert_eq!(cmp.stats.same_files, 1); // a.txt
        assert_eq!(
            cmp.stats.diff_files + cmp.stats.left_newer_files + cmp.stats.right_newer_files,
            1
        ); // nested/b.bin
        assert_eq!(cmp.stats.right_orphan_files, 1); // v1..v2.txt

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn normalize_archive_rel_rejects_absolute_traversal_and_deep_paths() {
        assert_eq!(normalize_archive_rel("/etc/passwd"), None);
        assert_eq!(normalize_archive_rel("\\Windows\\System32\\cmd.exe"), None);
        assert_eq!(normalize_archive_rel("../escape.txt"), None);
        assert_eq!(normalize_archive_rel("a/../../escape.txt"), None);
        assert_eq!(normalize_archive_rel("C:/secret.txt"), None);
        let too_deep = (0..=MAX_ARCHIVE_DEPTH)
            .map(|_| "d")
            .collect::<Vec<_>>()
            .join("/");
        assert_eq!(normalize_archive_rel(&too_deep), None);
        assert_eq!(
            normalize_archive_rel("./src/v1..v2.rs"),
            Some("src/v1..v2.rs".to_string())
        );
    }
}
