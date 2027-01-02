pub mod audit;
pub mod converter;
pub mod document;
pub mod document_struct;
pub mod docx_redline;
pub mod encoding;
pub mod error;
pub mod import_compat;
pub mod large_text;
pub mod license;
pub mod ocr;
pub mod office_render;
pub mod pdf_render;
pub mod policy;
pub mod registry;
pub mod report_i18n;
pub mod session;

use std::cell::Cell;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

thread_local! {
    static PANIC_HOOK_SUPPRESSED: Cell<bool> = const { Cell::new(false) };
}

/// Returns `true` when the current thread is inside an expected `catch_unwind` parser boundary
/// (such as malformed PDF extraction) so global crash reporters skip writing false crash logs.
pub fn is_panic_hook_suppressed() -> bool {
    PANIC_HOOK_SUPPRESSED.with(Cell::get)
}

/// Runs `f` with the thread-local panic-report suppression flag active, automatically restoring
/// the previous state even if `f` unwinds.
pub fn with_suppressed_panic_hook<T, F: FnOnce() -> T>(f: F) -> T {
    struct ResetGuard(bool);
    impl Drop for ResetGuard {
        fn drop(&mut self) {
            PANIC_HOOK_SUPPRESSED.with(|c| c.set(self.0));
        }
    }
    let prev = PANIC_HOOK_SUPPRESSED.with(|c| {
        let old = c.get();
        c.set(true);
        old
    });
    let _guard = ResetGuard(prev);
    f()
}

pub use audit::{
    append_audit_event, read_recent_audit_entries, resolve_audit_log_path, verify_audit_log,
    AuditLogEntry, AuditVerifyReport,
};
pub use converter::{
    convert_file_for_compare, convert_ipynb_bytes, default_file_format_conversion_rules,
    find_matching_conversion_rule, validate_conversion_command, ConvertedFileResult,
    FileFormatConversionRule, BUILTIN_IPYNB_CODE, DEFAULT_CONVERTER_TIMEOUT_SECS,
    MAX_CONVERTER_STDOUT_BYTES, MAX_CONVERTER_TIMEOUT_SECS, MIN_CONVERTER_TIMEOUT_SECS,
};
pub use document::{
    document_format_of_name, document_format_of_path, extract_document_bytes,
    extract_document_bytes_with_options, DocumentExtractOptions, ExtractedDocument,
    PDF_ENCRYPTED_ERROR_TAG,
};
pub use document_struct::{
    compare_document_structures, inspect_document_structure, DocumentHeading, DocumentMetricDiff,
    DocumentStructureCompare, DocumentStructureInfo,
};
pub use docx_redline::{
    export_docx_redline_bytes, export_docx_redline_file, DiffReviewComment,
    DocxRedlineParagraph, DocxRedlineRun,
};
pub use encoding::{
    apply_document_extraction, apply_document_extraction_with_options, decode_bytes,
    decode_bytes_probe, decode_bytes_raw, detect_line_ending, encode_text, is_probably_binary,
    read_text_file, read_text_file_with_options, trim_incomplete_trailing_utf8, write_text_file,
    LineEnding, TextFileDocument, TextFileStats, TextReadOptions,
};
pub use error::{CoreError, CoreResult};
pub use import_compat::{import_external_config, ExternalImportReport};
pub use large_text::{
    apply_large_text_window_edits, compute_window_inline_char_diffs, export_large_text_patch,
    find_next_large_text_diff_window, read_large_text_three_way_window,
    read_large_text_window_pair, read_large_text_window_pair_aligned, replace_in_large_text_file,
    search_large_text_file, LargeInlineSpan, LargeTextEditSummary, LargeTextFileMeta,
    LargeTextLineEdit, LargeTextPatchSummary, LargeTextReplaceReport, LargeTextSearchMatch,
    LargeTextSearchResult, LargeTextThreeWayWindow, LargeTextWindowPair, LargeThreeWayRow,
    LargeThreeWayRowStatus, DEFAULT_CHUNK_LINES,
};
pub use license::{
    apply_signed_revocation_attestation, clear_seat_lease, crl_signing_input,
    extract_license_token, install_license, is_license_revoked_by_crl, load_cached_crl,
    load_license_status, load_seat_lease, now_epoch_ms, read_active_license_token,
    remove_workspace_license, save_cached_crl, save_seat_lease, verify_license_content,
    verify_revocation_attestation_with_key, verify_seat_lease_token,
    verify_seat_lease_token_with_key, verify_signed_crl, verify_signed_crl_with_key,
    LicenseEdition, LicensePayload, LicenseState, LicenseStatusDto, RevocationAttestationPayload,
    SeatLeaseMode, SeatLeaseState, SignedCrlPayload, CRL_CACHE_FILE_NAME, CRL_PREFIX,
    DEFAULT_LICENSE_PUBLIC_KEY, LICENSE_PREFIX, REVOCATION_PREFIX, SEAT_LEASE_CACHE_FILE_NAME,
    SEAT_LEASE_PREFIX,
};
pub use ocr::{
    detect_local_ocr_engine, run_local_ocr_on_image, run_local_ocr_on_pdf,
    validate_custom_ocr_binary, validate_ocr_language, OcrEngineInfo, OcrEngineKind, OcrOptions,
    OcrPageText, OcrResult,
};
pub use office_render::{
    compare_office_pages_visual, detect_libreoffice_binary, render_office_document_page_png,
    OfficeVisualPageCompare, OfficeVisualPageResult,
};
pub use pdf_render::{
    compare_pdf_pages_visual, compare_pdf_pages_visual_with_renderer, inspect_pdf_pages,
    render_pdf_page_fallback_png, render_pdf_page_png, render_pdf_page_png_with_renderer,
    validate_custom_pdf_renderer, PdfDocumentInfo, PdfPageInfo, PdfPageVisualDiff,
    PdfRenderBackend, RenderedPdfPage,
};
pub use policy::{
    effective_text_limit_bytes, enforce_policy_on_preferences, load_enterprise_policy,
    EffectivePolicyDto, EnterprisePolicy, DEFAULT_CRL_CHECK_INTERVAL_HOURS,
    DEFAULT_MAX_TEXT_FILE_MB, MAX_CONFIGURABLE_TEXT_FILE_MB, MAX_CRL_CHECK_INTERVAL_HOURS,
    MIN_CONFIGURABLE_TEXT_FILE_MB, MIN_CRL_CHECK_INTERVAL_HOURS,
};
pub use registry::{
    apply_reg_edits_to_file, apply_reg_edits_to_live_key, compare_reg_documents,
    compare_registry_sources, is_live_registry_path, list_live_registry_hives, load_reg_source,
    parse_reg_bytes, serialize_reg_text, serialize_reg_utf16le, validate_live_reg_write_path,
    RegCompareResult, RegDiffStatus, RegDocument, RegEditOp, RegKeyNode, RegValueDiffRow,
    RegValueEntry, RegValueType, DEFAULT_REG_HEADER, DEFAULT_VALUE_NAME, MAX_LIVE_REGISTRY_KEYS,
    MAX_LIVE_REGISTRY_VALUES, MAX_REGISTRY_MAX_DEPTH, MIN_REGISTRY_MAX_DEPTH,
};
pub use report_i18n::{resolve_report_locale, ReportLabels};
pub use session::{
    AlignmentOverridePref, AppPreferences, DiffColorPalette, FolderFilterPreset, RecentComparison,
    SavedSession, SavedWorkspace, SessionKind, SessionPreferences, SessionStoreData,
    WorkspaceTabSpec,
};

/// Archive container formats that Folder Compare can browse like folders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ArchiveKind {
    /// `.zip`, `.jar`, `.war`, `.ear`, `.apk`, `.aar`, `.nupkg`, `.vsix`, `.whl`
    Zip,
    /// Uncompressed POSIX/GNU `.tar`
    Tar,
    /// Gzip-compressed tarball `.tar.gz` / `.tgz`
    TarGz,
    /// XZ/LZMA-compressed tarball `.tar.xz` / `.txz`
    TarXz,
    /// Bzip2-compressed tarball `.tar.bz2` / `.tbz2` / `.tbz`
    TarBz2,
    /// Zstandard-compressed tarball `.tar.zst` / `.tzst`
    TarZst,
    /// Single-file gzip stream `.gz` (exposes exactly one inner entry)
    Gzip,
    /// 7-Zip `.7z` container
    SevenZ,
    /// RAR `.rar` container (read-only RAR4/RAR5 browsing)
    Rar,
}

/// Detects the archive format purely from the file name (no filesystem access).
pub fn archive_kind_from_name(name: &str) -> Option<ArchiveKind> {
    let lower = name.trim_end_matches(['/', '\\']).to_ascii_lowercase();
    if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        return Some(ArchiveKind::TarGz);
    }
    if lower.ends_with(".tar.xz") || lower.ends_with(".txz") {
        return Some(ArchiveKind::TarXz);
    }
    if lower.ends_with(".tar.bz2") || lower.ends_with(".tbz2") || lower.ends_with(".tbz") {
        return Some(ArchiveKind::TarBz2);
    }
    if lower.ends_with(".tar.zst") || lower.ends_with(".tzst") {
        return Some(ArchiveKind::TarZst);
    }
    let ext = lower.rsplit_once('.').map(|(_, e)| e)?;
    match ext {
        "zip" | "jar" | "war" | "ear" | "apk" | "aar" | "nupkg" | "vsix" | "whl" => {
            Some(ArchiveKind::Zip)
        }
        "tar" => Some(ArchiveKind::Tar),
        "gz" => Some(ArchiveKind::Gzip),
        "7z" => Some(ArchiveKind::SevenZ),
        "rar" => Some(ArchiveKind::Rar),
        _ => None,
    }
}

/// Detects the archive format of an existing regular file from its name.
pub fn archive_kind(path: &Path) -> Option<ArchiveKind> {
    if !path.is_file() {
        return None;
    }
    archive_kind_from_name(path.file_name()?.to_str()?)
}

/// Splits an arbitrarily nested virtual archive entry path such as
/// `outer.zip!/inner.tar.gz!/dir/file.txt` into its non-empty path segments
/// `["outer.zip", "inner.tar.gz", "dir/file.txt"]`.
///
/// Every segment preceding the final entry must be a recognized archive file name.
/// Returns `None` for ordinary filesystem paths or malformed chains.
pub fn split_nested_archive_virtual_path(raw: &str) -> Option<Vec<&str>> {
    if !raw.contains("!/") {
        return None;
    }
    let parts: Vec<&str> = raw.split("!/").collect();
    if parts.len() < 2 {
        return None;
    }
    if parts.iter().any(|p| p.trim().is_empty()) {
        return None;
    }
    for &container in &parts[..parts.len() - 1] {
        archive_kind_from_name(container)?;
    }
    Some(parts)
}

/// Splits a virtual archive entry path `C:\x\pkg.tar.gz!/dir/file.txt` (or a nested chain
/// `outer.zip!/inner.tar.gz!/dir/file.txt`) into `(outer_archive, remainder)`.
/// Returns `None` for ordinary paths or malformed nested chains.
pub fn split_archive_virtual_path(raw: &str) -> Option<(&str, &str)> {
    let (arch, inner) = raw.split_once("!/")?;
    if arch.trim().is_empty() || inner.trim().is_empty() {
        return None;
    }
    archive_kind_from_name(arch)?;
    if inner.contains("!/") {
        split_nested_archive_virtual_path(raw)?;
    }
    Some((arch, inner))
}

/// Rejects empty paths, NUL bytes, and parent directory traversal (`..`) components.
pub fn validate_path(path: &Path) -> CoreResult<()> {
    let raw = path.as_os_str().to_string_lossy();
    if raw.trim().is_empty() {
        return Err(CoreError::InvalidInput(
            "路径不能为空 / Path cannot be empty".into(),
        ));
    }
    if raw.contains('\0') {
        return Err(CoreError::InvalidInput(
            "路径包含非法空字符 / Path contains NUL byte".into(),
        ));
    }
    for comp in path.components() {
        if matches!(comp, Component::ParentDir) {
            return Err(CoreError::PermissionDenied(format!(
                "拒绝包含 '..' 的路径 / Traversal path rejected: {}",
                path.display()
            )));
        }
    }
    Ok(())
}

/// Normalizes path string for clean cross-platform display (strips Windows verbatim `\\?\` prefix).
pub fn clean_display_path(path: &Path) -> String {
    let s = path.to_string_lossy().to_string();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        s
    }
}

fn user_home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Resolves a user-supplied path, expanding a leading `~` / `~/` / `~\` via `HOME` or `USERPROFILE`.
pub fn resolve_user_path(raw: &str) -> CoreResult<PathBuf> {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        return Err(CoreError::InvalidInput("路径不能为空".into()));
    }
    let path = if trimmed == "~" {
        user_home_dir().unwrap_or_else(|| PathBuf::from(trimmed))
    } else if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
    {
        match user_home_dir() {
            Some(home) => home.join(rest),
            None => PathBuf::from(trimmed),
        }
    } else {
        PathBuf::from(trimmed)
    };
    validate_path(&path)?;
    Ok(path)
}

static ATOMIC_TMP_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Atomically writes `data` to `path` via a unique sibling temp file, `sync_all()`, handle close,
/// and atomic rename. Preserves non-readonly permissions on Unix and safely replaces read-only
/// targets on Windows. Removes the temporary file on any failure.
pub fn atomic_write_bytes(path: &Path, data: &[u8]) -> io::Result<()> {
    use std::fs::{self, OpenOptions};
    use std::io::Write as _;

    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => {
            fs::create_dir_all(p)?;
            p
        }
        _ => Path::new("."),
    };

    #[cfg(any(unix, windows))]
    let existing_perms = fs::metadata(path).ok().map(|m| m.permissions());

    let pid = std::process::id();
    let mut tmp_path = PathBuf::new();
    let mut tmp_file = None;
    for _ in 0..32 {
        let seq = ATOMIC_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".cleardiff-tmp-{pid}-{seq}.tmp"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(f) => {
                tmp_path = candidate;
                tmp_file = Some(f);
                break;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    let mut file = tmp_file.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            "failed to allocate unique temporary file for atomic write",
        )
    })?;

    if let Err(err) = file.write_all(data).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    // Close file handle before rename (required on Windows).
    drop(file);

    #[cfg(unix)]
    if let Some(perms) = existing_perms.as_ref() {
        if !perms.readonly() {
            let _ = fs::set_permissions(&tmp_path, perms.clone());
        }
    }

    #[cfg(windows)]
    let cleared_readonly = if let Some(ref perms) = existing_perms {
        if perms.readonly() {
            let mut writable = perms.clone();
            #[allow(clippy::permissions_set_readonly_false)]
            writable.set_readonly(false);
            fs::set_permissions(path, writable).is_ok()
        } else {
            false
        }
    } else {
        false
    };

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        #[cfg(windows)]
        if cleared_readonly {
            if let Some(perms) = existing_perms {
                let _ = fs::set_permissions(path, perms);
            }
        }
        return Err(err);
    }

    Ok(())
}

/// Maximum file size eligible for automatic `<filename>.bak` backup on save (512 MiB).
pub const MAX_BAK_BACKUP_BYTES: u64 = 512 * 1024 * 1024;

/// When `enabled && path.is_file()`, atomically copies `path` to `<filename>.bak` in the same
/// directory and returns `Ok(Some(bak_path))`.
///
/// Rejects path traversal (`..`), symlinks escaping the parent directory, symlinked `.bak`
/// targets, and files larger than 512 MiB. Returns `Ok(None)` when disabled or when `path`
/// does not exist as a regular file.
pub fn create_bak_backup_if_enabled(path: &Path, enabled: bool) -> CoreResult<Option<PathBuf>> {
    use std::fs::{self, File, OpenOptions};
    use std::io::Read as _;

    if !enabled {
        return Ok(None);
    }
    validate_path(path)?;

    let link_meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(CoreError::Io(e)),
    };

    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let parent_canon = fs::canonicalize(parent)?;

    if link_meta.file_type().is_symlink() {
        let target_canon = fs::canonicalize(path).map_err(|_| {
            CoreError::PermissionDenied(format!(
                "拒绝为指向无效目标的符号链接创建备份 / Refusing to back up broken symlink: {}",
                clean_display_path(path)
            ))
        })?;
        if !target_canon.starts_with(&parent_canon) {
            return Err(CoreError::PermissionDenied(format!(
                "拒绝为越界符号链接创建 .bak 备份 / Refusing to back up symlink escaping parent directory: {}",
                clean_display_path(path)
            )));
        }
    }

    let real_meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(CoreError::Io(e)),
    };
    if !real_meta.is_file() {
        return Ok(None);
    }
    if real_meta.len() > MAX_BAK_BACKUP_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "文件超过 .bak 自动备份大小上限 (512 MiB): {} / File exceeds 512 MiB .bak backup limit",
            clean_display_path(path)
        )));
    }

    let file_name = path.file_name().ok_or_else(|| {
        CoreError::InvalidInput(
            "无法解析文件名以创建 .bak 备份 / Missing file name for .bak backup".into(),
        )
    })?;
    let mut bak_name = file_name.to_os_string();
    bak_name.push(".bak");
    let bak_path = parent.join(&bak_name);

    if let Ok(bak_meta) = fs::symlink_metadata(&bak_path) {
        if bak_meta.file_type().is_symlink() || bak_meta.is_dir() {
            return Err(CoreError::PermissionDenied(format!(
                "拒绝覆盖符号链接或目录类型的 .bak 目标 / Refusing to overwrite symlink or directory .bak target: {}",
                clean_display_path(&bak_path)
            )));
        }
    }

    #[cfg(any(unix, windows))]
    let existing_bak_perms = fs::metadata(&bak_path).ok().map(|m| m.permissions());
    let pid = std::process::id();
    let mut tmp_path = PathBuf::new();
    let mut tmp_file = None;
    for _ in 0..32 {
        let seq = ATOMIC_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".cleardiff-bak-{pid}-{seq}.tmp"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(f) => {
                tmp_path = candidate;
                tmp_file = Some(f);
                break;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(CoreError::Io(e)),
        }
    }
    let mut dst_file = tmp_file.ok_or_else(|| {
        CoreError::Internal(
            "无法创建临时 .bak 备份文件 / Failed to allocate temporary .bak file".into(),
        )
    })?;

    let copy_result: CoreResult<()> = (|| {
        let src_file = File::open(path)?;
        let mut limited = src_file.take(MAX_BAK_BACKUP_BYTES.saturating_add(1));
        let copied = io::copy(&mut limited, &mut dst_file)?;
        if copied > MAX_BAK_BACKUP_BYTES {
            return Err(CoreError::FileTooLarge(format!(
                "文件超过 .bak 自动备份大小上限 (512 MiB): {} / File exceeds 512 MiB .bak backup limit",
                clean_display_path(path)
            )));
        }
        dst_file.sync_all()?;
        Ok(())
    })();

    drop(dst_file);
    if let Err(err) = copy_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    #[cfg(unix)]
    if let Some(perms) = existing_bak_perms.as_ref() {
        if !perms.readonly() {
            let _ = fs::set_permissions(&tmp_path, perms.clone());
        }
    }

    #[cfg(windows)]
    let cleared_readonly = if let Some(ref perms) = existing_bak_perms {
        if perms.readonly() {
            let mut writable = perms.clone();
            #[allow(clippy::permissions_set_readonly_false)]
            writable.set_readonly(false);
            fs::set_permissions(&bak_path, writable).is_ok()
        } else {
            false
        }
    } else {
        false
    };

    if let Err(err) = fs::rename(&tmp_path, &bak_path) {
        let _ = fs::remove_file(&tmp_path);
        #[cfg(windows)]
        if cleared_readonly {
            if let Some(perms) = existing_bak_perms {
                let _ = fs::set_permissions(&bak_path, perms);
            }
        }
        return Err(CoreError::Io(err));
    }

    Ok(Some(bak_path))
}

/// Detects the most appropriate ClearDiff comparison/merge session kind from 1–3 paths.
pub fn detect_session_kind(left: &Path, right: &Path, base: Option<&Path>) -> SessionKind {
    let l_dir = left.is_dir() || is_archive_path(left) || is_snapshot_path(left);
    let r_dir = right.is_dir() || is_archive_path(right) || is_snapshot_path(right);
    if let Some(b) = base {
        let b_dir = b.is_dir() || is_archive_path(b);
        if l_dir && r_dir && b_dir {
            return SessionKind::FolderMerge;
        }
        return SessionKind::TextMerge;
    }
    if l_dir && r_dir {
        return SessionKind::FolderCompare;
    }
    // Support single and nested virtual archive entry paths (`outer.zip!/inner.tar.gz!/file.png`).
    let effective_left = left.to_string_lossy();
    let effective_right = right.to_string_lossy();
    fn effective_name(raw: &str) -> &str {
        split_nested_archive_virtual_path(raw)
            .and_then(|parts| parts.last().copied())
            .unwrap_or(raw)
    }
    // Route to TextCompare whenever either side is a supported document format (including
    // cross-format comparisons like `notes.txt` vs `contract.pdf` or `draft.doc`) before
    // binary head-byte sniffing can misclassify the document container as HexCompare.
    if document::document_format_of_name(effective_name(&effective_left)).is_some()
        || document::document_format_of_name(effective_name(&effective_right)).is_some()
    {
        return SessionKind::TextCompare;
    }
    let ext_from = |raw: &str, p: &Path| -> Option<String> {
        let target = split_nested_archive_virtual_path(raw)
            .and_then(|parts| parts.last().copied())
            .map(Path::new)
            .unwrap_or(p);
        target
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
    };
    let ext = ext_from(&effective_left, left)
        .or_else(|| ext_from(&effective_right, right))
        .unwrap_or_default();

    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "ico" | "tif" | "tiff" => {
            SessionKind::PictureCompare
        }
        "csv" | "tsv" | "xlsx" | "xls" | "xlsm" | "ods" => SessionKind::TableCompare,
        "docx" | "docm" | "dotx" | "dotm" | "doc" | "dot" | "odt" | "ott" | "rtf" | "pdf"
        | "pptx" | "pptm" | "potx" | "ppt" | "pps" | "pot" | "odp" | "otp" | "ofd" | "epub" => {
            SessionKind::TextCompare
        }
        "exe" | "dll" | "so" | "dylib" | "bin" | "dat" | "o" | "obj" | "a" | "lib" | "wasm"
        | "class" | "pyc" | "mp3" | "mp4" | "mkv" | "wav" | "flac" | "sqlite" | "db" | "tar"
        | "gz" | "7z" | "rar" => SessionKind::HexCompare,
        _ => {
            // Peek first 4KB if file exists to detect binary files
            if let Ok(bytes) = read_head_bytes(left, 4096) {
                if is_probably_binary(&bytes) {
                    return SessionKind::HexCompare;
                }
            }
            if let Ok(bytes) = read_head_bytes(right, 4096) {
                if is_probably_binary(&bytes) {
                    return SessionKind::HexCompare;
                }
            }
            SessionKind::TextCompare
        }
    }
}

/// Returns `true` for existing files that Folder Compare can open as a virtual folder
/// (ZIP family, `.tar`, `.tar.gz` / `.tgz`, single-file `.gz`).
pub fn is_archive_path(path: &Path) -> bool {
    archive_kind(path).is_some()
}

/// Returns true if `path` is a ClearDiff directory snapshot file (`.cdsnap`).
pub fn is_snapshot_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("cdsnap"))
}

fn read_head_bytes(path: &Path, max_len: usize) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut buf = vec![0u8; max_len];
    let n = f.read(&mut buf)?;
    buf.truncate(n);
    Ok(buf)
}

/// Computes lowercase hex SHA-256 digest of a byte slice.
pub fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(data);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Detects syntax language id from file extension for UI highlighting.
pub fn detect_language_from_path(path: &str) -> String {
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "rs" => "rust",
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "tsx",
        "js" | "mjs" | "cjs" => "javascript",
        "jsx" => "jsx",
        "vue" | "html" | "htm" => "html",
        "css" | "scss" | "less" => "css",
        "json" | "jsonc" | "json5" => "json",
        "xml" | "svg" | "plist" | "csproj" | "pom" => "xml",
        "yml" | "yaml" => "yaml",
        "toml" => "toml",
        "py" | "pyw" => "python",
        "java" | "kt" | "kts" => "java",
        "go" => "go",
        "c" | "h" | "cpp" | "cc" | "cxx" | "hpp" | "hh" => "cpp",
        "cs" => "csharp",
        "sql" => "sql",
        "md" | "markdown" => "markdown",
        "sh" | "bash" | "zsh" | "ps1" | "bat" | "cmd" => "shell",
        "ini" | "cfg" | "conf" | "env" | "properties" => "ini",
        _ => "plaintext",
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_parent_traversal() {
        assert!(validate_path(Path::new("../secret.txt")).is_err());
        assert!(validate_path(Path::new("a/b/../../c")).is_err());
        assert!(validate_path(Path::new("valid/path/file.rs")).is_ok());
    }

    #[test]
    fn detects_archive_kinds_and_virtual_paths() {
        assert_eq!(archive_kind_from_name("a.ZIP"), Some(ArchiveKind::Zip));
        assert_eq!(archive_kind_from_name("lib.jar"), Some(ArchiveKind::Zip));
        assert_eq!(archive_kind_from_name("x.tar"), Some(ArchiveKind::Tar));
        assert_eq!(archive_kind_from_name("x.tar.gz"), Some(ArchiveKind::TarGz));
        assert_eq!(archive_kind_from_name("x.TGZ"), Some(ArchiveKind::TarGz));
        assert_eq!(archive_kind_from_name("x.tar.xz"), Some(ArchiveKind::TarXz));
        assert_eq!(archive_kind_from_name("x.TXZ"), Some(ArchiveKind::TarXz));
        assert_eq!(
            archive_kind_from_name("x.tar.bz2"),
            Some(ArchiveKind::TarBz2)
        );
        assert_eq!(archive_kind_from_name("x.TBZ2"), Some(ArchiveKind::TarBz2));
        assert_eq!(archive_kind_from_name("x.tbz"), Some(ArchiveKind::TarBz2));
        assert_eq!(
            archive_kind_from_name("x.tar.zst"),
            Some(ArchiveKind::TarZst)
        );
        assert_eq!(archive_kind_from_name("x.TZST"), Some(ArchiveKind::TarZst));
        assert_eq!(
            archive_kind_from_name("log.txt.gz"),
            Some(ArchiveKind::Gzip)
        );
        assert_eq!(archive_kind_from_name("pkg.7z"), Some(ArchiveKind::SevenZ));
        assert_eq!(archive_kind_from_name("pkg.rar"), Some(ArchiveKind::Rar));
        assert_eq!(archive_kind_from_name("ARCHIVE.RAR"), Some(ArchiveKind::Rar));
        assert_eq!(archive_kind_from_name("notes.txt"), None);
        assert_eq!(archive_kind_from_name("gz"), None);
        assert_eq!(
            split_archive_virtual_path(r"C:\d\p.tgz!/src/a.rs"),
            Some((r"C:\d\p.tgz", "src/a.rs"))
        );
        assert_eq!(
            split_archive_virtual_path("outer.zip!/inner.tar.xz!/dir/file.txt"),
            Some(("outer.zip", "inner.tar.xz!/dir/file.txt"))
        );
        assert_eq!(
            split_nested_archive_virtual_path("outer.zip!/inner.rar!/dir/file.txt"),
            Some(vec!["outer.zip", "inner.rar", "dir/file.txt"])
        );
        assert_eq!(
            split_nested_archive_virtual_path("outer.zip!/inner.tar.gz!/dir/file.txt"),
            Some(vec!["outer.zip", "inner.tar.gz", "dir/file.txt"])
        );
        assert_eq!(
            split_nested_archive_virtual_path("outer.zip!/sub/a.tar.bz2!/b.tar.zst!/doc.md"),
            Some(vec!["outer.zip", "sub/a.tar.bz2", "b.tar.zst", "doc.md"])
        );
        assert_eq!(
            split_nested_archive_virtual_path("outer.zip!/plain_dir!/file.txt"),
            None
        );
        assert_eq!(
            split_archive_virtual_path("outer.zip!/plain_dir!/file.txt"),
            None
        );
        assert_eq!(split_nested_archive_virtual_path("/plain/file.txt"), None);
        assert_eq!(split_archive_virtual_path("/plain/file!/x"), None);
        assert_eq!(split_archive_virtual_path("/a.zip!/"), None);

        let tmp = std::env::temp_dir().join(format!("cleardiff_core_arch_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("dir.zip")).unwrap();
        std::fs::write(tmp.join("f.tar.gz"), b"x").unwrap();
        std::fs::write(tmp.join("f.rar"), b"Rar!").unwrap();
        assert!(
            !is_archive_path(&tmp.join("dir.zip")),
            "directories are never archives"
        );
        assert!(is_archive_path(&tmp.join("f.tar.gz")));
        assert!(is_archive_path(&tmp.join("f.rar")));
        assert_eq!(archive_kind(&tmp.join("f.rar")), Some(ArchiveKind::Rar));
        assert!(!is_archive_path(&tmp.join("missing.zip")));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn bak_backup_creates_atomically_and_guards_traversal_and_missing() {
        let tmp = std::env::temp_dir().join(format!("cleardiff_bak_helper_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let target = tmp.join("settings.json");
        // Missing file -> Ok(None) even when enabled.
        assert_eq!(create_bak_backup_if_enabled(&target, true).unwrap(), None);

        std::fs::write(&target, b"v1-content").unwrap();
        // Disabled -> Ok(None) and no .bak created.
        assert_eq!(create_bak_backup_if_enabled(&target, false).unwrap(), None);
        assert!(!tmp.join("settings.json.bak").exists());

        // Enabled -> creates sibling settings.json.bak with exact bytes.
        let bak = create_bak_backup_if_enabled(&target, true)
            .unwrap()
            .expect("expected .bak path");
        assert_eq!(bak, tmp.join("settings.json.bak"));
        assert_eq!(std::fs::read(&bak).unwrap(), b"v1-content");

        // Overwrites existing .bak cleanly even when existing .bak is read-only.
        let mut perms = std::fs::metadata(&bak).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&bak, perms).unwrap();

        std::fs::write(&target, b"v2-content").unwrap();
        let bak2 = create_bak_backup_if_enabled(&target, true)
            .unwrap()
            .expect("expected updated .bak path");
        assert_eq!(bak2, bak);
        assert_eq!(std::fs::read(&bak2).unwrap(), b"v2-content");

        // Ensure no leftover .cleardiff-bak-*.tmp files remain.
        let leftovers: Vec<_> = std::fs::read_dir(&tmp)
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(".cleardiff-bak-")
            })
            .collect();
        assert!(leftovers.is_empty());

        // Rejects directory standing at <filename>.bak.
        let dir_conflict_target = tmp.join("other.txt");
        std::fs::write(&dir_conflict_target, b"hello").unwrap();
        std::fs::create_dir_all(tmp.join("other.txt.bak")).unwrap();
        assert!(matches!(
            create_bak_backup_if_enabled(&dir_conflict_target, true),
            Err(CoreError::PermissionDenied(_))
        ));

        // Traversal path is rejected.
        assert!(create_bak_backup_if_enabled(Path::new("../escape.txt"), true).is_err());

        // Directory target -> Ok(None).
        assert_eq!(create_bak_backup_if_enabled(&tmp, true).unwrap(), None);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn detects_languages() {
        assert_eq!(detect_language_from_path("src/main.rs"), "rust");
        assert_eq!(detect_language_from_path("app.tsx"), "tsx");
        assert_eq!(detect_language_from_path("data.json"), "json");
        assert_eq!(detect_language_from_path("notes.txt"), "plaintext");
    }

    #[test]
    fn atomic_write_creates_overwrites_and_replaces_readonly() {
        let tmp =
            std::env::temp_dir().join(format!("cleardiff_atomic_write_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let target = tmp.join("nested").join("data.txt");

        atomic_write_bytes(&target, b"first version").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"first version");

        // Mark target read-only, then overwrite atomically.
        let mut perms = std::fs::metadata(&target).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&target, perms).unwrap();

        atomic_write_bytes(&target, b"second version").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"second version");

        // Ensure no leftover .cleardiff-tmp-* files remain.
        let leftovers: Vec<_> = std::fs::read_dir(target.parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(".cleardiff-tmp-")
            })
            .collect();
        assert!(leftovers.is_empty());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn expands_leading_tilde_and_still_rejects_traversal() {
        if let Some(home) = user_home_dir() {
            let expanded = resolve_user_path("~/docs/readme.txt").unwrap();
            assert_eq!(expanded, home.join("docs/readme.txt"));
            let bare = resolve_user_path("~").unwrap();
            assert_eq!(bare, home);
            assert!(resolve_user_path("~/../escape.txt").is_err());
        }
    }

    #[test]
    fn routes_cross_format_and_legacy_office_documents_to_text_compare() {
        let tmp =
            std::env::temp_dir().join(format!("cleardiff_session_kind_doc_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let txt_path = tmp.join("notes.txt");
        let pdf_path = tmp.join("contract.pdf");
        let doc_path = tmp.join("legacy.doc");
        std::fs::write(&txt_path, b"Plain text notes\n").unwrap();
        // Write realistic binary bytes (including NUL) so head-byte sniffing would see binary.
        std::fs::write(&pdf_path, b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\x00\x00\x01\x02").unwrap();
        std::fs::write(
            &doc_path,
            b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1\x00\x00\x00\x00",
        )
        .unwrap();

        assert_eq!(
            detect_session_kind(&txt_path, &pdf_path, None),
            SessionKind::TextCompare
        );
        assert_eq!(
            detect_session_kind(&txt_path, &doc_path, None),
            SessionKind::TextCompare
        );
        assert_eq!(
            detect_session_kind(Path::new("a.doc"), Path::new("b.doc"), None),
            SessionKind::TextCompare
        );
        assert_eq!(
            detect_session_kind(Path::new("a.ppt"), Path::new("b.ppt"), None),
            SessionKind::TextCompare
        );
        assert_eq!(
            detect_session_kind(
                Path::new("notes.txt"),
                Path::new("bundle.zip!/docs/contract.doc"),
                None
            ),
            SessionKind::TextCompare
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
