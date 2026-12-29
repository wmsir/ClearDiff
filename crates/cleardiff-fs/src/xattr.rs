//! Cross-platform file extended attributes (`xattr` on Unix/macOS) and NTFS Alternate Data
//! Streams (`ADS` on Windows) inspection and deterministic SHA-256 digest comparison.
//!
//! Safety bounds:
//! - At most [`MAX_EXTENDED_ATTRS`] (256) attributes/streams are hashed per file.
//! - At most [`MAX_EXTENDED_ATTR_BYTES`] (1 MiB) are read per attribute/stream.
//! - Unsupported filesystems (FAT32, exFAT, tmpfs/procfs returning `ENOTSUP`/`EOPNOTSUPP`,
//!   etc.) gracefully return an empty [`ExtendedAttrDigest`] without panicking.

use std::fmt::Write as _;
use std::path::Path;

use cleardiff_core::{clean_display_path, validate_path, CoreError, CoreResult};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Maximum number of extended attributes or NTFS alternate data streams inspected per file.
pub const MAX_EXTENDED_ATTRS: usize = 256;

/// Maximum bytes read per extended attribute or NTFS alternate data stream (1 MiB).
pub const MAX_EXTENDED_ATTR_BYTES: usize = 1024 * 1024;

/// Deterministic digest of a local file's extended attributes (`xattr`) or NTFS Alternate Data
/// Streams (`ADS`), sorted lexicographically by attribute name.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtendedAttrDigest {
    /// Sorted list of extended attribute / ADS names (capped at [`MAX_EXTENDED_ATTRS`]).
    pub names: Vec<String>,
    /// Lowercase hex SHA-256 over all sorted `(name, value)` pairs; empty when `names` is empty.
    pub combined_sha256: String,
}

fn format_sha256_hex(bytes: &[u8; 32]) -> String {
    let mut hex = String::with_capacity(64);
    for b in bytes {
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

fn build_extended_attr_digest(mut entries: Vec<(String, Vec<u8>)>) -> ExtendedAttrDigest {
    if entries.is_empty() {
        return ExtendedAttrDigest::default();
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    entries.dedup_by(|a, b| a.0 == b.0);
    if entries.len() > MAX_EXTENDED_ATTRS {
        entries.truncate(MAX_EXTENDED_ATTRS);
    }

    let mut hasher = Sha256::new();
    let mut names = Vec::with_capacity(entries.len());
    for (name, mut value) in entries {
        if value.len() > MAX_EXTENDED_ATTR_BYTES {
            value.truncate(MAX_EXTENDED_ATTR_BYTES);
        }
        hasher.update((name.len() as u64).to_le_bytes());
        hasher.update(name.as_bytes());
        hasher.update((value.len() as u64).to_le_bytes());
        hasher.update(&value);
        names.push(name);
    }
    let digest: [u8; 32] = hasher.finalize().into();
    ExtendedAttrDigest {
        names,
        combined_sha256: format_sha256_hex(&digest),
    }
}

/// Normalizes a Windows `WIN32_FIND_STREAM_DATA.cStreamName` entry (such as
/// `":Zone.Identifier:$DATA"` or `":cleardiff_test_ads:$DATA"`), returning `None` for the
/// primary unnamed `"::$DATA"` stream.
#[cfg(any(windows, test))]
fn normalize_windows_ads_name(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.eq_ignore_ascii_case("::$DATA") {
        return None;
    }
    let without_lead = raw.strip_prefix(':').unwrap_or(raw);
    let trimmed = if without_lead.len() >= 6
        && without_lead[without_lead.len() - 6..].eq_ignore_ascii_case(":$DATA")
    {
        &without_lead[..without_lead.len() - 6]
    } else {
        without_lead
    };
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Reads extended attributes (`xattr` on Unix) or NTFS Alternate Data Streams (`ADS` on Windows)
/// for a local filesystem path and computes its deterministic [`ExtendedAttrDigest`].
///
/// Returns an empty digest when the underlying filesystem does not support extended attributes
/// or alternate data streams.
pub fn read_extended_attr_digest(path: &Path) -> CoreResult<ExtendedAttrDigest> {
    validate_path(path)?;
    if !path.exists() {
        return Err(CoreError::NotFound(clean_display_path(path)));
    }
    read_extended_attr_digest_platform(path)
}

#[cfg(windows)]
fn read_extended_attr_digest_platform(path: &Path) -> CoreResult<ExtendedAttrDigest> {
    use std::ffi::{c_void, OsString};
    use std::fs::File;
    use std::io::Read;
    use std::iter::once;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::PathBuf;

    use windows_sys::Win32::Foundation::{
        GetLastError, ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_HANDLE_EOF,
        ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED,
        ERROR_PATH_NOT_FOUND, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FindClose, FindFirstStreamW, FindNextStreamW, FindStreamInfoStandard,
        WIN32_FIND_STREAM_DATA,
    };

    const MAX_ENUMERATED_STREAMS: usize = 4096;

    struct FindStreamGuard(HANDLE);

    impl Drop for FindStreamGuard {
        fn drop(&mut self) {
            if self.0 != INVALID_HANDLE_VALUE {
                // SAFETY: `self.0` is a valid stream search handle returned by `FindFirstStreamW`.
                unsafe {
                    FindClose(self.0);
                }
            }
        }
    }

    let wide_path: Vec<u16> = path.as_os_str().encode_wide().chain(once(0)).collect();
    // SAFETY: `WIN32_FIND_STREAM_DATA` is a plain C struct where all-zero initialization is valid.
    let mut find_data: WIN32_FIND_STREAM_DATA = unsafe { std::mem::zeroed() };

    // SAFETY: `wide_path` is NUL-terminated UTF-16 and `find_data` points to valid writable storage.
    let handle = unsafe {
        FindFirstStreamW(
            wide_path.as_ptr(),
            FindStreamInfoStandard,
            (&mut find_data as *mut WIN32_FIND_STREAM_DATA).cast::<c_void>(),
            0,
        )
    };

    if handle == INVALID_HANDLE_VALUE {
        // SAFETY: `GetLastError` reads the calling thread's last Win32 error code.
        let code = unsafe { GetLastError() };
        if code == ERROR_FILE_NOT_FOUND || code == ERROR_PATH_NOT_FOUND {
            return Err(CoreError::NotFound(clean_display_path(path)));
        }
        if code == ERROR_HANDLE_EOF
            || code == ERROR_INVALID_FUNCTION
            || code == ERROR_NOT_SUPPORTED
            || code == ERROR_INVALID_PARAMETER
            || code == ERROR_ACCESS_DENIED
        {
            return Ok(ExtendedAttrDigest::default());
        }
        return Err(CoreError::Io(std::io::Error::from_raw_os_error(
            code as i32,
        )));
    }

    let guard = FindStreamGuard(handle);
    let mut raw_streams: Vec<(String, OsString, i64)> = Vec::new();

    loop {
        let nul_pos = find_data
            .cStreamName
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(find_data.cStreamName.len());
        let raw_os = OsString::from_wide(&find_data.cStreamName[..nul_pos]);
        let raw_lossy = raw_os.to_string_lossy();
        if let Some(display_name) = normalize_windows_ads_name(&raw_lossy) {
            raw_streams.push((display_name, raw_os, find_data.StreamSize));
            if raw_streams.len() >= MAX_ENUMERATED_STREAMS {
                break;
            }
        }

        // SAFETY: `guard.0` is a valid search handle and `find_data` is writable.
        let next_ok = unsafe {
            FindNextStreamW(
                guard.0,
                (&mut find_data as *mut WIN32_FIND_STREAM_DATA).cast::<c_void>(),
            )
        };
        if next_ok == 0 {
            break;
        }
    }
    drop(guard);

    if raw_streams.is_empty() {
        return Ok(ExtendedAttrDigest::default());
    }

    raw_streams.sort_by(|a, b| a.0.cmp(&b.0));
    raw_streams.dedup_by(|a, b| a.0 == b.0);
    if raw_streams.len() > MAX_EXTENDED_ATTRS {
        raw_streams.truncate(MAX_EXTENDED_ATTRS);
    }

    let mut entries: Vec<(String, Vec<u8>)> = Vec::with_capacity(raw_streams.len());
    for (display_name, raw_os, stream_size) in raw_streams {
        let mut full_stream = OsString::from(path.as_os_str());
        full_stream.push(&raw_os);
        let stream_path = PathBuf::from(full_stream);
        let mut buf = Vec::new();
        if let Ok(file) = File::open(&stream_path) {
            let cap_hint = (stream_size.max(0) as usize).min(MAX_EXTENDED_ATTR_BYTES);
            buf.reserve(cap_hint.min(64 * 1024));
            let _ = file
                .take(MAX_EXTENDED_ATTR_BYTES as u64)
                .read_to_end(&mut buf);
        }
        entries.push((display_name, buf));
    }

    Ok(build_extended_attr_digest(entries))
}

#[cfg(all(unix, any(target_os = "macos", target_os = "linux", target_os = "android")))]
fn read_extended_attr_digest_platform(path: &Path) -> CoreResult<ExtendedAttrDigest> {
    use std::ffi::{c_void, CString};
    use std::os::unix::ffi::OsStrExt;
    use std::ptr;

    const MAX_XATTR_LIST_BYTES: usize = 1024 * 1024;

    fn is_unsupported_errno(err: &std::io::Error) -> bool {
        matches!(
            err.raw_os_error(),
            Some(code)
                if code == libc::ENOTSUP
                    || code == libc::EOPNOTSUPP
                    || code == libc::ENOSYS
                    || code == libc::EPERM
                    || code == libc::EACCES
                    || code == libc::EINVAL
        )
    }

    #[cfg(target_os = "macos")]
    fn is_missing_attr_errno(err: &std::io::Error) -> bool {
        matches!(
            err.raw_os_error(),
            Some(code) if code == libc::ENOATTR || code == libc::ENODATA || code == libc::ENOENT
        )
    }

    #[cfg(not(target_os = "macos"))]
    fn is_missing_attr_errno(err: &std::io::Error) -> bool {
        matches!(
            err.raw_os_error(),
            Some(code) if code == libc::ENODATA || code == libc::ENOENT
        )
    }

    #[cfg(target_os = "macos")]
    unsafe fn raw_listxattr(
        path: *const libc::c_char,
        buf: *mut libc::c_char,
        size: libc::size_t,
    ) -> libc::ssize_t {
        libc::listxattr(path, buf, size, 0)
    }

    #[cfg(not(target_os = "macos"))]
    unsafe fn raw_listxattr(
        path: *const libc::c_char,
        buf: *mut libc::c_char,
        size: libc::size_t,
    ) -> libc::ssize_t {
        libc::listxattr(path, buf, size)
    }

    #[cfg(target_os = "macos")]
    unsafe fn raw_getxattr(
        path: *const libc::c_char,
        name: *const libc::c_char,
        buf: *mut c_void,
        size: libc::size_t,
    ) -> libc::ssize_t {
        libc::getxattr(path, name, buf, size, 0, 0)
    }

    #[cfg(not(target_os = "macos"))]
    unsafe fn raw_getxattr(
        path: *const libc::c_char,
        name: *const libc::c_char,
        buf: *mut c_void,
        size: libc::size_t,
    ) -> libc::ssize_t {
        libc::getxattr(path, name, buf, size)
    }

    let c_path = CString::new(path.as_os_str().as_bytes()).map_err(|_| {
        CoreError::InvalidInput(format!(
            "路径包含非法空字符 / Path contains interior NUL byte: {}",
            clean_display_path(path)
        ))
    })?;

    // SAFETY: `c_path` is NUL-terminated; passing null buffer and 0 size queries required list size.
    let initial_len = unsafe { raw_listxattr(c_path.as_ptr(), ptr::null_mut(), 0) };
    if initial_len < 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ENOENT) {
            return Err(CoreError::NotFound(clean_display_path(path)));
        }
        if is_unsupported_errno(&err) || is_missing_attr_errno(&err) {
            return Ok(ExtendedAttrDigest::default());
        }
        return Err(CoreError::Io(err));
    }
    if initial_len == 0 {
        return Ok(ExtendedAttrDigest::default());
    }

    let mut buf_len = (initial_len as usize).min(MAX_XATTR_LIST_BYTES);
    let mut list_buf: Vec<u8> = Vec::new();
    for _ in 0..3 {
        list_buf.resize(buf_len, 0);
        // SAFETY: `c_path` is NUL-terminated and `list_buf` has `buf_len` writable bytes.
        let written = unsafe {
            raw_listxattr(
                c_path.as_ptr(),
                list_buf.as_mut_ptr().cast::<libc::c_char>(),
                list_buf.len(),
            )
        };
        if written >= 0 {
            list_buf.truncate(written as usize);
            break;
        }
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ERANGE) && buf_len < MAX_XATTR_LIST_BYTES {
            buf_len = buf_len.saturating_mul(2).min(MAX_XATTR_LIST_BYTES);
            continue;
        }
        return Ok(ExtendedAttrDigest::default());
    }

    let mut raw_names: Vec<(String, Vec<u8>)> = list_buf
        .split(|&b| b == 0)
        .filter(|slice| !slice.is_empty())
        .map(|slice| (String::from_utf8_lossy(slice).into_owned(), slice.to_vec()))
        .collect();
    if raw_names.is_empty() {
        return Ok(ExtendedAttrDigest::default());
    }

    raw_names.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    raw_names.dedup_by(|a, b| a.0 == b.0);
    if raw_names.len() > MAX_EXTENDED_ATTRS {
        raw_names.truncate(MAX_EXTENDED_ATTRS);
    }

    let mut entries: Vec<(String, Vec<u8>)> = Vec::with_capacity(raw_names.len());
    for (display_name, name_bytes) in raw_names {
        let Ok(c_name) = CString::new(name_bytes) else {
            continue;
        };
        // SAFETY: `c_path` and `c_name` are valid NUL-terminated strings; size 0 queries byte length.
        let val_size =
            unsafe { raw_getxattr(c_path.as_ptr(), c_name.as_ptr(), ptr::null_mut(), 0) };
        if val_size < 0 {
            let err = std::io::Error::last_os_error();
            if is_missing_attr_errno(&err) || is_unsupported_errno(&err) {
                continue;
            }
            return Err(CoreError::Io(err));
        }
        let size_usize = val_size as usize;
        if size_usize == 0 {
            entries.push((display_name, Vec::new()));
            continue;
        }
        if size_usize > MAX_EXTENDED_ATTR_BYTES {
            // Do not allocate beyond 1 MiB for DoS safety; hash a deterministic size sentinel.
            let mut sentinel = Vec::with_capacity(24);
            sentinel.extend_from_slice(b"__OVER_LIMIT__");
            sentinel.extend_from_slice(&(size_usize as u64).to_le_bytes());
            entries.push((display_name, sentinel));
            continue;
        }

        let mut val_buf = vec![0u8; size_usize];
        // SAFETY: `val_buf` has `size_usize` writable bytes and `c_path`/`c_name` are NUL-terminated.
        let read_len = unsafe {
            raw_getxattr(
                c_path.as_ptr(),
                c_name.as_ptr(),
                val_buf.as_mut_ptr().cast::<c_void>(),
                val_buf.len(),
            )
        };
        if read_len >= 0 {
            val_buf.truncate((read_len as usize).min(MAX_EXTENDED_ATTR_BYTES));
            entries.push((display_name, val_buf));
        }
    }

    Ok(build_extended_attr_digest(entries))
}

#[cfg(not(any(
    windows,
    all(unix, any(target_os = "macos", target_os = "linux", target_os = "android"))
)))]
fn read_extended_attr_digest_platform(_path: &Path) -> CoreResult<ExtendedAttrDigest> {
    Ok(ExtendedAttrDigest::default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cleardiff_xattr_{tag}_{}_{}",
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

    #[test]
    fn build_digest_sorts_dedups_caps_at_256_and_is_collision_resistant() {
        assert_eq!(
            build_extended_attr_digest(Vec::new()),
            ExtendedAttrDigest::default()
        );

        let d1 = build_extended_attr_digest(vec![
            ("b".into(), b"2".to_vec()),
            ("a".into(), b"1".to_vec()),
        ]);
        let d2 = build_extended_attr_digest(vec![
            ("a".into(), b"1".to_vec()),
            ("b".into(), b"2".to_vec()),
        ]);
        assert_eq!(d1, d2);
        assert_eq!(d1.names, vec!["a", "b"]);
        assert_eq!(d1.combined_sha256.len(), 64);

        // Length-prefixing prevents ("ab","c") vs ("a","bc") collisions.
        let c1 = build_extended_attr_digest(vec![("ab".into(), b"c".to_vec())]);
        let c2 = build_extended_attr_digest(vec![("a".into(), b"bc".to_vec())]);
        assert_ne!(c1.combined_sha256, c2.combined_sha256);

        // Cap at MAX_EXTENDED_ATTRS (256)
        let many: Vec<(String, Vec<u8>)> = (0..300)
            .map(|i| (format!("attr_{i:04}"), vec![(i & 0xff) as u8]))
            .collect();
        let capped = build_extended_attr_digest(many);
        assert_eq!(capped.names.len(), MAX_EXTENDED_ATTRS);
        assert_eq!(capped.names[0], "attr_0000");
        assert_eq!(capped.names[255], "attr_0255");
    }

    #[test]
    fn windows_ads_name_normalization_skips_primary_and_cleans_suffix() {
        assert_eq!(normalize_windows_ads_name("::$DATA"), None);
        assert_eq!(normalize_windows_ads_name("::$data"), None);
        assert_eq!(normalize_windows_ads_name(""), None);
        assert_eq!(
            normalize_windows_ads_name(":cleardiff_test_ads:$DATA").as_deref(),
            Some("cleardiff_test_ads")
        );
        assert_eq!(
            normalize_windows_ads_name(":Zone.Identifier:$DATA").as_deref(),
            Some("Zone.Identifier")
        );
        assert_eq!(
            normalize_windows_ads_name(":custom:$EA").as_deref(),
            Some("custom:$EA")
        );
    }

    #[test]
    fn missing_file_returns_not_found() {
        let tmp = make_temp_dir("missing");
        let missing = tmp.join("does_not_exist.txt");
        let err = read_extended_attr_digest(&missing).unwrap_err();
        assert!(matches!(err, CoreError::NotFound(_)));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[cfg(windows)]
    #[test]
    fn windows_ntfs_ads_digest_and_folder_compare_detect_stream_diffs() {
        use crate::compare::{compare_folders, FolderCompareOptions, FolderDiffStatus};

        let tmp = make_temp_dir("win_ads");
        let left_dir = tmp.join("left");
        let right_dir = tmp.join("right");
        std::fs::create_dir_all(&left_dir).unwrap();
        std::fs::create_dir_all(&right_dir).unwrap();

        let left_file = left_dir.join("doc.txt");
        let right_file = right_dir.join("doc.txt");
        std::fs::write(&left_file, b"identical body content\n").unwrap();
        std::fs::write(&right_file, b"identical body content\n").unwrap();

        // Try creating NTFS Alternate Data Stream `:cleardiff_test_ads`.
        // Skip gracefully if the temp volume is non-NTFS (e.g. FAT32/exFAT).
        let left_ads_path = format!("{}:cleardiff_test_ads", left_file.display());
        if std::fs::write(&left_ads_path, b"ads-payload-v1").is_err() {
            let _ = std::fs::remove_dir_all(&tmp);
            return;
        }
        let right_ads_path = format!("{}:cleardiff_test_ads", right_file.display());
        std::fs::write(&right_ads_path, b"ads-payload-v2").unwrap();

        let d_left = read_extended_attr_digest(&left_file).unwrap();
        let d_right = read_extended_attr_digest(&right_file).unwrap();
        assert!(
            d_left.names.iter().any(|n| n == "cleardiff_test_ads"),
            "expected cleardiff_test_ads in {:?}",
            d_left.names
        );
        assert!(
            d_right.names.iter().any(|n| n == "cleardiff_test_ads"),
            "expected cleardiff_test_ads in {:?}",
            d_right.names
        );
        assert_ne!(d_left.combined_sha256, d_right.combined_sha256);

        // With compare_extended_attrs = false, identical file bodies compare as Same
        let res_off = compare_folders(&left_dir, &right_dir, &FolderCompareOptions::default())
            .unwrap();
        let node_off = res_off
            .entries
            .iter()
            .find(|e| e.rel_path == "doc.txt")
            .unwrap();
        assert_eq!(node_off.status, FolderDiffStatus::Same);
        assert!(!node_off.extended_attr_diff);
        assert!(node_off.left_extended_attrs.is_empty());

        // With compare_extended_attrs = true, differing ADS upgrades Same -> Diff!
        let res_on = compare_folders(
            &left_dir,
            &right_dir,
            &FolderCompareOptions {
                compare_extended_attrs: true,
                ..Default::default()
            },
        )
        .unwrap();
        let node_on = res_on
            .entries
            .iter()
            .find(|e| e.rel_path == "doc.txt")
            .unwrap();
        assert_eq!(node_on.status, FolderDiffStatus::Diff);
        assert!(node_on.extended_attr_diff);
        assert!(node_on
            .left_extended_attrs
            .iter()
            .any(|n| n == "cleardiff_test_ads"));
        assert!(node_on
            .right_extended_attrs
            .iter()
            .any(|n| n == "cleardiff_test_ads"));

        // Make both ADS values identical -> compare_extended_attrs = true reports Same!
        std::fs::write(&right_ads_path, b"ads-payload-v1").unwrap();
        let res_same = compare_folders(
            &left_dir,
            &right_dir,
            &FolderCompareOptions {
                compare_extended_attrs: true,
                ..Default::default()
            },
        )
        .unwrap();
        let node_same = res_same
            .entries
            .iter()
            .find(|e| e.rel_path == "doc.txt")
            .unwrap();
        assert_eq!(node_same.status, FolderDiffStatus::Same);
        assert!(!node_same.extended_attr_diff);
        assert!(node_same
            .left_extended_attrs
            .iter()
            .any(|n| n == "cleardiff_test_ads"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[cfg(all(unix, any(target_os = "macos", target_os = "linux", target_os = "android")))]
    #[test]
    fn unix_xattr_digest_and_folder_compare_detect_attr_diffs_with_graceful_skip() {
        use std::ffi::{c_void, CString};
        use std::os::unix::ffi::OsStrExt;

        use crate::compare::{compare_folders, FolderCompareOptions, FolderDiffStatus};

        fn try_set_xattr(path: &Path, name: &str, value: &[u8]) -> bool {
            let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
                return false;
            };
            let Ok(c_name) = CString::new(name) else {
                return false;
            };
            #[cfg(target_os = "macos")]
            let rc = unsafe {
                libc::setxattr(
                    c_path.as_ptr(),
                    c_name.as_ptr(),
                    value.as_ptr().cast::<c_void>(),
                    value.len(),
                    0,
                    0,
                )
            };
            #[cfg(not(target_os = "macos"))]
            let rc = unsafe {
                libc::setxattr(
                    c_path.as_ptr(),
                    c_name.as_ptr(),
                    value.as_ptr().cast::<c_void>(),
                    value.len(),
                    0,
                )
            };
            rc == 0
        }

        let tmp = make_temp_dir("unix_xattr");
        let left_dir = tmp.join("left");
        let right_dir = tmp.join("right");
        std::fs::create_dir_all(&left_dir).unwrap();
        std::fs::create_dir_all(&right_dir).unwrap();

        let left_file = left_dir.join("doc.txt");
        let right_file = right_dir.join("doc.txt");
        std::fs::write(&left_file, b"identical body content\n").unwrap();
        std::fs::write(&right_file, b"identical body content\n").unwrap();

        // Gracefully skip if temp filesystem does not support user xattrs (e.g. tmpfs/container).
        if !try_set_xattr(&left_file, "user.cleardiff_test", b"val-left") {
            let empty = read_extended_attr_digest(&left_file).unwrap();
            assert!(empty.names.is_empty());
            let _ = std::fs::remove_dir_all(&tmp);
            return;
        }
        assert!(try_set_xattr(&right_file, "user.cleardiff_test", b"val-right"));

        let d_left = read_extended_attr_digest(&left_file).unwrap();
        let d_right = read_extended_attr_digest(&right_file).unwrap();
        assert!(d_left.names.iter().any(|n| n == "user.cleardiff_test"));
        assert_ne!(d_left.combined_sha256, d_right.combined_sha256);

        let res_on = compare_folders(
            &left_dir,
            &right_dir,
            &FolderCompareOptions {
                compare_extended_attrs: true,
                ..Default::default()
            },
        )
        .unwrap();
        let node = res_on
            .entries
            .iter()
            .find(|e| e.rel_path == "doc.txt")
            .unwrap();
        assert_eq!(node.status, FolderDiffStatus::Diff);
        assert!(node.extended_attr_diff);
        assert!(node
            .left_extended_attrs
            .iter()
            .any(|n| n == "user.cleardiff_test"));

        assert!(try_set_xattr(&right_file, "user.cleardiff_test", b"val-left"));
        let res_same = compare_folders(
            &left_dir,
            &right_dir,
            &FolderCompareOptions {
                compare_extended_attrs: true,
                ..Default::default()
            },
        )
        .unwrap();
        let node_same = res_same
            .entries
            .iter()
            .find(|e| e.rel_path == "doc.txt")
            .unwrap();
        assert_eq!(node_same.status, FolderDiffStatus::Same);
        assert!(!node_same.extended_attr_diff);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
