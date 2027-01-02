use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, UNIX_EPOCH};

use cleardiff_core::{
    archive_kind, archive_kind_from_name, clean_display_path, is_probably_binary,
    split_nested_archive_virtual_path, validate_path, ArchiveKind, CoreError, CoreResult,
};
use flate2::read::GzDecoder;
use globset::GlobSet;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::compare::{ScannedItem, SideFileMeta};

/// Structured error prefix returned whenever an encrypted ZIP or 7z archive is accessed
/// without a password or with an incorrect password.
pub const ARCHIVE_ENCRYPTED_ERROR_TAG: &str = "[CLEARDIFF_ARCHIVE_ENCRYPTED]";
/// Maximum uncompressed bytes read from a single archive entry (128 MiB) to guard against
/// decompression bombs.
pub const MAX_ARCHIVE_ENTRY_BYTES: u64 = 128 * 1024 * 1024;
/// Maximum cumulative uncompressed bytes scanned across an entire archive (1 GiB).
pub const MAX_ARCHIVE_SCAN_BYTES: u64 = 1024 * 1024 * 1024;
/// Maximum in-memory decompressed bytes buffered for an XZ stream (256 MiB).
pub const MAX_XZ_DECOMPRESS_BYTES: u64 = 256 * 1024 * 1024;
/// Maximum archive entries scanned to prevent entry-flood OOM.
pub const MAX_ARCHIVE_ENTRIES: usize = 100_000;
/// Maximum archive entry path nesting depth to prevent O(D^2) parent amplification.
pub const MAX_ARCHIVE_DEPTH: usize = 64;
/// Maximum nested archive container recursion depth (`outer.zip!/inner.tar.gz!/...`).
pub const MAX_NESTED_ARCHIVE_DEPTH: usize = 4;
/// Maximum cumulative bytes unpacked across all nested archive layers (128 MiB).
pub const MAX_NESTED_ARCHIVE_TOTAL_BYTES: u64 = 128 * 1024 * 1024;

/// Entry returned by [`list_nested_archive_entries`] when browsing an archive or nested archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NestedArchiveEntry {
    pub rel_path: String,
    pub full_virtual_path: String,
    pub is_dir: bool,
    pub is_nested_archive: bool,
    pub size: u64,
    pub modified_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crc32: Option<u32>,
}

pub(crate) fn encrypted_archive_err(label: &str, wrong_password: bool) -> CoreError {
    let msg = if wrong_password {
        format!(
            "{ARCHIVE_ENCRYPTED_ERROR_TAG} 压缩包密码错误或解密失败 / Incorrect archive password: {label}"
        )
    } else {
        format!(
            "{ARCHIVE_ENCRYPTED_ERROR_TAG} 压缩包已加密，需要密码才能读取 / Archive is password-protected: {label}"
        )
    };
    CoreError::PermissionDenied(msg)
}

/// A `Read` wrapper enforcing a strict cumulative decompressed byte budget across an archive.
pub(crate) struct BoundedArchiveReader<R> {
    inner: R,
    remaining: u64,
}

impl<R> BoundedArchiveReader<R> {
    pub(crate) fn new(inner: R, limit: u64) -> Self {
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
                "压缩包累计解压字节数超出安全上限 / Cumulative archive decompression limit exceeded",
            ));
        }
        self.remaining -= n as u64;
        Ok(n)
    }
}

/// A `Write` sink enforcing a strict upper bound for push-style decompressors (`lzma_rs::xz_decompress`).
struct BoundedVecWriter {
    buf: Vec<u8>,
    limit: u64,
}

impl BoundedVecWriter {
    fn new(limit: u64) -> Self {
        Self {
            buf: Vec::new(),
            limit,
        }
    }

    fn into_inner(self) -> Vec<u8> {
        self.buf
    }
}

impl Write for BoundedVecWriter {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let next = (self.buf.len() as u64).saturating_add(data.len() as u64);
        if next > self.limit {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "XZ 压缩包累计解压字节数超出安全上限 / XZ archive decompression limit exceeded",
            ));
        }
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub(crate) fn decompress_xz_bounded<R: Read>(
    reader: R,
    limit: u64,
    label: &str,
) -> CoreResult<Vec<u8>> {
    let mut input = BufReader::with_capacity(64 * 1024, reader);
    let mut writer = BoundedVecWriter::new(limit);
    lzma_rs::xz_decompress(&mut input, &mut writer).map_err(|e| {
        let msg = e.to_string();
        if msg.contains("安全上限") || msg.contains("limit exceeded") {
            CoreError::InvalidInput(msg)
        } else {
            CoreError::ParseError(format!("无法解压 XZ 压缩包 {label}: {e}"))
        }
    })?;
    Ok(writer.into_inner())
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
    let mut limited = Read::by_ref(&mut reader).take(max_bytes.saturating_add(1));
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

fn read_zip_entry_bounded<R: Read>(
    reader: R,
    max_bytes: u64,
    label: &str,
    is_encrypted: bool,
    had_password: bool,
) -> CoreResult<Vec<u8>> {
    match read_bounded(reader, max_bytes, label) {
        Ok(bytes) => Ok(bytes),
        Err(CoreError::Io(e))
            if is_encrypted && e.kind() == std::io::ErrorKind::InvalidData =>
        {
            Err(encrypted_archive_err(label, had_password))
        }
        Err(other) => Err(other),
    }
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
                    is_executable: None,
                    posix_mode: None,
                    symlink_target: None,
                    win_attributes: None,
                },
                source_root: archive_path.to_path_buf(),
                sha256: None,
                is_binary: None,
            });
    }
}

pub(crate) fn map_zip_open_error(
    err: zip::result::ZipError,
    label: &str,
    had_password: bool,
) -> CoreError {
    match err {
        zip::result::ZipError::FileNotFound => CoreError::NotFound(label.to_string()),
        zip::result::ZipError::InvalidPassword => encrypted_archive_err(label, true),
        zip::result::ZipError::UnsupportedArchive(msg)
            if msg == zip::result::ZipError::PASSWORD_REQUIRED
                || msg.to_ascii_lowercase().contains("password")
                || msg.to_ascii_lowercase().contains("encrypt") =>
        {
            encrypted_archive_err(label, had_password)
        }
        zip::result::ZipError::Io(e) => CoreError::Io(e),
        other => CoreError::ParseError(format!("读取 ZIP 条目失败 ({label}): {other}")),
    }
}

pub(crate) fn map_sevenz_error(err: sevenz_rust::Error, label: &str, had_password: bool) -> CoreError {
    match err {
        sevenz_rust::Error::PasswordRequired => encrypted_archive_err(label, had_password),
        sevenz_rust::Error::MaybeBadPassword(_) => encrypted_archive_err(label, true),
        sevenz_rust::Error::ChecksumVerificationFailed
        | sevenz_rust::Error::NextHeaderCrcMismatch
            if had_password =>
        {
            encrypted_archive_err(label, true)
        }
        other => {
            let msg = other.to_string();
            let lower = msg.to_ascii_lowercase();
            if lower.contains("password") || lower.contains("aes") || lower.contains("decrypt") {
                encrypted_archive_err(label, had_password)
            } else {
                CoreError::ParseError(format!("读取 7Z 压缩包失败 ({label}): {msg}"))
            }
        }
    }
}

/// Password-aware archive directory scanner supporting encrypted ZIP and `.7z` archives.
pub(crate) fn scan_archive_with_password(
    archive_path: &Path,
    include_set: Option<&GlobSet>,
    exclude_set: Option<&GlobSet>,
    max_depth: Option<usize>,
    password: Option<&str>,
) -> CoreResult<BTreeMap<String, ScannedItem>> {
    let kind = archive_kind(archive_path).ok_or_else(|| {
        CoreError::InvalidInput(format!(
            "不支持的压缩包格式 / Unsupported archive format: {}",
            archive_path.display()
        ))
    })?;
    let archive_display = clean_display_path(archive_path);
    match kind {
        ArchiveKind::Zip => {
            let file = File::open(archive_path)?;
            scan_zip_from_reader(
                file,
                archive_path,
                &archive_display,
                include_set,
                exclude_set,
                max_depth,
            )
        }
        ArchiveKind::Tar => {
            let file = File::open(archive_path)?;
            scan_tar_stream(
                archive_path,
                &archive_display,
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
                &archive_display,
                BoundedArchiveReader::new(decoder, MAX_ARCHIVE_SCAN_BYTES),
                include_set,
                exclude_set,
                max_depth,
            )
        }
        ArchiveKind::TarXz => {
            let file = File::open(archive_path)?;
            let tar_bytes =
                decompress_xz_bounded(file, MAX_XZ_DECOMPRESS_BYTES, &archive_display)?;
            scan_tar_stream(
                archive_path,
                &archive_display,
                BoundedArchiveReader::new(Cursor::new(tar_bytes), MAX_XZ_DECOMPRESS_BYTES),
                include_set,
                exclude_set,
                max_depth,
            )
        }
        ArchiveKind::TarBz2 => {
            let file = File::open(archive_path)?;
            let decoder = bzip2_rs::DecoderReader::new(BufReader::with_capacity(64 * 1024, file));
            scan_tar_stream(
                archive_path,
                &archive_display,
                BoundedArchiveReader::new(decoder, MAX_ARCHIVE_SCAN_BYTES),
                include_set,
                exclude_set,
                max_depth,
            )
        }
        ArchiveKind::TarZst => {
            let file = File::open(archive_path)?;
            let decoder =
                ruzstd::decoding::StreamingDecoder::new(BufReader::with_capacity(64 * 1024, file))
                    .map_err(|e| {
                        CoreError::ParseError(format!(
                            "无法读取 ZST 压缩包 {archive_display}: {e}"
                        ))
                    })?;
            scan_tar_stream(
                archive_path,
                &archive_display,
                BoundedArchiveReader::new(decoder, MAX_ARCHIVE_SCAN_BYTES),
                include_set,
                exclude_set,
                max_depth,
            )
        }
        ArchiveKind::Gzip => {
            let file = File::open(archive_path)?;
            let fs_mtime_ms = file
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            scan_gzip_from_reader(
                BufReader::with_capacity(64 * 1024, file),
                archive_path,
                &archive_display,
                fs_mtime_ms,
                include_set,
                exclude_set,
                max_depth,
            )
        }
        ArchiveKind::SevenZ => {
            let pw = password
                .map(sevenz_rust::Password::from)
                .unwrap_or_else(sevenz_rust::Password::empty);
            let reader = sevenz_rust::SevenZReader::open(archive_path, pw)
                .map_err(|e| map_sevenz_error(e, &archive_display, password.is_some()))?;
            scan_sevenz_from_reader(
                reader,
                archive_path,
                &archive_display,
                include_set,
                exclude_set,
                max_depth,
                password.is_some(),
                MAX_ARCHIVE_SCAN_BYTES,
            )
        }
        ArchiveKind::Rar => {
            let file = File::open(archive_path)?;
            scan_rar_from_reader(
                file,
                archive_path,
                &archive_display,
                include_set,
                exclude_set,
                max_depth,
                password.is_some(),
            )
        }
    }
}

fn scan_archive_from_bytes(
    archive_name: &str,
    archive_display: &str,
    bytes: &[u8],
    kind: ArchiveKind,
    password: Option<&str>,
    byte_budget: u64,
) -> CoreResult<BTreeMap<String, ScannedItem>> {
    let synthetic_path = PathBuf::from(archive_name);
    let scan_limit = byte_budget.min(MAX_ARCHIVE_SCAN_BYTES);
    match kind {
        ArchiveKind::Zip => scan_zip_from_reader(
            Cursor::new(bytes),
            &synthetic_path,
            archive_display,
            None,
            None,
            None,
        ),
        ArchiveKind::Tar => scan_tar_stream(
            &synthetic_path,
            archive_display,
            BoundedArchiveReader::new(Cursor::new(bytes), scan_limit),
            None,
            None,
            None,
        ),
        ArchiveKind::TarGz => {
            let decoder = GzDecoder::new(Cursor::new(bytes));
            scan_tar_stream(
                &synthetic_path,
                archive_display,
                BoundedArchiveReader::new(decoder, scan_limit),
                None,
                None,
                None,
            )
        }
        ArchiveKind::TarXz => {
            let xz_limit = scan_limit.min(MAX_XZ_DECOMPRESS_BYTES);
            let tar_bytes = decompress_xz_bounded(Cursor::new(bytes), xz_limit, archive_display)?;
            scan_tar_stream(
                &synthetic_path,
                archive_display,
                BoundedArchiveReader::new(Cursor::new(tar_bytes), xz_limit),
                None,
                None,
                None,
            )
        }
        ArchiveKind::TarBz2 => {
            let decoder = bzip2_rs::DecoderReader::new(Cursor::new(bytes));
            scan_tar_stream(
                &synthetic_path,
                archive_display,
                BoundedArchiveReader::new(decoder, scan_limit),
                None,
                None,
                None,
            )
        }
        ArchiveKind::TarZst => {
            let decoder = ruzstd::decoding::StreamingDecoder::new(Cursor::new(bytes)).map_err(
                |e| {
                    CoreError::ParseError(format!(
                        "无法读取嵌套 ZST 压缩包 {archive_display}: {e}"
                    ))
                },
            )?;
            scan_tar_stream(
                &synthetic_path,
                archive_display,
                BoundedArchiveReader::new(decoder, scan_limit),
                None,
                None,
                None,
            )
        }
        ArchiveKind::Gzip => scan_gzip_from_reader(
            Cursor::new(bytes),
            &synthetic_path,
            archive_display,
            0,
            None,
            None,
            None,
        ),
        ArchiveKind::SevenZ => {
            let pw = password
                .map(sevenz_rust::Password::from)
                .unwrap_or_else(sevenz_rust::Password::empty);
            let reader =
                sevenz_rust::SevenZReader::new(Cursor::new(bytes), bytes.len() as u64, pw)
                    .map_err(|e| map_sevenz_error(e, archive_display, password.is_some()))?;
            scan_sevenz_from_reader(
                reader,
                &synthetic_path,
                archive_display,
                None,
                None,
                None,
                password.is_some(),
                scan_limit,
            )
        }
        ArchiveKind::Rar => scan_rar_from_reader(
            Cursor::new(bytes),
            &synthetic_path,
            archive_display,
            None,
            None,
            None,
            password.is_some(),
        ),
    }
}

fn scan_zip_from_reader<R: Read + Seek>(
    reader: R,
    archive_path: &Path,
    archive_display: &str,
    include_set: Option<&GlobSet>,
    exclude_set: Option<&GlobSet>,
    max_depth: Option<usize>,
) -> CoreResult<BTreeMap<String, ScannedItem>> {
    let mut zip = zip::ZipArchive::new(reader).map_err(|e| {
        CoreError::ParseError(format!("无法读取 ZIP 压缩包 {archive_display}: {e}"))
    })?;
    if zip.len() > MAX_ARCHIVE_ENTRIES {
        return Err(CoreError::InvalidInput(format!(
            "ZIP 压缩包条目数 ({}) 超过安全上限 ({MAX_ARCHIVE_ENTRIES})",
            zip.len()
        )));
    }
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

        ensure_parent_dirs(&mut map, &trimmed, archive_path, archive_display);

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
                    is_executable: None,
                    posix_mode: None,
                    symlink_target: None,
                    win_attributes: None,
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
    archive_display: &str,
    reader: R,
    include_set: Option<&GlobSet>,
    exclude_set: Option<&GlobSet>,
    max_depth: Option<usize>,
) -> CoreResult<BTreeMap<String, ScannedItem>> {
    let mut tar = tar::Archive::new(reader);
    let entries = tar.entries().map_err(|e| {
        CoreError::ParseError(format!("无法读取 TAR 压缩包 {archive_display}: {e}"))
    })?;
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
            CoreError::ParseError(format!("解析 TAR 条目失败 {archive_display}: {e}"))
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

        ensure_parent_dirs(&mut map, &trimmed, archive_path, archive_display);

        let modified_ms = entry
            .header()
            .mtime()
            .ok()
            .map(|s| (s as i64).saturating_mul(1000))
            .unwrap_or(0);

        // Compute CRC32 + SHA-256 + binary-sniff in ONE single streaming pass so Binary/Sha256/
        // Rename/3-Way-Merge never re-decompress the tarball N times!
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
                    is_executable: None,
                    posix_mode: None,
                    symlink_target: None,
                    win_attributes: None,
                },
                source_root: archive_path.to_path_buf(),
                sha256,
                is_binary,
            },
        );
    }

    Ok(map)
}

pub(crate) fn gzip_inner_name(archive_path: &Path, header_name: Option<&[u8]>) -> String {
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

fn scan_gzip_from_reader<R: Read>(
    reader: R,
    archive_path: &Path,
    archive_display: &str,
    fallback_mtime_ms: i64,
    include_set: Option<&GlobSet>,
    exclude_set: Option<&GlobSet>,
    max_depth: Option<usize>,
) -> CoreResult<BTreeMap<String, ScannedItem>> {
    let mut decoder = GzDecoder::new(reader);
    let header_name = decoder
        .header()
        .and_then(|h| h.filename())
        .map(|b| b.to_vec());
    let header_mtime_ms = decoder
        .header()
        .map(|h| i64::from(h.mtime()).saturating_mul(1000))
        .filter(|&ms| ms > 0)
        .unwrap_or(fallback_mtime_ms);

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
            CoreError::ParseError(format!("无法读取 GZIP 文件 {archive_display}: {e}"))
        })?;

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
                is_executable: None,
                posix_mode: None,
                symlink_target: None,
                win_attributes: None,
            },
            source_root: archive_path.to_path_buf(),
            sha256: Some(sha256),
            is_binary: Some(is_binary),
        },
    );

    Ok(map)
}

#[allow(clippy::too_many_arguments)]
fn scan_sevenz_from_reader<R: Read + Seek>(
    mut reader: sevenz_rust::SevenZReader<R>,
    archive_path: &Path,
    archive_display: &str,
    include_set: Option<&GlobSet>,
    exclude_set: Option<&GlobSet>,
    max_depth: Option<usize>,
    had_password: bool,
    max_scan_bytes: u64,
) -> CoreResult<BTreeMap<String, ScannedItem>> {
    let total_entries = reader.archive().files.len();
    if total_entries > MAX_ARCHIVE_ENTRIES {
        return Err(CoreError::InvalidInput(format!(
            "7Z 压缩包条目数 ({total_entries}) 超过安全上限 ({MAX_ARCHIVE_ENTRIES})"
        )));
    }
    let mut map = BTreeMap::new();
    let mut cumulative_bytes = 0u64;
    let mut scan_err: Option<CoreError> = None;

    // Drains skipped solid-block entries under the cumulative byte budget so `sevenz_rust`
    // never decompresses an ignored/filtered bomb entry unboundedly into `io::sink()`.
    let drain_skipped =
        |entry_size: u64, data: &mut dyn Read, cum: &mut u64| -> Result<(), CoreError> {
            let remaining = max_scan_bytes.saturating_sub(*cum);
            if entry_size > remaining {
                return Err(CoreError::InvalidInput(
                    "7Z 累计解压字节数超出安全上限".into(),
                ));
            }
            let mut buf = [0u8; 32 * 1024];
            let mut seen = 0u64;
            loop {
                let n = data.read(&mut buf).map_err(|e| {
                    if had_password {
                        encrypted_archive_err(archive_display, true)
                    } else {
                        CoreError::Io(e)
                    }
                })?;
                if n == 0 {
                    break;
                }
                seen = seen.saturating_add(n as u64);
                if seen > remaining {
                    return Err(CoreError::InvalidInput(
                        "7Z 累计解压字节数超出安全上限".into(),
                    ));
                }
            }
            *cum = cum.saturating_add(seen);
            Ok(())
        };

    // Single streaming pass computes SHA-256 + CRC32 + binary-sniff for all entries in O(ArchiveSize).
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

            ensure_parent_dirs(&mut map, &trimmed, archive_path, archive_display);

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
                let budget = max_scan_bytes
                    .saturating_sub(cumulative_bytes)
                    .min(MAX_ARCHIVE_ENTRY_BYTES);
                match stream_digest_and_binary(data, budget) {
                    Ok((sz, crc, sha, bin)) => {
                        cumulative_bytes = cumulative_bytes.saturating_add(sz);
                        if cumulative_bytes > max_scan_bytes {
                            scan_err = Some(CoreError::InvalidInput(
                                "7Z 累计解压字节数超出安全上限".into(),
                            ));
                            return Ok(false);
                        }
                        (Some(crc), Some(sha), Some(bin))
                    }
                    Err(CoreError::Io(_)) if had_password => {
                        scan_err = Some(encrypted_archive_err(archive_display, true));
                        return Ok(false);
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
                        is_executable: None,
                        posix_mode: None,
                        symlink_target: None,
                        win_attributes: None,
                    },
                    source_root: archive_path.to_path_buf(),
                    sha256,
                    is_binary,
                },
            );
            Ok(true)
        })
        .map_err(|e| map_sevenz_error(e, archive_display, had_password))?;

    if let Some(err) = scan_err {
        return Err(err);
    }
    Ok(map)
}

/// Reads a single file entry from inside any supported archive (`.zip`/`.jar`/`.war`, `.tar`,
/// `.tar.gz`/`.tgz`, `.tar.xz`/`.txz`, `.tar.bz2`/`.tbz2`, `.tar.zst`/`.tzst`, `.gz`, `.7z`).
pub fn read_archive_entry_bytes(archive_path: &Path, entry_rel: &str) -> CoreResult<Vec<u8>> {
    read_archive_entry_bytes_with_password(archive_path, entry_rel, None)
}

/// Password-aware archive entry reader supporting encrypted ZIP (AES/ZipCrypto) and `.7z` (AES-256),
/// returning a `[CLEARDIFF_ARCHIVE_ENCRYPTED]` error when a password is missing or invalid.
pub fn read_archive_entry_bytes_with_password(
    archive_path: &Path,
    entry_rel: &str,
    password: Option<&str>,
) -> CoreResult<Vec<u8>> {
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
    let archive_display = clean_display_path(archive_path);

    match kind {
        ArchiveKind::Zip => read_zip_entry_with_password(archive_path, &target_rel, password),
        ArchiveKind::Tar => {
            let file = File::open(archive_path)?;
            read_tar_entry(
                &archive_display,
                BoundedArchiveReader::new(
                    BufReader::with_capacity(64 * 1024, file),
                    MAX_ARCHIVE_SCAN_BYTES,
                ),
                &target_rel,
                MAX_ARCHIVE_ENTRY_BYTES,
            )
        }
        ArchiveKind::TarGz => {
            let file = File::open(archive_path)?;
            let decoder = GzDecoder::new(BufReader::with_capacity(64 * 1024, file));
            read_tar_entry(
                &archive_display,
                BoundedArchiveReader::new(decoder, MAX_ARCHIVE_SCAN_BYTES),
                &target_rel,
                MAX_ARCHIVE_ENTRY_BYTES,
            )
        }
        ArchiveKind::TarXz => {
            let file = File::open(archive_path)?;
            let tar_bytes =
                decompress_xz_bounded(file, MAX_XZ_DECOMPRESS_BYTES, &archive_display)?;
            read_tar_entry(
                &archive_display,
                BoundedArchiveReader::new(Cursor::new(tar_bytes), MAX_XZ_DECOMPRESS_BYTES),
                &target_rel,
                MAX_ARCHIVE_ENTRY_BYTES,
            )
        }
        ArchiveKind::TarBz2 => {
            let file = File::open(archive_path)?;
            let decoder = bzip2_rs::DecoderReader::new(BufReader::with_capacity(64 * 1024, file));
            read_tar_entry(
                &archive_display,
                BoundedArchiveReader::new(decoder, MAX_ARCHIVE_SCAN_BYTES),
                &target_rel,
                MAX_ARCHIVE_ENTRY_BYTES,
            )
        }
        ArchiveKind::TarZst => {
            let file = File::open(archive_path)?;
            let decoder =
                ruzstd::decoding::StreamingDecoder::new(BufReader::with_capacity(64 * 1024, file))
                    .map_err(|e| {
                        CoreError::ParseError(format!(
                            "读取 ZST 压缩包失败 {archive_display}: {e}"
                        ))
                    })?;
            read_tar_entry(
                &archive_display,
                BoundedArchiveReader::new(decoder, MAX_ARCHIVE_SCAN_BYTES),
                &target_rel,
                MAX_ARCHIVE_ENTRY_BYTES,
            )
        }
        ArchiveKind::Gzip => {
            let file = File::open(archive_path)?;
            read_gzip_from_reader(
                BufReader::with_capacity(64 * 1024, file),
                archive_path,
                &archive_display,
                &target_rel,
                MAX_ARCHIVE_ENTRY_BYTES,
            )
        }
        ArchiveKind::SevenZ => {
            let pw = password
                .map(sevenz_rust::Password::from)
                .unwrap_or_else(sevenz_rust::Password::empty);
            let reader = sevenz_rust::SevenZReader::open(archive_path, pw)
                .map_err(|e| map_sevenz_error(e, &archive_display, password.is_some()))?;
            read_sevenz_from_reader(
                reader,
                &archive_display,
                &target_rel,
                password.is_some(),
                MAX_ARCHIVE_ENTRY_BYTES,
                MAX_ARCHIVE_SCAN_BYTES,
            )
        }
        ArchiveKind::Rar => read_rar_entry_from_path(
            archive_path,
            &archive_display,
            &target_rel,
            password,
            MAX_ARCHIVE_ENTRY_BYTES,
        ),
    }
}

fn read_archive_entry_from_bytes(
    archive_name: &str,
    archive_display: &str,
    bytes: &[u8],
    kind: ArchiveKind,
    entry_rel: &str,
    password: Option<&str>,
    max_bytes: u64,
) -> CoreResult<Vec<u8>> {
    let target_rel = normalize_archive_rel(entry_rel).ok_or_else(|| {
        CoreError::PermissionDenied(format!(
            "非法的嵌套压缩包条目路径 / Invalid nested archive entry path: {entry_rel}"
        ))
    })?;
    let synthetic_path = PathBuf::from(archive_name);
    let scan_cap = max_bytes.min(MAX_ARCHIVE_SCAN_BYTES);

    match kind {
        ArchiveKind::Zip => {
            let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| {
                CoreError::ParseError(format!("读取嵌套 ZIP 失败 ({archive_display}): {e}"))
            })?;
            read_from_zip_handle_with_password(&mut zip, archive_display, &target_rel, password, max_bytes)
        }
        ArchiveKind::Tar => read_tar_entry(
            archive_display,
            BoundedArchiveReader::new(Cursor::new(bytes), scan_cap),
            &target_rel,
            max_bytes,
        ),
        ArchiveKind::TarGz => {
            let decoder = GzDecoder::new(Cursor::new(bytes));
            read_tar_entry(
                archive_display,
                BoundedArchiveReader::new(decoder, scan_cap),
                &target_rel,
                max_bytes,
            )
        }
        ArchiveKind::TarXz => {
            let xz_cap = scan_cap.min(MAX_XZ_DECOMPRESS_BYTES);
            let tar_bytes = decompress_xz_bounded(Cursor::new(bytes), xz_cap, archive_display)?;
            read_tar_entry(
                archive_display,
                BoundedArchiveReader::new(Cursor::new(tar_bytes), xz_cap),
                &target_rel,
                max_bytes,
            )
        }
        ArchiveKind::TarBz2 => {
            let decoder = bzip2_rs::DecoderReader::new(Cursor::new(bytes));
            read_tar_entry(
                archive_display,
                BoundedArchiveReader::new(decoder, scan_cap),
                &target_rel,
                max_bytes,
            )
        }
        ArchiveKind::TarZst => {
            let decoder = ruzstd::decoding::StreamingDecoder::new(Cursor::new(bytes)).map_err(
                |e| {
                    CoreError::ParseError(format!(
                        "读取嵌套 ZST 失败 ({archive_display}): {e}"
                    ))
                },
            )?;
            read_tar_entry(
                archive_display,
                BoundedArchiveReader::new(decoder, scan_cap),
                &target_rel,
                max_bytes,
            )
        }
        ArchiveKind::Gzip => read_gzip_from_reader(
            Cursor::new(bytes),
            &synthetic_path,
            archive_display,
            &target_rel,
            max_bytes,
        ),
        ArchiveKind::SevenZ => {
            let pw = password
                .map(sevenz_rust::Password::from)
                .unwrap_or_else(sevenz_rust::Password::empty);
            let reader =
                sevenz_rust::SevenZReader::new(Cursor::new(bytes), bytes.len() as u64, pw)
                    .map_err(|e| map_sevenz_error(e, archive_display, password.is_some()))?;
            read_sevenz_from_reader(
                reader,
                archive_display,
                &target_rel,
                password.is_some(),
                max_bytes,
                scan_cap,
            )
        }
        ArchiveKind::Rar => read_rar_entry_from_bytes(
            archive_display,
            bytes,
            &target_rel,
            password,
            max_bytes,
        ),
    }
}

/// Reads a file entry from a potentially multi-level nested archive virtual path such as
/// `outer.zip!/inner.tar.gz!/dir/file.txt`, enforcing [`MAX_NESTED_ARCHIVE_DEPTH`] (4)
/// and [`MAX_NESTED_ARCHIVE_TOTAL_BYTES`] (128 MiB).
pub fn read_nested_archive_entry_bytes(
    virtual_path: &str,
    password: Option<&str>,
) -> CoreResult<Vec<u8>> {
    let parts = split_nested_archive_virtual_path(virtual_path).ok_or_else(|| {
        CoreError::InvalidInput(format!(
            "无效的嵌套压缩包虚拟路径 / Invalid nested archive virtual path: {virtual_path}"
        ))
    })?;
    if parts.len() < 2 {
        return Err(CoreError::InvalidInput(format!(
            "虚拟路径缺少内部条目 / Virtual archive path missing inner entry: {virtual_path}"
        )));
    }
    let layer_count = parts.len() - 1;
    if layer_count > MAX_NESTED_ARCHIVE_DEPTH {
        return Err(CoreError::InvalidInput(format!(
            "嵌套压缩包层级 ({layer_count}) 超过安全上限 ({MAX_NESTED_ARCHIVE_DEPTH})"
        )));
    }
    if parts.len() == 2 {
        return read_archive_entry_bytes_with_password(Path::new(parts[0]), parts[1], password);
    }

    let outer_path = Path::new(parts[0]);
    let mut current_bytes =
        read_archive_entry_bytes_with_password(outer_path, parts[1], password)?;
    let mut cumulative_bytes = current_bytes.len() as u64;
    if cumulative_bytes > MAX_NESTED_ARCHIVE_TOTAL_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "嵌套压缩包累计解包体积超过安全上限 ({} MB)",
            MAX_NESTED_ARCHIVE_TOTAL_BYTES / (1024 * 1024)
        )));
    }

    let mut display_acc = format!("{}!/{}", clean_display_path(outer_path), parts[1]);
    for idx in 1..(parts.len() - 1) {
        let container_name = parts[idx];
        let next_inner = parts[idx + 1];
        let kind = archive_kind_from_name(container_name).ok_or_else(|| {
            CoreError::InvalidInput(format!(
                "嵌套路径中间层不是受支持的压缩包 / Unsupported nested archive layer: {container_name}"
            ))
        })?;
        let remaining = MAX_NESTED_ARCHIVE_TOTAL_BYTES.saturating_sub(cumulative_bytes);
        if remaining == 0 {
            return Err(CoreError::FileTooLarge(format!(
                "嵌套压缩包累计解包体积超过安全上限 ({} MB)",
                MAX_NESTED_ARCHIVE_TOTAL_BYTES / (1024 * 1024)
            )));
        }
        let next_bytes = read_archive_entry_from_bytes(
            container_name,
            &display_acc,
            &current_bytes,
            kind,
            next_inner,
            password,
            remaining,
        )?;
        cumulative_bytes = cumulative_bytes.saturating_add(next_bytes.len() as u64);
        if cumulative_bytes > MAX_NESTED_ARCHIVE_TOTAL_BYTES {
            return Err(CoreError::FileTooLarge(format!(
                "嵌套压缩包累计解包体积超过安全上限 ({} MB)",
                MAX_NESTED_ARCHIVE_TOTAL_BYTES / (1024 * 1024)
            )));
        }
        display_acc = format!("{display_acc}!/{next_inner}");
        current_bytes = next_bytes;
    }

    Ok(current_bytes)
}

/// Lists entries inside either a top-level archive (`outer.zip`) or a nested archive
/// virtual path (`outer.zip!/inner.tar.gz`, `outer.zip!/a.tar.gz!/b.7z`), enforcing
/// [`MAX_NESTED_ARCHIVE_DEPTH`] (4) and [`MAX_NESTED_ARCHIVE_TOTAL_BYTES`] (128 MiB).
pub fn list_nested_archive_entries(
    virtual_archive_path: &str,
    password: Option<&str>,
) -> CoreResult<Vec<NestedArchiveEntry>> {
    let trimmed = virtual_archive_path.trim().trim_end_matches("!/");
    if trimmed.is_empty() {
        return Err(CoreError::InvalidInput("压缩包路径不能为空".into()));
    }

    let scanned = if let Some(parts) = split_nested_archive_virtual_path(trimmed) {
        if parts.len() > MAX_NESTED_ARCHIVE_DEPTH {
            return Err(CoreError::InvalidInput(format!(
                "嵌套压缩包层级 ({}) 超过安全上限 ({MAX_NESTED_ARCHIVE_DEPTH})",
                parts.len()
            )));
        }
        let target_container_name = *parts.last().ok_or_else(|| {
            CoreError::InvalidInput("无效的嵌套压缩包路径".into())
        })?;
        let target_kind = archive_kind_from_name(target_container_name).ok_or_else(|| {
            CoreError::InvalidInput(format!(
                "目标条目不是受支持的压缩包格式: {target_container_name}"
            ))
        })?;
        let target_bytes = read_nested_archive_entry_bytes(trimmed, password)?;
        let remaining = MAX_NESTED_ARCHIVE_TOTAL_BYTES
            .saturating_sub(target_bytes.len() as u64)
            .max(1);
        scan_archive_from_bytes(
            target_container_name,
            trimmed,
            &target_bytes,
            target_kind,
            password,
            remaining,
        )?
    } else {
        let p = Path::new(trimmed);
        validate_path(p)?;
        scan_archive_with_password(p, None, None, None, password)?
    };

    let mut out: Vec<NestedArchiveEntry> = scanned
        .into_values()
        .map(|item| {
            let is_nested_archive =
                !item.meta.is_dir && archive_kind_from_name(&item.rel_path).is_some();
            NestedArchiveEntry {
                rel_path: item.rel_path,
                full_virtual_path: item.meta.full_path,
                is_dir: item.meta.is_dir,
                is_nested_archive,
                size: item.meta.size,
                modified_ms: item.meta.modified_ms,
                crc32: item.meta.crc32,
            }
        })
        .collect();
    out.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    Ok(out)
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

fn read_from_zip_handle_with_password<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    archive_display: &str,
    target_rel: &str,
    password: Option<&str>,
    max_bytes: u64,
) -> CoreResult<Vec<u8>> {
    let label = format!("{archive_display}!/{target_rel}");
    let had_password = password.is_some();

    // Fast path: direct lookup by canonical relative path (scoped so the
    // mutable borrow of `zip` ends before the fallback index scan).
    {
        let direct_res = match password {
            Some(pw) => zip.by_name_decrypt(target_rel, pw.as_bytes()),
            None => zip.by_name(target_rel),
        };
        match direct_res {
            Ok(entry) => {
                if entry.is_dir() {
                    return Err(CoreError::InvalidInput(format!(
                        "条目是目录而非文件: {label}"
                    )));
                }
                let is_encrypted = entry.encrypted();
                return read_zip_entry_bounded(entry, max_bytes, &label, is_encrypted, had_password);
            }
            Err(zip::result::ZipError::FileNotFound) => {}
            Err(e) => return Err(map_zip_open_error(e, &label, had_password)),
        }
    }

    // Fallback: check entry name from central directory before seeking to local header
    for i in 0..zip.len() {
        let Some(raw_name) = zip.name_for_index(i) else {
            continue;
        };
        if normalize_archive_rel(raw_name).as_deref() != Some(target_rel) {
            continue;
        }
        let idx_res = match password {
            Some(pw) => zip.by_index_decrypt(i, pw.as_bytes()),
            None => zip.by_index(i),
        };
        let entry = idx_res.map_err(|e| map_zip_open_error(e, &label, had_password))?;
        if entry.is_dir() {
            continue;
        }
        let is_encrypted = entry.encrypted();
        return read_zip_entry_bounded(entry, max_bytes, &label, is_encrypted, had_password);
    }

    Err(CoreError::NotFound(label))
}

fn read_zip_entry_with_password(
    archive_path: &Path,
    target_rel: &str,
    password: Option<&str>,
) -> CoreResult<Vec<u8>> {
    let archive_display = clean_display_path(archive_path);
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
                return read_from_zip_handle_with_password(
                    &mut cache[0].archive,
                    &archive_display,
                    target_rel,
                    password,
                    MAX_ARCHIVE_ENTRY_BYTES,
                );
            }
        }

        let file = File::open(archive_path)?;
        let mut zip = zip::ZipArchive::new(file)
            .map_err(|e| CoreError::ParseError(format!("读取 ZIP 压缩包失败: {e}")))?;
        let result = read_from_zip_handle_with_password(
            &mut zip,
            &archive_display,
            target_rel,
            password,
            MAX_ARCHIVE_ENTRY_BYTES,
        );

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
    archive_display: &str,
    reader: R,
    target_rel: &str,
    max_entry_bytes: u64,
) -> CoreResult<Vec<u8>> {
    let mut tar = tar::Archive::new(reader);
    let label = format!("{archive_display}!/{target_rel}");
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
            return read_bounded(entry, max_entry_bytes, &label);
        }
    }

    Err(CoreError::NotFound(label))
}

fn read_gzip_from_reader<R: Read>(
    reader: R,
    archive_path: &Path,
    archive_display: &str,
    target_rel: &str,
    max_entry_bytes: u64,
) -> CoreResult<Vec<u8>> {
    let decoder = GzDecoder::new(reader);
    let header_name = decoder
        .header()
        .and_then(|h| h.filename())
        .map(|b| b.to_vec());
    let expected = gzip_inner_name(archive_path, header_name.as_deref());
    let label = format!("{archive_display}!/{target_rel}");
    if expected != target_rel {
        return Err(CoreError::NotFound(label));
    }
    read_bounded(decoder, max_entry_bytes, &label)
}

fn read_sevenz_from_reader<R: Read + Seek>(
    mut reader: sevenz_rust::SevenZReader<R>,
    archive_display: &str,
    target_rel: &str,
    had_password: bool,
    max_entry_bytes: u64,
    max_scan_bytes: u64,
) -> CoreResult<Vec<u8>> {
    if reader.archive().files.len() > MAX_ARCHIVE_ENTRIES {
        return Err(CoreError::InvalidInput(format!(
            "7Z 压缩包条目数超出上限 ({MAX_ARCHIVE_ENTRIES})"
        )));
    }
    let label = format!("{archive_display}!/{target_rel}");
    let mut found: Option<CoreResult<Vec<u8>>> = None;
    let mut cumulative_bytes = 0u64;

    reader
        .for_each_entries(|entry, data| {
            if entry.is_directory() || entry.is_anti_item() {
                return Ok(true);
            }
            if normalize_archive_rel(entry.name()).as_deref() == Some(target_rel) {
                let res = match read_bounded(data, max_entry_bytes, &label) {
                    Ok(bytes) => Ok(bytes),
                    Err(CoreError::Io(_)) if had_password => {
                        Err(encrypted_archive_err(&label, true))
                    }
                    Err(other) => Err(other),
                };
                found = Some(res);
                return Ok(false);
            }
            // Enforce cumulative decompressed byte budget across skipped preceding entries
            let remaining = max_scan_bytes.saturating_sub(cumulative_bytes);
            if entry.size() > remaining {
                found = Some(Err(CoreError::InvalidInput(
                    "7Z 累计解压字节数超出安全上限".into(),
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
                                "7Z 累计解压字节数超出安全上限".into(),
                            )));
                            return Ok(false);
                        }
                    }
                    Err(e) => {
                        found = Some(Err(if had_password {
                            encrypted_archive_err(&label, true)
                        } else {
                            CoreError::Io(e)
                        }));
                        return Ok(false);
                    }
                }
            }
            cumulative_bytes = cumulative_bytes.saturating_add(seen);
            Ok(true)
        })
        .map_err(|e| map_sevenz_error(e, &label, had_password))?;

    found.unwrap_or(Err(CoreError::NotFound(label)))
}

// ---------------------------------------------------------------------------
// Read-only RAR4 / RAR5 Archive Support (Pure-Rust header lister & stored
// reader + bounded system unrar / 7z / bsdtar extractor for compressed entries)
// ---------------------------------------------------------------------------

const RAR4_MAGIC: &[u8; 7] = b"Rar!\x1a\x07\x00";
const RAR5_MAGIC: &[u8; 8] = b"Rar!\x1a\x07\x01\x00";
const RAR_MAX_HEADER_BYTES: u64 = 4 * 1024 * 1024;
const RAR_UNPACK_TIMEOUT: Duration = Duration::from_secs(30);
const RAR_STDERR_CAP: u64 = 64 * 1024;

#[derive(Debug, Clone)]
struct RarEntryMeta {
    raw_name: String,
    norm_rel: String,
    is_dir: bool,
    unpacked_size: u64,
    packed_size: u64,
    data_offset: u64,
    modified_ms: i64,
    crc32: Option<u32>,
    is_stored: bool,
    is_encrypted: bool,
    is_split: bool,
}

fn dos_datetime_to_millis(ftime: u32) -> i64 {
    if ftime == 0 {
        return 0;
    }
    let second = (ftime & 0x1F) * 2;
    let minute = (ftime >> 5) & 0x3F;
    let hour = (ftime >> 11) & 0x1F;
    let day = (ftime >> 16) & 0x1F;
    let month = (ftime >> 21) & 0x0F;
    let year = 1980 + ((ftime >> 25) & 0x7F) as i32;
    chrono::NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|d| d.and_hms_opt(hour, minute, second.min(59)))
        .map(|ndt| {
            use chrono::TimeZone;
            chrono::Local
                .from_local_datetime(&ndt)
                .earliest()
                .map(|local_dt| local_dt.timestamp_millis())
                .unwrap_or_else(|| ndt.and_utc().timestamp_millis())
        })
        .unwrap_or(0)
}

fn decode_rar4_unicode_name(raw: &[u8]) -> String {
    let Some(nul_pos) = raw.iter().position(|&b| b == 0) else {
        return String::from_utf8_lossy(raw).into_owned();
    };
    let std_name = &raw[..nul_pos];
    let enc = &raw[nul_pos + 1..];
    if enc.is_empty() {
        return String::from_utf8_lossy(std_name).into_owned();
    }

    let high_byte = u16::from(enc[0]);
    let mut enc_pos = 1usize;
    let mut name_pos = 0usize;
    let mut flags: u8 = 0;
    let mut flag_bits: u8 = 0;
    let mut out: Vec<u16> = Vec::with_capacity(std_name.len().min(512));

    while enc_pos < enc.len() && out.len() < 4096 {
        if flag_bits == 0 {
            flags = enc[enc_pos];
            enc_pos += 1;
            flag_bits = 8;
        }
        let op = flags >> 6;
        flags <<= 2;
        flag_bits -= 2;

        match op {
            0 => {
                let Some(&lo) = enc.get(enc_pos) else { break };
                enc_pos += 1;
                out.push(u16::from(lo));
            }
            1 => {
                let Some(&lo) = enc.get(enc_pos) else { break };
                enc_pos += 1;
                out.push((high_byte << 8) | u16::from(lo));
            }
            2 => {
                let Some(&lo) = enc.get(enc_pos) else { break };
                let Some(&hi) = enc.get(enc_pos + 1) else {
                    break;
                };
                enc_pos += 2;
                out.push(u16::from_le_bytes([lo, hi]));
            }
            _ => {
                let Some(&len_byte) = enc.get(enc_pos) else {
                    break;
                };
                enc_pos += 1;
                let count = usize::from(len_byte & 0x7F) + 2;
                if (len_byte & 0x80) != 0 {
                    let Some(&correction) = enc.get(enc_pos) else {
                        break;
                    };
                    enc_pos += 1;
                    for _ in 0..count {
                        let Some(&base) = std_name.get(name_pos) else {
                            break;
                        };
                        name_pos += 1;
                        let lo = base.wrapping_add(correction);
                        out.push((high_byte << 8) | u16::from(lo));
                    }
                } else {
                    for _ in 0..count {
                        let Some(&base) = std_name.get(name_pos) else {
                            break;
                        };
                        name_pos += 1;
                        out.push(u16::from(base));
                    }
                }
            }
        }
    }

    if out.is_empty() {
        String::from_utf8_lossy(std_name).into_owned()
    } else {
        String::from_utf16_lossy(&out)
    }
}

fn read_rar5_vint(slice: &[u8], pos: &mut usize) -> Option<u64> {
    let mut val = 0u64;
    for shift in (0..70u32).step_by(7) {
        let b = *slice.get(*pos)?;
        *pos += 1;
        let low = u64::from(b & 0x7F);
        if shift == 63 && low > 1 {
            return None;
        }
        val |= low << shift;
        if (b & 0x80) == 0 {
            return Some(val);
        }
    }
    None
}

fn read_u32_le_slice(slice: &[u8], pos: &mut usize) -> Option<u32> {
    let end = pos.checked_add(4)?;
    let bytes: [u8; 4] = slice.get(*pos..end)?.try_into().ok()?;
    *pos = end;
    Some(u32::from_le_bytes(bytes))
}

fn read_u64_le_slice(slice: &[u8], pos: &mut usize) -> Option<u64> {
    let end = pos.checked_add(8)?;
    let bytes: [u8; 8] = slice.get(*pos..end)?.try_into().ok()?;
    *pos = end;
    Some(u64::from_le_bytes(bytes))
}

fn read_exact_or_eof<R: Read>(reader: &mut R, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut total = 0usize;
    while total < buf.len() {
        match reader.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(total)
}

fn parse_rar4_entries<R: Read + Seek>(
    reader: &mut R,
    file_len: u64,
    archive_display: &str,
    had_password: bool,
) -> CoreResult<Vec<RarEntryMeta>> {
    let mut entries = Vec::new();
    let mut offset: u64 = 7;

    while offset.saturating_add(7) <= file_len {
        reader.seek(SeekFrom::Start(offset))?;
        let mut common = [0u8; 7];
        if read_exact_or_eof(reader, &mut common)? < 7 {
            break;
        }
        let head_type = common[2];
        let flags = u16::from_le_bytes([common[3], common[4]]);
        let head_size = u64::from(u16::from_le_bytes([common[5], common[6]]));
        if head_size < 7 {
            return Err(CoreError::ParseError(format!(
                "RAR4 文件头长度无效 ({head_size}): {archive_display}"
            )));
        }
        let Some(header_end) = offset.checked_add(head_size) else {
            break;
        };
        if header_end > file_len {
            break;
        }

        match head_type {
            0x73 => {
                // MAIN_HEAD
                if (flags & 0x0080) != 0 {
                    return Err(encrypted_archive_err(archive_display, had_password));
                }
                let mut add_size = 0u64;
                if (flags & 0x8000) != 0 && head_size >= 11 {
                    let mut extra = [0u8; 4];
                    if read_exact_or_eof(reader, &mut extra)? == 4 {
                        add_size = u64::from(u32::from_le_bytes(extra));
                    }
                }
                let Some(next) = header_end.checked_add(add_size) else {
                    break;
                };
                offset = next;
            }
            0x7B => {
                // ENDARC_HEAD
                break;
            }
            0x74 => {
                // FILE_HEAD
                if head_size < 32 {
                    return Err(CoreError::ParseError(format!(
                        "RAR4 文件条目头长度不足 ({head_size}): {archive_display}"
                    )));
                }
                let body_len = (head_size - 7) as usize;
                let mut body = vec![0u8; body_len];
                reader.read_exact(&mut body)?;

                let pack_lo = u32::from_le_bytes([body[0], body[1], body[2], body[3]]);
                let unp_lo = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
                let host_os = body[8];
                let file_crc = u32::from_le_bytes([body[9], body[10], body[11], body[12]]);
                let ftime = u32::from_le_bytes([body[13], body[14], body[15], body[16]]);
                let method = body[18];
                let name_size = usize::from(u16::from_le_bytes([body[19], body[20]]));
                let attr = u32::from_le_bytes([body[21], body[22], body[23], body[24]]);

                let mut pos = 25usize;
                let (packed_size, unpacked_size) = if (flags & 0x0100) != 0 {
                    let Some(pack_hi) = read_u32_le_slice(&body, &mut pos) else {
                        break;
                    };
                    let Some(unp_hi) = read_u32_le_slice(&body, &mut pos) else {
                        break;
                    };
                    (
                        (u64::from(pack_hi) << 32) | u64::from(pack_lo),
                        (u64::from(unp_hi) << 32) | u64::from(unp_lo),
                    )
                } else {
                    (u64::from(pack_lo), u64::from(unp_lo))
                };

                let Some(name_end) = pos.checked_add(name_size) else {
                    break;
                };
                if name_end > body.len() {
                    break;
                }
                let name_bytes = &body[pos..name_end];
                let raw_name = if (flags & 0x0200) != 0 {
                    decode_rar4_unicode_name(name_bytes)
                } else {
                    String::from_utf8_lossy(name_bytes).into_owned()
                };

                let is_dir = (flags & 0x00E0) == 0x00E0
                    || ((host_os == 0 || host_os == 2) && (attr & 0x10) != 0)
                    || (host_os == 3 && (attr & 0xF000) == 0x4000);
                let is_encrypted = (flags & 0x0004) != 0;
                let is_split = (flags & 0x0003) != 0;
                let is_stored = method == 0x30;
                let modified_ms = dos_datetime_to_millis(ftime);

                if let Some(norm_rel) = normalize_archive_rel(&raw_name) {
                    if entries.len() >= MAX_ARCHIVE_ENTRIES {
                        return Err(CoreError::InvalidInput(format!(
                            "RAR 压缩包条目数超出安全上限 ({MAX_ARCHIVE_ENTRIES})"
                        )));
                    }
                    entries.push(RarEntryMeta {
                        raw_name,
                        norm_rel,
                        is_dir,
                        unpacked_size: if is_dir { 0 } else { unpacked_size },
                        packed_size,
                        data_offset: header_end,
                        modified_ms,
                        crc32: if is_dir { None } else { Some(file_crc) },
                        is_stored,
                        is_encrypted,
                        is_split,
                    });
                }

                let Some(next) = header_end.checked_add(packed_size) else {
                    break;
                };
                offset = next;
            }
            0x7A => {
                // NEWSUB_HEAD: packed size at bytes 7..11 (+ high 32 bits if LHD_LARGE)
                let mut add_size = 0u64;
                if head_size >= 11 {
                    let body_len = (head_size - 7) as usize;
                    let mut body = vec![0u8; body_len];
                    reader.read_exact(&mut body)?;
                    let pack_lo = u32::from_le_bytes([body[0], body[1], body[2], body[3]]);
                    add_size = if (flags & 0x0100) != 0 && body.len() >= 29 {
                        let pack_hi =
                            u32::from_le_bytes([body[25], body[26], body[27], body[28]]);
                        (u64::from(pack_hi) << 32) | u64::from(pack_lo)
                    } else {
                        u64::from(pack_lo)
                    };
                }
                let Some(next) = header_end.checked_add(add_size) else {
                    break;
                };
                offset = next;
            }
            _ => {
                let mut add_size = 0u64;
                if (flags & 0x8000) != 0 && head_size >= 11 {
                    let mut extra = [0u8; 4];
                    if read_exact_or_eof(reader, &mut extra)? == 4 {
                        add_size = u64::from(u32::from_le_bytes(extra));
                    }
                }
                let Some(next) = header_end.checked_add(add_size) else {
                    break;
                };
                offset = next;
            }
        }
    }

    Ok(entries)
}

fn parse_rar5_extra_area(extra: &[u8], modified_ms: &mut i64, is_encrypted: &mut bool) {
    let mut pos = 0usize;
    while pos < extra.len() {
        let Some(rec_size) = read_rar5_vint(extra, &mut pos) else {
            break;
        };
        let Ok(rec_len) = usize::try_from(rec_size) else {
            break;
        };
        let Some(rec_end) = pos.checked_add(rec_len) else {
            break;
        };
        if rec_end > extra.len() {
            break;
        }
        let rec = &extra[pos..rec_end];
        pos = rec_end;

        let mut rpos = 0usize;
        let Some(rec_type) = read_rar5_vint(rec, &mut rpos) else {
            continue;
        };
        match rec_type {
            0x01 => {
                // FHEXTRA_CRYPT
                *is_encrypted = true;
            }
            0x03 if *modified_ms == 0 => {
                // FHEXTRA_HTIME
                if let Some(hflags) = read_rar5_vint(rec, &mut rpos) {
                    let is_unix = (hflags & 0x01) != 0;
                    let has_mtime = (hflags & 0x02) != 0;
                    if has_mtime {
                        if is_unix {
                            if let Some(secs) = read_u32_le_slice(rec, &mut rpos) {
                                *modified_ms = i64::from(secs).saturating_mul(1000);
                            }
                        } else if let Some(ft) = read_u64_le_slice(rec, &mut rpos) {
                            const WINDOWS_EPOCH_DIFF_100NS: u64 = 116_444_736_000_000_000;
                            if ft >= WINDOWS_EPOCH_DIFF_100NS {
                                *modified_ms = ((ft - WINDOWS_EPOCH_DIFF_100NS) / 10_000) as i64;
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn parse_rar5_entries<R: Read + Seek>(
    reader: &mut R,
    file_len: u64,
    archive_display: &str,
    had_password: bool,
) -> CoreResult<Vec<RarEntryMeta>> {
    let mut entries = Vec::new();
    let mut offset: u64 = 8;

    while offset.saturating_add(6) <= file_len {
        reader.seek(SeekFrom::Start(offset))?;
        let mut lead = [0u8; 14];
        let got = read_exact_or_eof(reader, &mut lead)?;
        if got < 6 {
            break;
        }
        let mut lead_pos = 4usize; // skip 4-byte HEAD_CRC32
        let Some(head_size) = read_rar5_vint(&lead[..got], &mut lead_pos) else {
            return Err(CoreError::ParseError(format!(
                "RAR5 文件头长度编码无效: {archive_display}"
            )));
        };
        if head_size == 0 || head_size > RAR_MAX_HEADER_BYTES {
            return Err(CoreError::ParseError(format!(
                "RAR5 文件头长度超出有效范围 ({head_size}): {archive_display}"
            )));
        }
        let body_start = offset.saturating_add(lead_pos as u64);
        let Some(header_end) = body_start.checked_add(head_size) else {
            break;
        };
        if header_end > file_len {
            break;
        }

        reader.seek(SeekFrom::Start(body_start))?;
        let mut body = vec![0u8; head_size as usize];
        reader.read_exact(&mut body)?;

        let mut pos = 0usize;
        let Some(head_type) = read_rar5_vint(&body, &mut pos) else {
            break;
        };
        let Some(head_flags) = read_rar5_vint(&body, &mut pos) else {
            break;
        };
        let extra_size = if (head_flags & 0x0001) != 0 {
            let Some(es) = read_rar5_vint(&body, &mut pos) else {
                break;
            };
            es
        } else {
            0
        };
        let data_size = if (head_flags & 0x0002) != 0 {
            let Some(ds) = read_rar5_vint(&body, &mut pos) else {
                break;
            };
            ds
        } else {
            0
        };

        match head_type {
            4 => {
                // HEAD_CRYPT (archive header encryption)
                return Err(encrypted_archive_err(archive_display, had_password));
            }
            5 => {
                // HEAD_ENDARC
                break;
            }
            2 => {
                // HEAD_FILE
                let Some(file_flags) = read_rar5_vint(&body, &mut pos) else {
                    break;
                };
                let Some(unpacked_size) = read_rar5_vint(&body, &mut pos) else {
                    break;
                };
                let Some(_attributes) = read_rar5_vint(&body, &mut pos) else {
                    break;
                };
                let mut modified_ms = if (file_flags & 0x0002) != 0 {
                    let Some(utime) = read_u32_le_slice(&body, &mut pos) else {
                        break;
                    };
                    i64::from(utime).saturating_mul(1000)
                } else {
                    0
                };
                let crc32 = if (file_flags & 0x0004) != 0 {
                    let Some(c) = read_u32_le_slice(&body, &mut pos) else {
                        break;
                    };
                    Some(c)
                } else {
                    None
                };
                let Some(comp_info) = read_rar5_vint(&body, &mut pos) else {
                    break;
                };
                let method = (comp_info >> 7) & 0x07;
                let is_stored = method == 0;
                let Some(_host_os) = read_rar5_vint(&body, &mut pos) else {
                    break;
                };
                let Some(name_len_u64) = read_rar5_vint(&body, &mut pos) else {
                    break;
                };
                let Ok(name_len) = usize::try_from(name_len_u64) else {
                    break;
                };
                let Some(name_end) = pos.checked_add(name_len) else {
                    break;
                };
                if name_end > body.len() {
                    break;
                }
                let raw_name = String::from_utf8_lossy(&body[pos..name_end]).into_owned();
                pos = name_end;

                let mut is_encrypted = false;
                if extra_size > 0 {
                    if let Ok(es) = usize::try_from(extra_size) {
                        if es <= body.len().saturating_sub(pos) {
                            let extra_start = body.len() - es;
                            parse_rar5_extra_area(
                                &body[extra_start..],
                                &mut modified_ms,
                                &mut is_encrypted,
                            );
                        }
                    }
                }

                let is_dir = (file_flags & 0x0001) != 0;
                let is_split = (head_flags & 0x0018) != 0;

                if let Some(norm_rel) = normalize_archive_rel(&raw_name) {
                    if entries.len() >= MAX_ARCHIVE_ENTRIES {
                        return Err(CoreError::InvalidInput(format!(
                            "RAR 压缩包条目数超出安全上限 ({MAX_ARCHIVE_ENTRIES})"
                        )));
                    }
                    entries.push(RarEntryMeta {
                        raw_name,
                        norm_rel,
                        is_dir,
                        unpacked_size: if is_dir { 0 } else { unpacked_size },
                        packed_size: data_size,
                        data_offset: header_end,
                        modified_ms,
                        crc32: if is_dir { None } else { crc32 },
                        is_stored,
                        is_encrypted,
                        is_split,
                    });
                }
            }
            _ => {}
        }

        let Some(next) = header_end.checked_add(data_size) else {
            break;
        };
        offset = next;
    }

    Ok(entries)
}

fn parse_rar_entries<R: Read + Seek>(
    reader: &mut R,
    archive_display: &str,
    had_password: bool,
) -> CoreResult<Vec<RarEntryMeta>> {
    let file_len = reader.seek(SeekFrom::End(0))?;
    reader.seek(SeekFrom::Start(0))?;
    let mut magic = [0u8; 8];
    let got = read_exact_or_eof(reader, &mut magic)?;
    if got >= 8 && &magic == RAR5_MAGIC {
        parse_rar5_entries(reader, file_len, archive_display, had_password)
    } else if got >= 7 && &magic[..7] == RAR4_MAGIC {
        parse_rar4_entries(reader, file_len, archive_display, had_password)
    } else {
        Err(CoreError::ParseError(format!(
            "无法识别的 RAR 压缩包格式头 / Invalid RAR archive signature: {archive_display}"
        )))
    }
}

fn scan_rar_from_reader<R: Read + Seek>(
    mut reader: R,
    archive_path: &Path,
    archive_display: &str,
    include_set: Option<&GlobSet>,
    exclude_set: Option<&GlobSet>,
    max_depth: Option<usize>,
    had_password: bool,
) -> CoreResult<BTreeMap<String, ScannedItem>> {
    let parsed = parse_rar_entries(&mut reader, archive_display, had_password)?;
    let mut map = BTreeMap::new();
    for entry in parsed {
        if exceeds_depth(&entry.norm_rel, max_depth)
            || is_excluded(&entry.norm_rel, exclude_set)
            || !is_included(&entry.norm_rel, entry.is_dir, include_set)
        {
            continue;
        }
        ensure_parent_dirs(&mut map, &entry.norm_rel, archive_path, archive_display);
        map.insert(
            entry.norm_rel.clone(),
            ScannedItem {
                rel_path: entry.norm_rel.clone(),
                meta: SideFileMeta {
                    full_path: format!("{archive_display}!/{}", entry.norm_rel),
                    size: entry.unpacked_size,
                    modified_ms: entry.modified_ms,
                    is_dir: entry.is_dir,
                    is_archive_entry: true,
                    crc32: entry.crc32,
                    is_executable: None,
                    posix_mode: None,
                    symlink_target: None,
                    win_attributes: None,
                },
                source_root: archive_path.to_path_buf(),
                sha256: None,
                is_binary: None,
            },
        );
    }
    Ok(map)
}

fn read_stored_rar_entry<R: Read + Seek>(
    reader: &mut R,
    entry: &RarEntryMeta,
    label: &str,
    max_bytes: u64,
) -> CoreResult<Vec<u8>> {
    if entry.packed_size > max_bytes || entry.unpacked_size > max_bytes {
        return Err(CoreError::FileTooLarge(format!(
            "RAR 压缩包条目超出安全读取上限 ({} MB): {label}",
            max_bytes / (1024 * 1024)
        )));
    }
    reader.seek(SeekFrom::Start(entry.data_offset))?;
    let mut limited = reader.take(entry.packed_size);
    let mut buf = Vec::with_capacity((entry.packed_size as usize).min(1024 * 1024));
    limited.read_to_end(&mut buf)?;
    if buf.len() as u64 != entry.packed_size {
        return Err(CoreError::ParseError(format!(
            "RAR 存储条目数据截断（期望 {} 字节，实际 {} 字节）: {label}",
            entry.packed_size,
            buf.len()
        )));
    }
    if let Some(expected_crc) = entry.crc32 {
        let actual_crc = crc32fast::hash(&buf);
        if actual_crc != expected_crc {
            return Err(CoreError::ParseError(format!(
                "RAR 条目 CRC32 校验失败 ({actual_crc:08X} ≠ {expected_crc:08X}): {label}"
            )));
        }
    }
    Ok(buf)
}

enum ExternalExtractAttempt {
    Success(Vec<u8>),
    NotInstalled,
    WrongPassword,
    Failed(String),
}

fn run_bounded_unpacker(
    program: &str,
    args: &[String],
    max_bytes: u64,
    expected_crc: Option<u32>,
    expected_size: Option<u64>,
    had_password: bool,
    label: &str,
) -> CoreResult<ExternalExtractAttempt> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ExternalExtractAttempt::NotInstalled);
        }
        Err(e) => {
            return Ok(ExternalExtractAttempt::Failed(format!(
                "{program} 启动失败: {e}"
            )));
        }
    };

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_cap = max_bytes.saturating_add(1);

    let out_handle = std::thread::spawn(move || -> std::io::Result<Vec<u8>> {
        let mut buf = Vec::new();
        if let Some(pipe) = stdout_pipe {
            pipe.take(stdout_cap).read_to_end(&mut buf)?;
        }
        Ok(buf)
    });
    let err_handle = std::thread::spawn(move || -> Vec<u8> {
        let mut buf = Vec::new();
        if let Some(pipe) = stderr_pipe {
            let _ = pipe.take(RAR_STDERR_CAP).read_to_end(&mut buf);
        }
        buf
    });

    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if started.elapsed() >= RAR_UNPACK_TIMEOUT {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_handle.join();
                    let _ = err_handle.join();
                    return Err(CoreError::InvalidInput(format!(
                        "提取 RAR 条目超时（>{} 秒） / Timed out extracting RAR entry: {label}",
                        RAR_UNPACK_TIMEOUT.as_secs()
                    )));
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = out_handle.join();
                let _ = err_handle.join();
                return Ok(ExternalExtractAttempt::Failed(format!(
                    "{program} 执行异常: {e}"
                )));
            }
        }
    };

    let stdout = out_handle
        .join()
        .map_err(|_| CoreError::Internal("RAR stdout reader thread panicked".into()))??;
    let stderr_bytes = err_handle.join().unwrap_or_default();
    let stderr_text = String::from_utf8_lossy(&stderr_bytes);
    let stderr_lower = stderr_text.to_ascii_lowercase();

    if stdout.len() as u64 > max_bytes {
        return Err(CoreError::FileTooLarge(format!(
            "RAR 压缩包条目解压体积超出安全上限 ({} MB): {label}",
            max_bytes / (1024 * 1024)
        )));
    }

    if status.success() {
        if let Some(exp_sz) = expected_size {
            if stdout.len() as u64 != exp_sz {
                return Ok(ExternalExtractAttempt::Failed(format!(
                    "{program} 提取大小不匹配（期望 {exp_sz}，实际 {}）",
                    stdout.len()
                )));
            }
        }
        if let Some(exp_crc) = expected_crc {
            if crc32fast::hash(&stdout) != exp_crc {
                if had_password {
                    return Ok(ExternalExtractAttempt::WrongPassword);
                }
                return Ok(ExternalExtractAttempt::Failed(format!(
                    "{program} 提取内容 CRC32 校验失败"
                )));
            }
        }
        return Ok(ExternalExtractAttempt::Success(stdout));
    }

    if stderr_lower.contains("password")
        || stderr_lower.contains("encrypted")
        || stderr_lower.contains("wrong password")
        || (had_password && stderr_lower.contains("crc"))
    {
        return Ok(ExternalExtractAttempt::WrongPassword);
    }

    Ok(ExternalExtractAttempt::Failed(format!(
        "{program} 退出码 {:?}: {}",
        status.code(),
        stderr_text.trim()
    )))
}

struct RarExternalExtractRequest<'a> {
    archive_path: &'a Path,
    entry_names: &'a [&'a str],
    password: Option<&'a str>,
    is_encrypted: bool,
    max_bytes: u64,
    expected_crc: Option<u32>,
    expected_size: Option<u64>,
    label: &'a str,
}

fn extract_rar_entry_via_external_tool(req: &RarExternalExtractRequest<'_>) -> CoreResult<Vec<u8>> {
    let RarExternalExtractRequest {
        archive_path,
        entry_names,
        password,
        is_encrypted,
        max_bytes,
        expected_crc,
        expected_size,
        label,
    } = *req;
    if let Some(pw) = password {
        if pw.bytes().any(|b| b == 0 || b == b'\r' || b == b'\n') {
            return Err(CoreError::InvalidInput(
                "压缩包密码包含非法控制字符 / Archive password contains invalid control characters"
                    .into(),
            ));
        }
    }
    let archive_arg = archive_path.to_string_lossy().into_owned();
    let had_password = password.is_some();

    let mut installed_any = false;
    let mut last_err: Option<String> = None;

    for &entry_name in entry_names {
        if normalize_archive_rel(entry_name).is_none()
            || entry_name.bytes().any(|b| b < 0x20 || b == 0x7f)
        {
            return Err(CoreError::PermissionDenied(format!(
                "非法的 RAR 条目路径 / Unsafe RAR entry path rejected: {entry_name}"
            )));
        }

        // 1. unrar / UnRAR
        let unrar_pw = match password {
            Some(pw) => format!("-p{pw}"),
            None => "-p-".to_string(),
        };
        #[cfg(windows)]
        let unrar_bins: &[&str] = &["unrar", "UnRAR"];
        #[cfg(not(windows))]
        let unrar_bins: &[&str] = &["unrar"];

        for &bin in unrar_bins {
            let args = vec![
                "p".to_string(),
                "-inul".to_string(),
                "-idq".to_string(),
                "-o+".to_string(),
                unrar_pw.clone(),
                "--".to_string(),
                archive_arg.clone(),
                entry_name.to_string(),
            ];
            match run_bounded_unpacker(
                bin,
                &args,
                max_bytes,
                expected_crc,
                expected_size,
                had_password,
                label,
            )? {
                ExternalExtractAttempt::Success(bytes) => return Ok(bytes),
                ExternalExtractAttempt::NotInstalled => {}
                ExternalExtractAttempt::WrongPassword => {
                    return Err(encrypted_archive_err(label, had_password));
                }
                ExternalExtractAttempt::Failed(msg) => {
                    installed_any = true;
                    last_err = Some(msg);
                }
            }
        }

        // 2. 7z / 7zz / 7za
        let sevenz_pw = match password {
            Some(pw) => format!("-p{pw}"),
            None => "-p".to_string(),
        };
        for &bin in &["7z", "7zz", "7za"] {
            let args = vec![
                "e".to_string(),
                "-so".to_string(),
                "-y".to_string(),
                "-bd".to_string(),
                sevenz_pw.clone(),
                "--".to_string(),
                archive_arg.clone(),
                entry_name.to_string(),
            ];
            match run_bounded_unpacker(
                bin,
                &args,
                max_bytes,
                expected_crc,
                expected_size,
                had_password,
                label,
            )? {
                ExternalExtractAttempt::Success(bytes) => return Ok(bytes),
                ExternalExtractAttempt::NotInstalled => {}
                ExternalExtractAttempt::WrongPassword => {
                    return Err(encrypted_archive_err(label, had_password));
                }
                ExternalExtractAttempt::Failed(msg) => {
                    installed_any = true;
                    last_err = Some(msg);
                }
            }
        }

        // 3. bsdtar (unencrypted entries only)
        if !is_encrypted && password.is_none() {
            let args = vec![
                "-xOf".to_string(),
                archive_arg.clone(),
                "--".to_string(),
                entry_name.to_string(),
            ];
            match run_bounded_unpacker(
                "bsdtar",
                &args,
                max_bytes,
                expected_crc,
                expected_size,
                false,
                label,
            )? {
                ExternalExtractAttempt::Success(bytes) => return Ok(bytes),
                ExternalExtractAttempt::NotInstalled => {}
                ExternalExtractAttempt::WrongPassword => {
                    return Err(encrypted_archive_err(label, false));
                }
                ExternalExtractAttempt::Failed(msg) => {
                    installed_any = true;
                    last_err = Some(msg);
                }
            }
        }
    }

    if !installed_any {
        return Err(CoreError::Unsupported(format!(
            "该 RAR 条目使用了压缩算法，当前系统未安装 unrar / 7z / bsdtar 解压工具，无法提取文件内容（目录树已正常解析）。请安装 7-Zip 或 UnRAR 后重试。 / Compressed RAR entry requires system unrar, 7z, or bsdtar (directory listing works natively): {label}"
        )));
    }

    Err(CoreError::ParseError(format!(
        "提取 RAR 条目失败 ({label}): {}",
        last_err.unwrap_or_else(|| "unknown unpacker error".into())
    )))
}

fn read_rar_entry_from_path(
    archive_path: &Path,
    archive_display: &str,
    target_rel: &str,
    password: Option<&str>,
    max_bytes: u64,
) -> CoreResult<Vec<u8>> {
    let label = format!("{archive_display}!/{target_rel}");
    let mut file = File::open(archive_path)?;
    let parsed = match parse_rar_entries(&mut file, archive_display, password.is_some()) {
        Ok(list) => list,
        Err(CoreError::PermissionDenied(msg))
            if msg.contains(ARCHIVE_ENCRYPTED_ERROR_TAG) && password.is_some() =>
        {
            // Headers themselves are encrypted and caller supplied a password -> delegate to
            // bounded external unpacker with strict Zip-Slip guard.
            return extract_rar_entry_via_external_tool(&RarExternalExtractRequest {
                archive_path,
                entry_names: &[target_rel],
                password,
                is_encrypted: true,
                max_bytes,
                expected_crc: None,
                expected_size: None,
                label: &label,
            });
        }
        Err(e) => return Err(e),
    };

    let entry = parsed
        .into_iter()
        .find(|e| e.norm_rel == target_rel)
        .ok_or_else(|| CoreError::NotFound(label.clone()))?;

    if entry.is_dir {
        return Err(CoreError::InvalidInput(format!(
            "条目是目录而非文件: {label}"
        )));
    }
    if entry.unpacked_size > max_bytes {
        return Err(CoreError::FileTooLarge(format!(
            "RAR 压缩包条目超出安全读取上限 ({} MB): {label}",
            max_bytes / (1024 * 1024)
        )));
    }
    if entry.is_encrypted && password.is_none() {
        return Err(encrypted_archive_err(&label, false));
    }
    if entry.is_stored && !entry.is_encrypted && !entry.is_split {
        return read_stored_rar_entry(&mut file, &entry, &label, max_bytes);
    }

    drop(file);
    let mut name_candidates: Vec<&str> = Vec::with_capacity(2);
    name_candidates.push(entry.raw_name.as_str());
    if entry.raw_name != entry.norm_rel {
        name_candidates.push(entry.norm_rel.as_str());
    }
    extract_rar_entry_via_external_tool(&RarExternalExtractRequest {
        archive_path,
        entry_names: &name_candidates,
        password,
        is_encrypted: entry.is_encrypted,
        max_bytes,
        expected_crc: entry.crc32,
        expected_size: Some(entry.unpacked_size),
        label: &label,
    })
}

fn read_rar_entry_from_bytes(
    archive_display: &str,
    bytes: &[u8],
    target_rel: &str,
    password: Option<&str>,
    max_bytes: u64,
) -> CoreResult<Vec<u8>> {
    let label = format!("{archive_display}!/{target_rel}");
    let mut cursor = Cursor::new(bytes);
    let parsed_res = parse_rar_entries(&mut cursor, archive_display, password.is_some());

    if let Ok(parsed) = parsed_res {
        let entry = parsed
            .into_iter()
            .find(|e| e.norm_rel == target_rel)
            .ok_or_else(|| CoreError::NotFound(label.clone()))?;
        if entry.is_dir {
            return Err(CoreError::InvalidInput(format!(
                "条目是目录而非文件: {label}"
            )));
        }
        if entry.unpacked_size > max_bytes {
            return Err(CoreError::FileTooLarge(format!(
                "RAR 压缩包条目超出安全读取上限 ({} MB): {label}",
                max_bytes / (1024 * 1024)
            )));
        }
        if entry.is_encrypted && password.is_none() {
            return Err(encrypted_archive_err(&label, false));
        }
        if entry.is_stored && !entry.is_encrypted && !entry.is_split {
            return read_stored_rar_entry(&mut cursor, &entry, &label, max_bytes);
        }
    } else if let Err(e) = parsed_res {
        if !(matches!(&e, CoreError::PermissionDenied(m) if m.contains(ARCHIVE_ENCRYPTED_ERROR_TAG))
            && password.is_some())
        {
            return Err(e);
        }
    }

    // Spill nested RAR bytes to a unique temporary file for bounded external extraction and
    // guarantee cleanup on drop.
    let tmp_path = std::env::temp_dir().join(format!(
        ".cleardiff-nested-rar-{}-{}.rar",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    struct TempFileGuard(PathBuf);
    impl Drop for TempFileGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    cleardiff_core::atomic_write_bytes(&tmp_path, bytes)?;
    let _guard = TempFileGuard(tmp_path.clone());
    read_rar_entry_from_path(&tmp_path, archive_display, target_rel, password, max_bytes)
}

#[cfg(test)]
mod tests {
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

    /// Wraps arbitrary bytes in a spec-compliant RFC 8878 Zstandard frame using Raw blocks
    /// (zero external C compressor required).
    fn wrap_zstd_raw_frame(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(data.len() + 32);
        // Zstandard magic number (0xFD2FB528 LE)
        out.extend_from_slice(&[0x28, 0xB5, 0x2F, 0xFD]);
        // Frame_Header_Descriptor: FCS_Flag=2 (4-byte FCS), Single_Segment=1 (no window desc)
        out.push(0xA0);
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());

        const MAX_BLOCK: usize = 128 * 1024;
        if data.is_empty() {
            let hdr: u32 = 1; // Last_Block=1, Raw_Block=0, Size=0
            out.extend_from_slice(&hdr.to_le_bytes()[..3]);
        } else {
            let mut offset = 0usize;
            while offset < data.len() {
                let end = (offset + MAX_BLOCK).min(data.len());
                let chunk = &data[offset..end];
                let last_bit: u32 = u32::from(end == data.len());
                let hdr: u32 = ((chunk.len() as u32) << 3) | last_bit;
                out.extend_from_slice(&hdr.to_le_bytes()[..3]);
                out.extend_from_slice(chunk);
                offset = end;
            }
        }
        out
    }

    /// Verified `.tar.bz2` archive containing `hello.txt` (`b"hello bz2 tar\n"`)
    /// and `sub/data.bin` (`b"nested payload"`).
    const SAMPLE_TAR_BZ2: &[u8] = &[
        66, 90, 104, 57, 49, 65, 89, 38, 83, 89, 178, 170, 198, 228, 0, 0, 154, 251, 129, 202, 16,
        64, 0, 64, 1, 247, 128, 4, 128, 118, 101, 222, 112, 0, 0, 136, 8, 32, 0, 146, 9, 73, 50,
        105, 160, 154, 109, 76, 9, 154, 38, 67, 245, 4, 146, 158, 169, 234, 122, 0, 153, 26, 109,
        76, 35, 65, 167, 25, 250, 168, 118, 26, 44, 0, 101, 205, 36, 35, 145, 228, 232, 80, 14, 96,
        49, 1, 8, 97, 66, 101, 180, 112, 147, 248, 188, 156, 197, 146, 39, 35, 88, 224, 18, 148, 0,
        202, 68, 7, 49, 62, 189, 37, 4, 197, 228, 10, 201, 156, 52, 129, 74, 61, 195, 67, 31, 44,
        72, 252, 235, 95, 88, 111, 40, 112, 73, 120, 214, 131, 163, 255, 215, 181, 44, 177, 45, 40,
        85, 114, 143, 100, 88, 164, 103, 183, 33, 16, 59, 23, 114, 69, 56, 80, 144, 178, 170, 198,
        228,
    ];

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
    fn tar_xz_tar_bz2_and_tar_zst_scan_compare_and_read_entries() {
        let tmp = make_temp_dir("xz_bz2_zst");
        let tar_bytes = build_tar_bytes(&[
            ("hello.txt", b"hello modern archive\n"),
            ("dir/item.bin", b"\x11\x22\x33\x44"),
        ]);

        // 1. .tar.xz
        let xz_path = tmp.join("pkg.tar.xz");
        {
            let mut input = Cursor::new(&tar_bytes);
            let mut xz_out = Vec::new();
            lzma_rs::xz_compress(&mut input, &mut xz_out).unwrap();
            std::fs::write(&xz_path, xz_out).unwrap();
        }
        assert_eq!(
            read_archive_entry_bytes(&xz_path, "hello.txt").unwrap(),
            b"hello modern archive\n"
        );
        assert_eq!(
            read_archive_entry_bytes(&xz_path, "dir/item.bin").unwrap(),
            b"\x11\x22\x33\x44"
        );

        // 2. .tar.bz2
        let bz2_path = tmp.join("pkg.tar.bz2");
        std::fs::write(&bz2_path, SAMPLE_TAR_BZ2).unwrap();
        assert_eq!(
            read_archive_entry_bytes(&bz2_path, "hello.txt").unwrap(),
            b"hello bz2 tar\n"
        );
        assert_eq!(
            read_archive_entry_bytes(&bz2_path, "sub/data.bin").unwrap(),
            b"nested payload"
        );

        // 3. .tar.zst
        let zst_path = tmp.join("pkg.tar.zst");
        std::fs::write(&zst_path, wrap_zstd_raw_frame(&tar_bytes)).unwrap();
        assert_eq!(
            read_archive_entry_bytes(&zst_path, "hello.txt").unwrap(),
            b"hello modern archive\n"
        );

        // Compare .tar.xz vs .tar.zst (identical contents!)
        let cmp = compare_folders(
            &xz_path,
            &zst_path,
            &FolderCompareOptions {
                criteria: CompareCriteria::Sha256,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(cmp.left_is_archive && cmp.right_is_archive);
        assert_eq!(cmp.stats.same_files, 2);
        assert_eq!(cmp.stats.diff_files, 0);

        // Compare .tar.bz2 vs .tar.xz (hello.txt differs, dir/item.bin vs sub/data.bin are orphans)
        let cmp_bz2 = compare_folders(&bz2_path, &xz_path, &FolderCompareOptions::default()).unwrap();
        assert_eq!(cmp_bz2.stats.content_diff_files, 1);
        assert_eq!(cmp_bz2.stats.left_orphan_files, 1);
        assert_eq!(cmp_bz2.stats.right_orphan_files, 1);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn encrypted_zip_and_sevenz_require_password_and_decrypt_cleanly() {
        let tmp = make_temp_dir("encrypted");

        // 1. AES-256 encrypted ZIP
        let enc_zip = tmp.join("vault.zip");
        {
            let file = File::create(&enc_zip).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated)
                .with_aes_encryption(zip::AesMode::Aes256, "zip-s3cr3t!");
            writer.start_file("secrets/token.txt", opts).unwrap();
            writer.write_all(b"TOP_SECRET_ZIP_DATA").unwrap();
            writer.finish().unwrap();
        }

        let err_missing = read_archive_entry_bytes(&enc_zip, "secrets/token.txt").unwrap_err();
        assert!(
            err_missing.to_string().contains(ARCHIVE_ENCRYPTED_ERROR_TAG),
            "expected encrypted tag, got: {err_missing}"
        );
        let err_wrong = read_archive_entry_bytes_with_password(
            &enc_zip,
            "secrets/token.txt",
            Some("wrong-pw"),
        )
        .unwrap_err();
        assert!(
            err_wrong.to_string().contains(ARCHIVE_ENCRYPTED_ERROR_TAG),
            "expected encrypted tag for wrong zip pw, got: {err_wrong}"
        );
        assert_eq!(
            read_archive_entry_bytes_with_password(
                &enc_zip,
                "secrets/token.txt",
                Some("zip-s3cr3t!"),
            )
            .unwrap(),
            b"TOP_SECRET_ZIP_DATA"
        );

        // 2. AES-256 encrypted 7z
        let src_dir = tmp.join("sz_src");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::write(src_dir.join("note.txt"), b"TOP_SECRET_7Z_DATA").unwrap();
        let enc_7z = tmp.join("vault.7z");
        sevenz_rust::compress_to_path_encrypted(
            &src_dir,
            &enc_7z,
            sevenz_rust::Password::from("7z-s3cr3t!"),
        )
        .unwrap();

        let err_7z_missing = read_archive_entry_bytes(&enc_7z, "note.txt").unwrap_err();
        assert!(
            err_7z_missing
                .to_string()
                .contains(ARCHIVE_ENCRYPTED_ERROR_TAG),
            "expected encrypted tag for 7z missing pw, got: {err_7z_missing}"
        );
        let err_7z_wrong =
            read_archive_entry_bytes_with_password(&enc_7z, "note.txt", Some("bad-pw"))
                .unwrap_err();
        assert!(
            err_7z_wrong
                .to_string()
                .contains(ARCHIVE_ENCRYPTED_ERROR_TAG),
            "expected encrypted tag for 7z wrong pw, got: {err_7z_wrong}"
        );
        assert_eq!(
            read_archive_entry_bytes_with_password(&enc_7z, "note.txt", Some("7z-s3cr3t!"))
                .unwrap(),
            b"TOP_SECRET_7Z_DATA"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn nested_archive_virtual_paths_list_read_and_enforce_depth_cap() {
        let tmp = make_temp_dir("nested");

        // Layer 3: leaf.tar.xz
        let leaf_tar = build_tar_bytes(&[("deep/leaf.txt", b"depth-3 payload")]);
        let mut leaf_xz = Vec::new();
        lzma_rs::xz_compress(&mut Cursor::new(&leaf_tar), &mut leaf_xz).unwrap();

        // Layer 2: inner.tar.gz containing dir/hello.txt and sub/leaf.tar.xz
        let mid_tar = build_tar_bytes(&[
            ("dir/hello.txt", b"depth-2 payload"),
            ("sub/leaf.tar.xz", &leaf_xz),
        ]);
        let mut mid_gz = Vec::new();
        {
            let mut enc = GzEncoder::new(&mut mid_gz, Compression::default());
            enc.write_all(&mid_tar).unwrap();
            enc.finish().unwrap();
        }

        // Layer 1: outer.zip containing bundle/inner.tar.gz
        let outer_zip = tmp.join("outer.zip");
        build_zip_file(&outer_zip, &[("bundle/inner.tar.gz", &mid_gz)]);

        let outer_str = clean_display_path(&outer_zip);
        let mid_vpath = format!("{outer_str}!/bundle/inner.tar.gz");

        // Directory listing of nested archive
        let entries = list_nested_archive_entries(&mid_vpath, None).unwrap();
        assert!(entries.iter().any(|e| e.rel_path == "dir/hello.txt" && !e.is_nested_archive));
        assert!(entries
            .iter()
            .any(|e| e.rel_path == "sub/leaf.tar.xz" && e.is_nested_archive));

        // Reading depth 2 and depth 3 nested entries
        let d2 = read_nested_archive_entry_bytes(
            &format!("{mid_vpath}!/dir/hello.txt"),
            None,
        )
        .unwrap();
        assert_eq!(d2, b"depth-2 payload");

        let d3 = read_nested_archive_entry_bytes(
            &format!("{mid_vpath}!/sub/leaf.tar.xz!/deep/leaf.txt"),
            None,
        )
        .unwrap();
        assert_eq!(d3, b"depth-3 payload");

        // Exceeding MAX_NESTED_ARCHIVE_DEPTH (4) must be rejected cleanly
        let too_deep = format!("{outer_str}!/a.zip!/b.zip!/c.zip!/d.zip!/e.txt");
        assert!(read_nested_archive_entry_bytes(&too_deep, None).is_err());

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

    fn encode_rar5_vint(mut v: u64) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let mut byte = (v & 0x7F) as u8;
            v >>= 7;
            if v != 0 {
                byte |= 0x80;
            }
            out.push(byte);
            if v == 0 {
                break;
            }
        }
        out
    }

    fn build_rar4_stored_archive(
        files: &[(&str, &[u8], bool, u8, bool)],
        encrypt_main_header: bool,
    ) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(RAR4_MAGIC);

        // MAIN_HEAD (0x73), head_size = 13
        let main_flags: u16 = if encrypt_main_header { 0x0080 } else { 0x0000 };
        let mut main_block = Vec::new();
        main_block.extend_from_slice(&0u16.to_le_bytes()); // CRC placeholder
        main_block.push(0x73);
        main_block.extend_from_slice(&main_flags.to_le_bytes());
        main_block.extend_from_slice(&13u16.to_le_bytes());
        main_block.extend_from_slice(&[0u8; 6]);
        let crc = (crc32fast::hash(&main_block[2..]) & 0xFFFF) as u16;
        main_block[0..2].copy_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&main_block);

        for &(name, data, is_dir, method, encrypted) in files {
            let name_bytes = name.as_bytes();
            let head_size = (32 + name_bytes.len()) as u16;
            let mut flags: u16 = 0x8000;
            if is_dir {
                flags |= 0x00E0;
            }
            if encrypted {
                flags |= 0x0004;
            }
            let pack_len = if is_dir { 0 } else { data.len() as u32 };
            let unp_len = if is_dir { 0 } else { data.len() as u32 };
            let file_crc = if is_dir { 0 } else { crc32fast::hash(data) };
            // 2025-05-10 12:30:00 DOS datetime
            let dos_time: u32 = ((2025 - 1980) << 25) | (5 << 21) | (10 << 16) | (12 << 11) | (30 << 5);

            let mut hdr = Vec::with_capacity(usize::from(head_size));
            hdr.extend_from_slice(&0u16.to_le_bytes()); // CRC placeholder
            hdr.push(0x74);
            hdr.extend_from_slice(&flags.to_le_bytes());
            hdr.extend_from_slice(&head_size.to_le_bytes());
            hdr.extend_from_slice(&pack_len.to_le_bytes());
            hdr.extend_from_slice(&unp_len.to_le_bytes());
            hdr.push(3); // Unix host OS
            hdr.extend_from_slice(&file_crc.to_le_bytes());
            hdr.extend_from_slice(&dos_time.to_le_bytes());
            hdr.push(29); // UNP_VER
            hdr.push(method); // 0x30 = stored, 0x33 = normal compressed
            hdr.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            hdr.extend_from_slice(&0u32.to_le_bytes()); // attr
            hdr.extend_from_slice(name_bytes);
            let hcrc = (crc32fast::hash(&hdr[2..]) & 0xFFFF) as u16;
            hdr[0..2].copy_from_slice(&hcrc.to_le_bytes());
            out.extend_from_slice(&hdr);
            if !is_dir {
                out.extend_from_slice(data);
            }
        }

        // ENDARC_HEAD (0x7B)
        let end_block = [0x3D, 0x7B, 0x7B, 0x00, 0x40, 0x07, 0x00];
        out.extend_from_slice(&end_block);
        out
    }

    fn push_rar5_block(out: &mut Vec<u8>, body: &[u8], data: &[u8]) {
        let size_vint = encode_rar5_vint(body.len() as u64);
        let mut crc_input = Vec::with_capacity(size_vint.len() + body.len());
        crc_input.extend_from_slice(&size_vint);
        crc_input.extend_from_slice(body);
        let crc = crc32fast::hash(&crc_input);
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&crc_input);
        out.extend_from_slice(data);
    }

    fn build_rar5_archive(
        files: &[(&str, &[u8], bool, u64, bool)],
        encrypt_archive_header: bool,
    ) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(RAR5_MAGIC);

        if encrypt_archive_header {
            let mut crypt_body = Vec::new();
            crypt_body.extend_from_slice(&encode_rar5_vint(4)); // HEAD_CRYPT
            crypt_body.extend_from_slice(&encode_rar5_vint(0)); // flags
            push_rar5_block(&mut out, &crypt_body, &[]);
            return out;
        }

        // Main header (type 1)
        let mut main_body = Vec::new();
        main_body.extend_from_slice(&encode_rar5_vint(1));
        main_body.extend_from_slice(&encode_rar5_vint(0));
        main_body.extend_from_slice(&encode_rar5_vint(0)); // archive flags
        push_rar5_block(&mut out, &main_body, &[]);

        for &(name, data, is_dir, method, encrypted) in files {
            let mut extra_area = Vec::new();
            if encrypted {
                let mut rec = Vec::new();
                rec.extend_from_slice(&encode_rar5_vint(0x01)); // FHEXTRA_CRYPT
                rec.extend_from_slice(&encode_rar5_vint(0)); // version
                extra_area.extend_from_slice(&encode_rar5_vint(rec.len() as u64));
                extra_area.extend_from_slice(&rec);
            }

            let mut head_flags = 0u64;
            if !extra_area.is_empty() {
                head_flags |= 0x0001;
            }
            if !is_dir {
                head_flags |= 0x0002;
            }

            let mut body = Vec::new();
            body.extend_from_slice(&encode_rar5_vint(2)); // HEAD_FILE
            body.extend_from_slice(&encode_rar5_vint(head_flags));
            if !extra_area.is_empty() {
                body.extend_from_slice(&encode_rar5_vint(extra_area.len() as u64));
            }
            if !is_dir {
                body.extend_from_slice(&encode_rar5_vint(data.len() as u64));
            }
            let file_flags: u64 = if is_dir {
                0x0001 | 0x0002
            } else {
                0x0002 | 0x0004
            };
            body.extend_from_slice(&encode_rar5_vint(file_flags));
            body.extend_from_slice(&encode_rar5_vint(if is_dir { 0 } else { data.len() as u64 }));
            body.extend_from_slice(&encode_rar5_vint(0)); // attrs
            body.extend_from_slice(&1_700_000_000u32.to_le_bytes()); // utime
            if !is_dir {
                body.extend_from_slice(&crc32fast::hash(data).to_le_bytes());
            }
            let comp_info = (method & 0x07) << 7;
            body.extend_from_slice(&encode_rar5_vint(comp_info));
            body.extend_from_slice(&encode_rar5_vint(1)); // Unix host OS
            body.extend_from_slice(&encode_rar5_vint(name.len() as u64));
            body.extend_from_slice(name.as_bytes());
            body.extend_from_slice(&extra_area);

            push_rar5_block(&mut out, &body, if is_dir { &[] } else { data });
        }

        // End of archive (type 5)
        let mut end_body = Vec::new();
        end_body.extend_from_slice(&encode_rar5_vint(5));
        end_body.extend_from_slice(&encode_rar5_vint(0));
        end_body.extend_from_slice(&encode_rar5_vint(0));
        push_rar5_block(&mut out, &end_body, &[]);
        out
    }

    #[test]
    fn rar4_and_rar5_pure_rust_scan_read_stored_detect_encrypted_and_block_zip_slip() {
        let tmp = make_temp_dir("rar_v19");

        // 1. RAR4 archive with stored files, subdir, and Zip-Slip traversal entry
        let rar4_bytes = build_rar4_stored_archive(
            &[
                ("docs/readme.txt", b"Hello from RAR4!\n", false, 0x30, false),
                ("../evil.txt", b"must be ignored", false, 0x30, false),
                ("secret.txt", b"cipher", false, 0x30, true),
            ],
            false,
        );
        let rar4_path = tmp.join("legacy.rar");
        std::fs::write(&rar4_path, &rar4_bytes).unwrap();

        let rar4_entries = list_nested_archive_entries(&clean_display_path(&rar4_path), None).unwrap();
        assert!(rar4_entries.iter().any(|e| e.rel_path == "docs" && e.is_dir));
        assert!(rar4_entries.iter().any(|e| e.rel_path == "docs/readme.txt" && e.size == 17));
        assert!(rar4_entries.iter().all(|e| !e.rel_path.contains("evil.txt")));

        assert_eq!(
            read_archive_entry_bytes(&rar4_path, "docs/readme.txt").unwrap(),
            b"Hello from RAR4!\n"
        );
        // Encrypted file entry without password -> ARCHIVE_ENCRYPTED_ERROR_TAG
        let enc_file_err = read_archive_entry_bytes(&rar4_path, "secret.txt").unwrap_err();
        assert!(
            enc_file_err.to_string().contains(ARCHIVE_ENCRYPTED_ERROR_TAG),
            "expected encrypted error tag, got: {enc_file_err}"
        );

        // 2. RAR4 encrypted main header -> ARCHIVE_ENCRYPTED_ERROR_TAG on scan
        let rar4_enc_hdr = tmp.join("enc_hdr4.rar");
        std::fs::write(&rar4_enc_hdr, build_rar4_stored_archive(&[], true)).unwrap();
        let err_hdr4 = list_nested_archive_entries(&clean_display_path(&rar4_enc_hdr), None).unwrap_err();
        assert!(err_hdr4.to_string().contains(ARCHIVE_ENCRYPTED_ERROR_TAG));

        // 3. RAR5 archive with stored files, explicit directory, encrypted entry, and compare_folders!
        let rar5_bytes = build_rar5_archive(
            &[
                ("src", &[], true, 0, false),
                ("src/app.rs", b"fn main() {}\n", false, 0, false),
                ("docs/readme.txt", b"Hello from RAR5!\n", false, 0, false),
                ("vault/token.txt", b"enc", false, 0, true),
            ],
            false,
        );
        let rar5_path = tmp.join("modern.rar");
        std::fs::write(&rar5_path, &rar5_bytes).unwrap();

        assert_eq!(
            read_archive_entry_bytes(&rar5_path, "src/app.rs").unwrap(),
            b"fn main() {}\n"
        );
        let err_enc5_entry = read_archive_entry_bytes(&rar5_path, "vault/token.txt").unwrap_err();
        assert!(err_enc5_entry.to_string().contains(ARCHIVE_ENCRYPTED_ERROR_TAG));

        // 4. RAR5 encrypted archive header -> ARCHIVE_ENCRYPTED_ERROR_TAG
        let rar5_enc_hdr = tmp.join("enc_hdr5.rar");
        std::fs::write(&rar5_enc_hdr, build_rar5_archive(&[], true)).unwrap();
        let err_hdr5 = list_nested_archive_entries(&clean_display_path(&rar5_enc_hdr), None).unwrap_err();
        assert!(err_hdr5.to_string().contains(ARCHIVE_ENCRYPTED_ERROR_TAG));

        // 5. Compare RAR4 vs RAR5 directly via compare_folders!
        let cmp = compare_folders(&rar4_path, &rar5_path, &FolderCompareOptions::default()).unwrap();
        assert!(cmp.left_is_archive && cmp.right_is_archive);
        let readme = cmp
            .entries
            .iter()
            .find(|e| e.rel_path == "docs/readme.txt")
            .unwrap();
        assert_ne!(readme.status, FolderDiffStatus::Same);
        assert!(cmp.entries.iter().any(|e| e.rel_path == "src/app.rs" && e.status == FolderDiffStatus::RightOrphan));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
