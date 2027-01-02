use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rayon::prelude::*;

use cleardiff_core::{
    clean_display_path, split_archive_virtual_path, validate_path, CoreError, CoreResult,
};

pub use crate::archive::read_archive_entry_bytes;

/// Validates a relative path used inside folder sync / folder merge / archives.
/// Rejects empty strings, NUL bytes, Windows drive prefixes, root slashes, `.` and `..`,
/// requiring every component to be `Component::Normal`.
pub(crate) fn validate_rel_path(rel: &str) -> CoreResult<PathBuf> {
    if rel.contains('\0') {
        return Err(CoreError::PermissionDenied(format!(
            "相对路径包含非法空字符 / NUL byte in relative path: {rel}"
        )));
    }
    let normalized = rel.replace('\\', "/");
    if normalized.trim().is_empty() {
        return Err(CoreError::PermissionDenied(
            "相对路径不能为空 / Relative path cannot be empty".into(),
        ));
    }
    if normalized.starts_with('/') {
        return Err(CoreError::PermissionDenied(format!(
            "拒绝绝对路径 / Absolute relative path rejected: {rel}"
        )));
    }
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(CoreError::PermissionDenied(format!(
            "拒绝带盘符的路径 / Drive-prefixed path rejected: {rel}"
        )));
    }

    let mut out = PathBuf::new();
    let mut count = 0usize;
    for comp in Path::new(&normalized).components() {
        match comp {
            Component::Normal(seg) => {
                out.push(seg);
                count += 1;
            }
            _ => {
                return Err(CoreError::PermissionDenied(format!(
                    "非法的相对路径 / Invalid relative path: {rel}"
                )));
            }
        }
    }
    if count == 0 {
        return Err(CoreError::PermissionDenied(format!(
            "非法的相对路径 / Empty relative path: {rel}"
        )));
    }
    Ok(out)
}

fn reject_archive_virtual(path: &Path, action: &str) -> CoreResult<()> {
    let raw = path.to_string_lossy();
    if split_archive_virtual_path(&raw).is_some() {
        return Err(CoreError::PermissionDenied(format!(
            "无法对只读压缩包条目执行{action} / Cannot {action} read-only archive entry: {raw}"
        )));
    }
    Ok(())
}

fn set_readonly(path: &Path, readonly: bool) -> std::io::Result<()> {
    let mut perms = std::fs::metadata(path)?.permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    if perms.readonly() != readonly {
        perms.set_readonly(readonly);
        std::fs::set_permissions(path, perms)?;
    }
    Ok(())
}

/// Reads Windows RHSA (`0x27`: `READONLY | HIDDEN | SYSTEM | ARCHIVE`) attribute bits for `path`
/// on Windows. Returns `Ok(None)` on non-Windows platforms.
pub fn get_win_attributes(path: &Path) -> CoreResult<Option<u32>> {
    validate_path(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let meta = std::fs::symlink_metadata(path).map_err(|e| {
            if e.kind() == ErrorKind::NotFound {
                CoreError::NotFound(clean_display_path(path))
            } else {
                CoreError::Io(e)
            }
        })?;
        Ok(Some(meta.file_attributes() & crate::compare::WIN_ATTR_RHSA_MASK))
    }
    #[cfg(not(windows))]
    {
        let _ = std::fs::symlink_metadata(path).map_err(|e| {
            if e.kind() == ErrorKind::NotFound {
                CoreError::NotFound(clean_display_path(path))
            } else {
                CoreError::Io(e)
            }
        })?;
        Ok(None)
    }
}

/// Applies the Windows RHSA (`0x27`) attribute bits to `path` while preserving all non-RHSA OS
/// attributes (such as directory, compression, encryption, or reparse flags).
///
/// On non-Windows platforms, safely mirrors the `READONLY` bit via standard file permissions.
pub fn set_win_attributes(path: &Path, rhsa_mask: u32) -> CoreResult<()> {
    validate_path(path)?;
    reject_archive_virtual(path, "修改文件属性")?;
    let masked = rhsa_mask & crate::compare::WIN_ATTR_RHSA_MASK;
    #[cfg(windows)]
    {
        use std::iter::once;
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            GetFileAttributesW, SetFileAttributesW, FILE_ATTRIBUTE_NORMAL, INVALID_FILE_ATTRIBUTES,
        };

        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(once(0)).collect();
        // SAFETY: `wide` is a NUL-terminated UTF-16 path.
        let current = unsafe { GetFileAttributesW(wide.as_ptr()) };
        if current == INVALID_FILE_ATTRIBUTES {
            let err = std::io::Error::last_os_error();
            return Err(if err.kind() == ErrorKind::NotFound {
                CoreError::NotFound(clean_display_path(path))
            } else {
                CoreError::Io(err)
            });
        }
        let preserved = current & !(crate::compare::WIN_ATTR_RHSA_MASK | FILE_ATTRIBUTE_NORMAL);
        let desired = preserved | masked;
        let final_attrs = if desired == 0 {
            FILE_ATTRIBUTE_NORMAL
        } else {
            desired
        };
        if final_attrs == current {
            return Ok(());
        }
        // SAFETY: `wide` is a NUL-terminated UTF-16 path and `final_attrs` is a valid attribute mask.
        let ok = unsafe { SetFileAttributesW(wide.as_ptr(), final_attrs) };
        if ok == 0 {
            return Err(CoreError::Io(std::io::Error::last_os_error()));
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        set_readonly(path, (masked & crate::compare::WIN_ATTR_READONLY) != 0)?;
        Ok(())
    }
}

/// Mirrors Windows RHSA (`READONLY | HIDDEN | SYSTEM | ARCHIVE`) file attributes from `src` to
/// `dst`. On non-Windows platforms, safely mirrors the read-only flag.
pub fn sync_win_attributes(src: &Path, dst: &Path) -> CoreResult<()> {
    validate_path(src)?;
    validate_path(dst)?;
    reject_archive_virtual(dst, "同步文件属性")?;
    let src_meta = std::fs::symlink_metadata(src)?;
    if is_symlink_or_reparse(&src_meta) {
        return Ok(());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let src_mask = src_meta.file_attributes() & crate::compare::WIN_ATTR_RHSA_MASK;
        set_win_attributes(dst, src_mask)
    }
    #[cfg(not(windows))]
    {
        set_readonly(dst, src_meta.permissions().readonly())?;
        Ok(())
    }
}

fn set_modified_time(path: &Path, mtime: SystemTime) -> std::io::Result<()> {
    let f = OpenOptions::new().write(true).open(path)?;
    f.set_modified(mtime)
}

fn same_canonical_path(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => a == b,
    }
}

/// Checks if `dst` resolves to `src` or any descendant inside `src` (even when `dst` does not exist yet).
fn is_same_or_descendant(src: &Path, dst: &Path) -> bool {
    let Ok(canon_src) = std::fs::canonicalize(src) else {
        return false;
    };
    if let Ok(canon_dst) = std::fs::canonicalize(dst) {
        return canon_dst.starts_with(&canon_src);
    }
    // Walk up `dst` until an existing ancestor can be canonicalized
    let mut cur = dst.to_path_buf();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    while !cur.exists() {
        if let Some(name) = cur.file_name() {
            tail.push(name.to_os_string());
        } else {
            break;
        }
        if !cur.pop() {
            break;
        }
    }
    if let Ok(mut resolved) = std::fs::canonicalize(&cur) {
        for seg in tail.into_iter().rev() {
            resolved.push(seg);
        }
        return resolved.starts_with(&canon_src);
    }
    false
}

/// Bulk-copy variant for folder sync, merge, and multi-entry copy: keeps atomic temp-file + rename
/// safety while omitting per-file `fsync` (`sync_all`) barriers so copying thousands of files stays fast.
pub(crate) fn copy_path_bulk(src: &Path, dst: &Path) -> CoreResult<u64> {
    copy_path_inner(src, dst, false, 64 * 1024, None)
}

/// Throttled bulk-copy variant for folder sync: copies regular files in `chunk_size`-byte chunks
/// invoking `on_chunk(bytes_written)` after each chunk so callers can enforce bandwidth caps.
pub(crate) fn copy_path_bulk_throttled(
    src: &Path,
    dst: &Path,
    chunk_size: usize,
    on_chunk: Option<&(dyn Fn(usize) + Sync)>,
) -> CoreResult<u64> {
    copy_path_inner(src, dst, false, chunk_size.max(1024), on_chunk)
}

pub fn copy_path(src: &Path, dst: &Path) -> CoreResult<u64> {
    copy_path_inner(src, dst, true, 64 * 1024, None)
}

fn copy_path_inner(
    src: &Path,
    dst: &Path,
    sync_durably: bool,
    chunk_size: usize,
    on_chunk: Option<&(dyn Fn(usize) + Sync)>,
) -> CoreResult<u64> {
    validate_path(src)?;
    validate_path(dst)?;
    reject_archive_virtual(dst, "写入")?;

    // Support copying/extracting a single file out of an archive virtual path (`pkg.tar.gz!/a.txt`)
    let src_str = src.to_string_lossy();
    if let Some((arch, inner)) = split_archive_virtual_path(&src_str) {
        if let Ok(dst_meta) = std::fs::symlink_metadata(dst) {
            if is_symlink_or_reparse(&dst_meta) {
                return Err(CoreError::PermissionDenied(format!(
                    "拒绝通过目标符号链接覆盖外部文件 / Refusing to overwrite through destination symlink: {}",
                    clean_display_path(dst)
                )));
            }
        }
        let bytes = read_archive_entry_bytes(Path::new(arch), inner)?;
        cleardiff_core::atomic_write_bytes(dst, &bytes)?;
        if let Some(cb) = on_chunk {
            for slice in bytes.chunks(chunk_size) {
                cb(slice.len());
            }
        }
        return Ok(bytes.len() as u64);
    }

    let meta = std::fs::symlink_metadata(src)
        .map_err(|_| CoreError::NotFound(src.display().to_string()))?;

    if meta.is_dir() {
        if is_same_or_descendant(src, dst) {
            return Err(CoreError::InvalidInput(format!(
                "无法将文件夹复制到其自身或子目录中 / Cannot copy directory into itself: {} -> {}",
                src.display(),
                dst.display()
            )));
        }
        let mut visited = HashSet::new();
        if let Ok(c) = std::fs::canonicalize(src) {
            visited.insert(c);
        }
        return copy_dir_recursive(src, dst, &mut visited);
    }

    if dst.exists() && same_canonical_path(src, dst) {
        return Ok(0);
    }
    copy_single_file_opts(src, dst, sync_durably, chunk_size, on_chunk)
}

/// Returns `true` if `meta` is a symlink (including Windows symlinks and NTFS junctions,
/// while allowing OneDrive / Cloud Files / WOF reparse points).
pub(crate) fn is_symlink_or_reparse(meta: &std::fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

/// Resolves a validated relative path under `root`, rejecting any symlink or NTFS junction
/// along intermediate or leaf components and verifying canonical containment under `root`.
pub(crate) fn resolve_confined_child(root: &Path, safe_rel: &Path) -> CoreResult<PathBuf> {
    let canon_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    resolve_confined_child_with_canon(root, &canon_root, safe_rel)
}

pub(crate) fn resolve_confined_child_with_canon(
    root: &Path,
    canon_root: &Path,
    safe_rel: &Path,
) -> CoreResult<PathBuf> {
    let mut cur = root.to_path_buf();
    let mut deepest_existing: Option<PathBuf> = None;
    for comp in safe_rel.components() {
        let std::path::Component::Normal(seg) = comp else {
            return Err(CoreError::PermissionDenied(format!(
                "拒绝非法相对路径组件 / Unsafe relative path component: {}",
                safe_rel.display()
            )));
        };
        cur.push(seg);
        match std::fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if is_symlink_or_reparse(&meta) {
                    return Err(CoreError::PermissionDenied(format!(
                        "拒绝通过符号链接/联接点读写或删除目录外文件 / Symlink or reparse point rejected: {}",
                        safe_rel.display()
                    )));
                }
                deepest_existing = Some(cur.clone());
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // Remaining segments do not exist yet; containment of existing prefix checked below.
                break;
            }
            Err(e) => return Err(CoreError::Io(e)),
        }
    }
    // Append any remaining segments after the first missing segment
    let full = root.join(safe_rel);
    if let Some(existing) = deepest_existing {
        if let Ok(canon) = std::fs::canonicalize(&existing) {
            if !canon.starts_with(canon_root) {
                return Err(CoreError::PermissionDenied(format!(
                    "路径越界逃逸根目录 / Path escapes root directory: {}",
                    safe_rel.display()
                )));
            }
        }
    }
    Ok(full)
}

/// Guards against catastrophic deletion of filesystem roots (`/`, `C:\`) or the user's `$HOME`.
fn is_dangerous_delete_target(target: &Path) -> bool {
    static CANON_HOME: OnceLock<Option<PathBuf>> = OnceLock::new();
    let canon = std::fs::canonicalize(target).unwrap_or_else(|_| target.to_path_buf());
    if canon.parent().is_none() {
        return true;
    }
    let home = CANON_HOME.get_or_init(|| {
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .map(|h| std::fs::canonicalize(&h).unwrap_or(h))
    });
    if let Some(canon_home) = home {
        if &canon == canon_home {
            return true;
        }
    }
    false
}

/// Batch-deletes file targets safely, grouping Recycle Bin deletions via `trash::delete_all`
/// (up to 512 paths per OS batch call) to avoid O(N) COM/Finder latency spikes.
pub(crate) fn batch_delete_files_with_mode(
    targets: &[(String, PathBuf)],
    permanent: bool,
) -> (usize, usize, Vec<String>) {
    let mut deleted = 0usize;
    let mut skipped = 0usize;
    let mut errors = Vec::new();
    let mut trash_batch: Vec<(&str, &Path)> = Vec::new();

    for (rel, target) in targets {
        let Ok(meta) = std::fs::symlink_metadata(target) else {
            continue;
        };
        if is_dangerous_delete_target(target) {
            errors.push(format!(
                "删除 {rel}: 拒绝删除系统根目录或用户主目录 / Refusing to delete root or home directory"
            ));
            continue;
        }
        // Guard against deleting a directory when the plan item expected a file
        if meta.is_dir() && !is_symlink_or_reparse(&meta) {
            match delete_empty_dir_with_mode(target, permanent) {
                Ok(true) => deleted += 1,
                Ok(false) => skipped += 1,
                Err(e) => errors.push(format!("删除 {rel}: {e}")),
            }
            continue;
        }
        if permanent {
            match delete_path_with_mode(target, true) {
                Ok(()) => deleted += 1,
                Err(e) => errors.push(format!("删除 {rel}: {e}")),
            }
        } else {
            trash_batch.push((rel.as_str(), target.as_path()));
        }
    }

    for chunk in trash_batch.chunks(512) {
        let paths: Vec<&Path> = chunk.iter().map(|(_, p)| *p).collect();
        match trash::delete_all(&paths) {
            Ok(()) => deleted += chunk.len(),
            Err(_) => {
                // Fall back per-file on batch failure so valid items still succeed with exact errors.
                for (rel, path) in chunk {
                    match delete_path_with_mode(path, false) {
                        Ok(()) => deleted += 1,
                        Err(e) => errors.push(format!("删除 {rel}: {e}")),
                    }
                }
            }
        }
    }

    (deleted, skipped, errors)
}

fn copy_dir_recursive(src: &Path, dst: &Path, visited: &mut HashSet<PathBuf>) -> CoreResult<u64> {
    std::fs::create_dir_all(dst)?;
    let mut total = 0u64;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let child_src = entry.path();
        let child_dst = dst.join(entry.file_name());
        let sym_meta = std::fs::symlink_metadata(&child_src)?;
        if is_symlink_or_reparse(&sym_meta) {
            // Never dereference symlinks/junctions during directory copy (prevents external read & DAG bombs).
            continue;
        }
        if sym_meta.is_dir() {
            if let Ok(canon) = std::fs::canonicalize(&child_src) {
                if !visited.insert(canon) {
                    continue;
                }
            }
            total += copy_dir_recursive(&child_src, &child_dst, visited)?;
        } else if sym_meta.is_file() {
            total += copy_single_file_opts(&child_src, &child_dst, false, 64 * 1024, None)?;
        }
    }
    Ok(total)
}

static COPY_TMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn copy_single_file_opts(
    src: &Path,
    dst: &Path,
    sync_durably: bool,
    chunk_size: usize,
    on_chunk: Option<&(dyn Fn(usize) + Sync)>,
) -> CoreResult<u64> {
    let parent = match dst.parent() {
        Some(p) if !p.as_os_str().is_empty() => {
            std::fs::create_dir_all(p)?;
            p
        }
        _ => Path::new("."),
    };
    let mut dst_was_readonly = false;
    if let Ok(dst_meta) = std::fs::symlink_metadata(dst) {
        if is_symlink_or_reparse(&dst_meta) {
            return Err(CoreError::PermissionDenied(format!(
                "拒绝通过目标符号链接覆盖外部文件 / Refusing to overwrite through destination symlink: {}",
                clean_display_path(dst)
            )));
        }
        dst_was_readonly = dst_meta.permissions().readonly();
    }

    let mut src_file = File::open(src)?;
    let meta = src_file.metadata()?;
    let mtime_opt = meta.modified().ok();

    let pid = std::process::id();
    let mut tmp_path = PathBuf::new();
    let mut tmp_file = None;
    for _ in 0..32 {
        let seq = COPY_TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let candidate = parent.join(format!(".cleardiff-copy-{pid}-{seq}.tmp"));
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
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    let mut out_file = tmp_file.ok_or_else(|| {
        CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "failed to allocate unique temporary file for copy",
        ))
    })?;

    let copy_res: std::io::Result<u64> = (|| {
        let bytes = if let Some(cb) = on_chunk {
            let mut buf = vec![0u8; chunk_size.max(1024)];
            let mut total = 0u64;
            loop {
                let n = match src_file.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                };
                out_file.write_all(&buf[..n])?;
                total = total.saturating_add(n as u64);
                cb(n);
            }
            total
        } else {
            std::io::copy(&mut src_file, &mut out_file)?
        };
        if sync_durably {
            out_file.sync_all()?;
        }
        if let Some(mtime) = mtime_opt {
            let _ = out_file.set_modified(mtime);
        }
        Ok(bytes)
    })();
    drop(out_file);
    drop(src_file);

    let bytes = match copy_res {
        Ok(n) => n,
        Err(err) => {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(err.into());
        }
    };

    #[cfg(unix)]
    {
        let _ = std::fs::set_permissions(&tmp_path, meta.permissions());
    }

    if dst_was_readonly {
        let _ = set_readonly(dst, false);
    }

    if let Err(err) = std::fs::rename(&tmp_path, dst) {
        let _ = std::fs::remove_file(&tmp_path);
        if dst_was_readonly {
            let _ = set_readonly(dst, true);
        }
        return Err(err.into());
    }

    #[cfg(not(unix))]
    if meta.permissions().readonly() {
        let _ = set_readonly(dst, true);
    }

    Ok(bytes)
}

fn clear_readonly_recursive(target: &Path) {
    let Ok(meta) = std::fs::symlink_metadata(target) else {
        return;
    };
    if is_symlink_or_reparse(&meta) {
        return;
    }
    if meta.is_dir() {
        let _ = set_readonly(target, false);
        if let Ok(entries) = std::fs::read_dir(target) {
            for entry in entries.flatten() {
                clear_readonly_recursive(&entry.path());
            }
        }
    } else if meta.permissions().readonly() {
        let _ = set_readonly(target, false);
    }
}

fn remove_permanent(target: &Path, meta: &std::fs::Metadata) -> CoreResult<()> {
    if is_symlink_or_reparse(meta) {
        if std::fs::remove_file(target).is_err() {
            // On Windows, directory symlinks & NTFS junctions are removed with remove_dir
            std::fs::remove_dir(target)?;
        }
        return Ok(());
    }
    if meta.is_dir() {
        if let Err(err) = std::fs::remove_dir_all(target) {
            if err.kind() == std::io::ErrorKind::PermissionDenied {
                clear_readonly_recursive(target);
                std::fs::remove_dir_all(target)?;
            } else {
                return Err(err.into());
            }
        }
    } else if let Err(err) = std::fs::remove_file(target) {
        if err.kind() == std::io::ErrorKind::PermissionDenied {
            let _ = set_readonly(target, false);
            std::fs::remove_file(target)?;
        } else {
            return Err(err.into());
        }
    }
    Ok(())
}

/// Deletes a file, symlink, or directory.
///
/// When `permanent` is `false` (the default safe mode), moves the target to the OS Recycle Bin / Trash
/// via the `trash` crate. When `permanent` is `true`, permanently removes it from disk.
pub fn delete_path_with_mode(target: &Path, permanent: bool) -> CoreResult<()> {
    validate_path(target)?;
    reject_archive_virtual(target, "删除")?;
    if is_dangerous_delete_target(target) {
        return Err(CoreError::PermissionDenied(format!(
            "拒绝删除系统根目录或用户主目录 / Refusing to delete filesystem root or home directory: {}",
            clean_display_path(target)
        )));
    }

    let meta = match std::fs::symlink_metadata(target) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };

    if permanent {
        return remove_permanent(target, &meta);
    }

    match trash::delete(target) {
        Ok(()) => Ok(()),
        Err(e) => {
            // Broken symlinks are sometimes rejected by OS trash APIs; remove the dangling link directly.
            if meta.file_type().is_symlink() && !target.exists() {
                return remove_permanent(target, &meta);
            }
            Err(CoreError::Internal(format!(
                "移入回收站失败 / Failed to move to Trash ({}): {e}",
                clean_display_path(target)
            )))
        }
    }
}

/// Safely deletes a file or directory by moving it to the OS Recycle Bin / Trash.
/// Use [`delete_path_with_mode`] with `permanent = true` to delete permanently.
pub fn delete_path(target: &Path) -> CoreResult<()> {
    delete_path_with_mode(target, false)
}

/// Removes `target` ONLY if it is an existing **empty** directory, never wiping filtered-out
/// or unchecked children. Returns `Ok(true)` if removed, `Ok(false)` if absent or non-empty.
pub(crate) fn delete_empty_dir_with_mode(target: &Path, permanent: bool) -> CoreResult<bool> {
    validate_path(target)?;
    reject_archive_virtual(target, "删除目录")?;
    let meta = match std::fs::symlink_metadata(target) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Ok(false);
    }
    let mut rd = std::fs::read_dir(target)?;
    if rd.next().is_some() {
        return Ok(false);
    }
    drop(rd);
    if permanent {
        if let Err(err) = std::fs::remove_dir(target) {
            if err.kind() == std::io::ErrorKind::PermissionDenied {
                let _ = set_readonly(target, false);
                std::fs::remove_dir(target)?;
            } else {
                return Err(err.into());
            }
        }
    } else {
        delete_path_with_mode(target, false)?;
    }
    Ok(true)
}

/// Updates the modification timestamp of a file ("Touch" action).
pub fn touch_path(target: &Path, timestamp_ms: Option<i64>) -> CoreResult<()> {
    validate_path(target)?;
    reject_archive_virtual(target, "修改时间戳")?;
    if !target.exists() {
        return Err(CoreError::NotFound(target.display().to_string()));
    }
    let sys_time = match timestamp_ms {
        Some(ms) if ms >= 0 => UNIX_EPOCH + Duration::from_millis(ms as u64),
        Some(ms) => UNIX_EPOCH
            .checked_sub(Duration::from_millis(ms.unsigned_abs()))
            .unwrap_or(UNIX_EPOCH),
        None => SystemTime::now(),
    };
    let was_readonly = std::fs::metadata(target)
        .map(|m| m.permissions().readonly())
        .unwrap_or(false);
    if was_readonly {
        let _ = set_readonly(target, false);
    }
    let res = set_modified_time(target, sys_time);
    if was_readonly {
        let _ = set_readonly(target, true);
    }
    res?;
    Ok(())
}

fn validate_single_name(raw_name: &str, label: &str) -> CoreResult<String> {
    let name = raw_name.trim();
    if name.is_empty() {
        return Err(CoreError::InvalidInput(format!("{label}不能为空")));
    }
    if name == "." || name == ".." {
        return Err(CoreError::PermissionDenied(format!(
            "非法的{label}（不允许 '.' 或 '..'）: {name}"
        )));
    }
    if name.contains('/') || name.contains('\\') || name.contains('\0') {
        return Err(CoreError::PermissionDenied(format!(
            "{label}不能包含路径分隔符或空字符: {name}"
        )));
    }
    let mut comps = Path::new(name).components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(_)), None) => Ok(name.to_string()),
        _ => Err(CoreError::PermissionDenied(format!(
            "非法的{label}: {name}"
        ))),
    }
}

/// Renames a file or directory to a sibling `new_name` in the same parent directory.
pub fn rename_path(src: &Path, new_name: &str) -> CoreResult<String> {
    validate_path(src)?;
    reject_archive_virtual(src, "重命名")?;
    let clean_name = validate_single_name(new_name, "新名称")?;
    if !src.exists() {
        return Err(CoreError::NotFound(src.display().to_string()));
    }
    let parent = src
        .parent()
        .ok_or_else(|| CoreError::InvalidInput(format!("无法确定父目录: {}", src.display())))?;
    let dst = parent.join(&clean_name);
    validate_path(&dst)?;
    if src == dst {
        return Ok(clean_display_path(&dst));
    }
    if dst.exists() && !same_canonical_path(src, &dst) {
        return Err(CoreError::InvalidInput(format!(
            "目标路径已存在: {}",
            clean_display_path(&dst)
        )));
    }
    std::fs::rename(src, &dst)?;
    Ok(clean_display_path(&dst))
}

fn is_cross_device_error(err: &std::io::Error) -> bool {
    if err.kind() == std::io::ErrorKind::CrossesDevices {
        return true;
    }
    #[cfg(windows)]
    {
        // ERROR_NOT_SAME_DEVICE = 17
        err.raw_os_error() == Some(17)
    }
    #[cfg(unix)]
    {
        // EXDEV = 18
        err.raw_os_error() == Some(18)
    }
    #[cfg(not(any(windows, unix)))]
    {
        false
    }
}

fn count_regular_tree(root: &Path) -> CoreResult<(usize, u64, bool)> {
    let mut files = 0usize;
    let mut bytes = 0u64;
    let mut has_symlink = false;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            let meta = std::fs::symlink_metadata(&path)?;
            if is_symlink_or_reparse(&meta) {
                has_symlink = true;
                continue;
            }
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                files = files.saturating_add(1);
                bytes = bytes.saturating_add(meta.len());
            }
        }
    }
    Ok((files, bytes, has_symlink))
}

fn move_path_via_copy_remove(
    src: &Path,
    dst: &Path,
    src_meta: &std::fs::Metadata,
) -> CoreResult<()> {
    if is_symlink_or_reparse(src_meta) {
        return Err(CoreError::PermissionDenied(format!(
            "不支持跨卷移动符号链接 / Cross-volume symlink move is not supported: {}",
            clean_display_path(src)
        )));
    }

    if src_meta.is_file() {
        let expected_size = src_meta.len();
        let copied = copy_path(src, dst)?;
        let dst_meta = std::fs::symlink_metadata(dst)?;
        if !dst_meta.is_file() || dst_meta.len() != expected_size || copied != expected_size {
            let _ = std::fs::remove_file(dst);
            return Err(CoreError::Io(std::io::Error::other(format!(
                "跨卷移动校验失败（期望 {expected_size} 字节，目标 {} 字节），已保留源文件 / Cross-volume move verification failed; source preserved",
                dst_meta.len()
            ))));
        }
        remove_permanent(src, src_meta)?;
        return Ok(());
    }

    if src_meta.is_dir() {
        if dst.exists() {
            return Err(CoreError::InvalidInput(format!(
                "跨卷移动目录时目标目录已存在 / Destination directory already exists for cross-volume move: {}",
                clean_display_path(dst)
            )));
        }
        let (src_files, src_bytes, has_symlink) = count_regular_tree(src)?;
        if has_symlink {
            return Err(CoreError::PermissionDenied(format!(
                "源目录包含符号链接，拒绝跨卷复制后删除以免丢失链接 / Source directory contains symlinks; refusing cross-volume move: {}",
                clean_display_path(src)
            )));
        }
        copy_path(src, dst)?;
        let (dst_files, dst_bytes, _) = count_regular_tree(dst)?;
        if dst_files != src_files || dst_bytes != src_bytes {
            return Err(CoreError::Io(std::io::Error::other(format!(
                "跨卷移动目录校验失败（源 {src_files} 文件/{src_bytes} 字节 vs 目标 {dst_files} 文件/{dst_bytes} 字节），已保留源目录 / Cross-volume directory move verification failed; source preserved"
            ))));
        }
        remove_permanent(src, src_meta)?;
        return Ok(());
    }

    Err(CoreError::InvalidInput(format!(
        "不支持移动该文件类型 / Unsupported file type for move: {}",
        clean_display_path(src)
    )))
}

/// Moves a file or directory across directories or filesystem volumes.
///
/// Attempts an atomic `std::fs::rename` first and falls back to a verified copy-then-remove
/// sequence when moving across volumes/mount points, while guarding against filesystem roots,
/// `$HOME`, traversal paths (`..`), symlink overwrites, and moving a folder into itself.
pub fn move_path(src: &Path, dst: &Path) -> CoreResult<()> {
    validate_path(src)?;
    validate_path(dst)?;
    reject_archive_virtual(src, "移动")?;
    reject_archive_virtual(dst, "移动")?;

    if is_dangerous_delete_target(src) {
        return Err(CoreError::PermissionDenied(format!(
            "拒绝移动系统根目录或用户主目录 / Refusing to move filesystem root or home directory: {}",
            clean_display_path(src)
        )));
    }
    if is_dangerous_delete_target(dst) {
        return Err(CoreError::PermissionDenied(format!(
            "拒绝移动到系统根目录或用户主目录 / Refusing to move onto filesystem root or home directory: {}",
            clean_display_path(dst)
        )));
    }

    let src_meta = std::fs::symlink_metadata(src).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            CoreError::NotFound(clean_display_path(src))
        } else {
            CoreError::Io(e)
        }
    })?;

    let existing_dst_meta = match std::fs::symlink_metadata(dst) {
        Ok(m) => Some(m),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(CoreError::Io(e)),
    };

    if existing_dst_meta.is_some() && same_canonical_path(src, dst) {
        // Allow case-only rename within the same parent directory on case-insensitive filesystems.
        if src.parent() == dst.parent() && src.file_name() != dst.file_name() {
            std::fs::rename(src, dst)?;
        }
        return Ok(());
    }

    if src_meta.is_dir() && is_same_or_descendant(src, dst) {
        return Err(CoreError::InvalidInput(format!(
            "无法将文件夹移动到其自身或子目录中 / Cannot move directory into itself or a descendant: {} -> {}",
            clean_display_path(src),
            clean_display_path(dst)
        )));
    }

    let mut dst_was_readonly = false;
    if let Some(ref dst_meta) = existing_dst_meta {
        if is_symlink_or_reparse(dst_meta) {
            return Err(CoreError::PermissionDenied(format!(
                "拒绝通过目标符号链接覆盖外部文件 / Refusing to move over destination symlink: {}",
                clean_display_path(dst)
            )));
        }
        if src_meta.is_dir() != dst_meta.is_dir() {
            return Err(CoreError::InvalidInput(format!(
                "源和目标类型不一致（文件 vs 文件夹）/ Source and destination type mismatch: {} -> {}",
                clean_display_path(src),
                clean_display_path(dst)
            )));
        }
        if dst_meta.is_dir() {
            let mut rd = std::fs::read_dir(dst)?;
            if rd.next().is_some() {
                return Err(CoreError::InvalidInput(format!(
                    "目标文件夹已存在且非空 / Destination directory already exists and is not empty: {}",
                    clean_display_path(dst)
                )));
            }
        } else if dst_meta.permissions().readonly() {
            dst_was_readonly = true;
            let _ = set_readonly(dst, false);
        }
    }

    if let Some(parent) = dst.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }

    match std::fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(err) if is_cross_device_error(&err) => {
            if let Err(fb_err) = move_path_via_copy_remove(src, dst, &src_meta) {
                if dst_was_readonly {
                    let _ = set_readonly(dst, true);
                }
                Err(fb_err)
            } else {
                Ok(())
            }
        }
        Err(err) => {
            if dst_was_readonly {
                let _ = set_readonly(dst, true);
            }
            Err(CoreError::Io(err))
        }
    }
}

/// Creates a new child directory named `dir_name` inside `parent`.
pub fn create_dir_path(parent: &Path, dir_name: &str) -> CoreResult<String> {
    validate_path(parent)?;
    reject_archive_virtual(parent, "创建目录")?;
    let clean_name = validate_single_name(dir_name, "文件夹名称")?;
    if !parent.exists() {
        return Err(CoreError::NotFound(parent.display().to_string()));
    }
    if !parent.is_dir() {
        return Err(CoreError::InvalidInput(format!(
            "父路径不是文件夹: {}",
            parent.display()
        )));
    }
    let dst = parent.join(&clean_name);
    validate_path(&dst)?;
    if dst.exists() {
        return Err(CoreError::InvalidInput(format!(
            "目标路径已存在: {}",
            clean_display_path(&dst)
        )));
    }
    std::fs::create_dir(&dst)?;
    Ok(clean_display_path(&dst))
}

/// Report returned by [`copy_folder_structure_only`].
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CopyStructureReport {
    pub created_dirs: usize,
    pub existing_dirs: usize,
    pub skipped_symlinks: usize,
}

/// Recreates the directory skeleton of `src_root` inside `dst_root` without copying any files.
///
/// Safety guarantees:
/// - Rejects path traversal (`..`, NUL bytes) and archive virtual paths on both roots.
/// - Refuses copying a folder's structure into itself or any of its descendants.
/// - Never follows symbolic links or NTFS junctions in `src_root` (counts them in `skipped_symlinks`).
/// - Strictly confines every created directory inside canonical `dst_root` and rejects destination symlinks.
pub fn copy_folder_structure_only(
    src_root: &str,
    dst_root: &str,
    max_depth: Option<usize>,
) -> CoreResult<CopyStructureReport> {
    let src = cleardiff_core::resolve_user_path(src_root)?;
    let dst = cleardiff_core::resolve_user_path(dst_root)?;
    reject_archive_virtual(&src, "复制目录结构")?;
    reject_archive_virtual(&dst, "复制目录结构")?;

    let src_meta = std::fs::symlink_metadata(&src).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            CoreError::NotFound(clean_display_path(&src))
        } else {
            CoreError::Io(e)
        }
    })?;
    if is_symlink_or_reparse(&src_meta) {
        return Err(CoreError::PermissionDenied(format!(
            "拒绝跟随源根目录符号链接 / Refusing to follow symlink source root: {}",
            clean_display_path(&src)
        )));
    }
    if !src_meta.is_dir() {
        return Err(CoreError::InvalidInput(format!(
            "源路径不是文件夹 / Source path is not a directory: {}",
            clean_display_path(&src)
        )));
    }
    if is_same_or_descendant(&src, &dst) {
        return Err(CoreError::InvalidInput(format!(
            "无法将目录结构复制到其自身或子目录中 / Cannot copy folder structure into itself or a descendant: {} -> {}",
            clean_display_path(&src),
            clean_display_path(&dst)
        )));
    }

    match std::fs::symlink_metadata(&dst) {
        Ok(dst_meta) => {
            if is_symlink_or_reparse(&dst_meta) {
                return Err(CoreError::PermissionDenied(format!(
                    "拒绝通过目标符号链接创建目录结构 / Refusing to write through destination symlink: {}",
                    clean_display_path(&dst)
                )));
            }
            if !dst_meta.is_dir() {
                return Err(CoreError::InvalidInput(format!(
                    "目标路径已存在且不是文件夹 / Destination exists and is not a directory: {}",
                    clean_display_path(&dst)
                )));
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir_all(&dst)?;
        }
        Err(e) => return Err(CoreError::Io(e)),
    }

    let canon_dst = std::fs::canonicalize(&dst).unwrap_or_else(|_| dst.clone());
    let effective_max_depth = max_depth.unwrap_or(512).min(512);
    let mut report = CopyStructureReport::default();
    let mut stack: Vec<(PathBuf, PathBuf, usize)> = vec![(src, PathBuf::new(), 0)];

    while let Some((cur_src, cur_rel, depth)) = stack.pop() {
        if depth >= effective_max_depth {
            continue;
        }
        for entry_res in std::fs::read_dir(&cur_src)? {
            let entry = entry_res?;
            let child_src = entry.path();
            let sym_meta = std::fs::symlink_metadata(&child_src)?;
            if is_symlink_or_reparse(&sym_meta) {
                report.skipped_symlinks += 1;
                continue;
            }
            if !sym_meta.is_dir() {
                continue;
            }
            let child_rel = if cur_rel.as_os_str().is_empty() {
                PathBuf::from(entry.file_name())
            } else {
                cur_rel.join(entry.file_name())
            };
            let rel_str = child_rel.to_string_lossy().replace('\\', "/");
            let safe_rel = validate_rel_path(&rel_str)?;
            let target_dir = resolve_confined_child_with_canon(&dst, &canon_dst, &safe_rel)?;

            match std::fs::symlink_metadata(&target_dir) {
                Ok(dst_meta) => {
                    if is_symlink_or_reparse(&dst_meta) {
                        return Err(CoreError::PermissionDenied(format!(
                            "拒绝通过目标符号链接写入目录 / Destination symlink rejected: {}",
                            clean_display_path(&target_dir)
                        )));
                    }
                    if !dst_meta.is_dir() {
                        return Err(CoreError::InvalidInput(format!(
                            "目标路径已存在同名文件 / Destination already exists as a file: {}",
                            clean_display_path(&target_dir)
                        )));
                    }
                    report.existing_dirs += 1;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    std::fs::create_dir(&target_dir)?;
                    report.created_dirs += 1;
                }
                Err(e) => return Err(CoreError::Io(e)),
            }

            stack.push((child_src, child_rel, depth + 1));
        }
    }

    Ok(report)
}

/// Report returned by [`copy_entries_to_folder`].
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CopyToFolderReport {
    pub target_root: String,
    pub copied_files: usize,
    pub bytes_copied: u64,
    pub errors: Vec<String>,
}

/// Copies a selected list of relative paths from `source_root` into an arbitrary `target_root`,
/// preserving their relative folder structure while enforcing strict path confinement.
pub fn copy_entries_to_folder(
    source_root: &Path,
    target_root: &Path,
    rel_paths: &[String],
) -> CoreResult<CopyToFolderReport> {
    validate_path(source_root)?;
    validate_path(target_root)?;
    reject_archive_virtual(target_root, "复制到目标目录")?;
    if !source_root.exists() {
        return Err(CoreError::NotFound(source_root.display().to_string()));
    }
    std::fs::create_dir_all(target_root)?;
    if is_same_or_descendant(source_root, target_root) {
        return Err(CoreError::InvalidInput(
            "目标文件夹不能位于源文件夹内部 / Target folder cannot be inside source folder"
                .into(),
        ));
    }

    let mut report = CopyToFolderReport {
        target_root: clean_display_path(target_root),
        ..Default::default()
    };

    let src_is_archive = cleardiff_core::is_archive_path(source_root);
    let canon_src = std::fs::canonicalize(source_root).unwrap_or_else(|_| source_root.to_path_buf());
    let canon_dst = std::fs::canonicalize(target_root).unwrap_or_else(|_| target_root.to_path_buf());
    let src_display = clean_display_path(source_root);

    let mut tasks: Vec<(&str, PathBuf, PathBuf)> = Vec::with_capacity(rel_paths.len());
    for rel in rel_paths {
        let safe_rel = match validate_rel_path(rel) {
            Ok(p) => p,
            Err(e) => {
                report.errors.push(format!("{rel}: {e}"));
                continue;
            }
        };
        let dst = match resolve_confined_child_with_canon(target_root, &canon_dst, &safe_rel) {
            Ok(p) => p,
            Err(e) => {
                report.errors.push(format!("{rel}: {e}"));
                continue;
            }
        };
        if src_is_archive {
            let vpath = PathBuf::from(format!("{src_display}!/{}", rel.replace('\\', "/")));
            tasks.push((rel.as_str(), vpath, dst));
        } else {
            match resolve_confined_child_with_canon(source_root, &canon_src, &safe_rel) {
                Ok(src) => tasks.push((rel.as_str(), src, dst)),
                Err(e) => report.errors.push(format!("{rel}: {e}")),
            }
        }
    }

    let results: Vec<(&str, CoreResult<u64>)> = if !src_is_archive && tasks.len() >= 8 {
        tasks
            .par_iter()
            .map(|(rel, src, dst)| (*rel, copy_path_bulk(src, dst)))
            .collect()
    } else {
        tasks
            .iter()
            .map(|(rel, src, dst)| (*rel, copy_path_bulk(src, dst)))
            .collect()
    };

    for (rel, copy_res) in results {
        match copy_res {
            Ok(bytes) => {
                report.copied_files += 1;
                report.bytes_copied = report.bytes_copied.saturating_add(bytes);
            }
            Err(e) => report.errors.push(format!("{rel}: {e}")),
        }
    }
    Ok(report)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BatchRenameCase {
    #[default]
    Keep,
    Lower,
    Upper,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BatchRenameOptions {
    pub find: String,
    pub replace: String,
    pub use_regex: bool,
    pub case_sensitive: bool,
    pub prefix: String,
    pub suffix: String,
    pub case_mode: BatchRenameCase,
    pub start_index: usize,
    pub dry_run: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchRenameItem {
    pub rel_path: String,
    pub old_name: String,
    pub new_name: String,
    pub changed: bool,
    pub conflict: Option<String>,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchRenameReport {
    pub items: Vec<BatchRenameItem>,
    pub renamed_count: usize,
    pub conflict_count: usize,
    pub dry_run: bool,
    pub errors: Vec<String>,
}

fn expand_seq_tokens(template: &str, index: usize) -> String {
    let mut out = template.replace("{n:04}", &format!("{index:04}"));
    out = out.replace("{n:03}", &format!("{index:03}"));
    out = out.replace("{n:02}", &format!("{index:02}"));
    out = out.replace("{n}", &index.to_string());
    out
}

fn compute_batch_new_name(
    old_name: &str,
    opts: &BatchRenameOptions,
    compiled_re: Option<&regex::Regex>,
    seq_index: usize,
) -> String {
    let (stem, ext) = match old_name.rfind('.') {
        Some(dot) if dot > 0 => (&old_name[..dot], &old_name[dot..]),
        _ => (old_name, ""),
    };
    let repl_expanded = expand_seq_tokens(&opts.replace, seq_index);
    let mut base = if !opts.find.is_empty() {
        if let Some(re) = compiled_re {
            re.replace_all(stem, repl_expanded.as_str()).into_owned()
        } else if opts.case_sensitive {
            stem.replace(&opts.find, &repl_expanded)
        } else {
            let escaped = regex::escape(&opts.find);
            regex::RegexBuilder::new(&escaped)
                .case_insensitive(true)
                .build()
                .map(|r| r.replace_all(stem, repl_expanded.as_str()).into_owned())
                .unwrap_or_else(|_| stem.to_string())
        }
    } else {
        stem.to_string()
    };

    let pref = expand_seq_tokens(&opts.prefix, seq_index);
    let suff = expand_seq_tokens(&opts.suffix, seq_index);
    base = format!("{pref}{base}{suff}");

    let mut full = format!("{base}{ext}");
    full = match opts.case_mode {
        BatchRenameCase::Keep => full,
        BatchRenameCase::Lower => full.to_lowercase(),
        BatchRenameCase::Upper => full.to_uppercase(),
    };
    full
}

/// Previews or atomically executes a batch rename of selected sibling/nested entries under `root`.
/// Uses two-phase temporary staging when executing so swap renames (`a->b`, `b->a`) and case-only
/// renames on Windows/macOS succeed without collision.
pub fn batch_rename_entries(
    root: &Path,
    rel_paths: &[String],
    opts: &BatchRenameOptions,
) -> CoreResult<BatchRenameReport> {
    validate_path(root)?;
    reject_archive_virtual(root, "批量重命名")?;
    if !root.is_dir() {
        return Err(CoreError::InvalidInput(format!(
            "根目录不存在或不是文件夹: {}",
            root.display()
        )));
    }
    let compiled_re = if !opts.find.is_empty() && (opts.use_regex || !opts.case_sensitive) {
        let pat = if opts.use_regex {
            opts.find.clone()
        } else {
            regex::escape(&opts.find)
        };
        Some(
            regex::RegexBuilder::new(&pat)
                .case_insensitive(!opts.case_sensitive)
                .size_limit(2 * 1024 * 1024)
                .build()
                .map_err(|e| CoreError::InvalidInput(format!("无效的正则表达式 / Invalid regex: {e}")))?,
        )
    } else {
        None
    };

    let canon_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let start_idx = opts.start_index.max(1);
    let mut items: Vec<BatchRenameItem> = Vec::with_capacity(rel_paths.len());
    let mut planned_sources: HashSet<PathBuf> = HashSet::new();
    let mut planned_targets: HashSet<String> = HashSet::new();
    let mut resolved_pairs: Vec<(usize, PathBuf, PathBuf)> = Vec::new();

    for (idx, rel) in rel_paths.iter().enumerate() {
        let safe_rel = validate_rel_path(rel)?;
        let src = resolve_confined_child_with_canon(root, &canon_root, &safe_rel)?;
        let old_name = src
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        let new_name = compute_batch_new_name(&old_name, opts, compiled_re.as_ref(), start_idx + idx);
        let changed = new_name != old_name;
        let mut conflict = None;
        if !src.exists() {
            conflict = Some("Source path does not exist".into());
        } else if changed {
            if let Err(e) = validate_single_name(&new_name, "新名称") {
                conflict = Some(e.to_string());
            } else if let Some(parent) = src.parent() {
                let dst = parent.join(&new_name);
                let key = dst.to_string_lossy().to_lowercase();
                if !planned_targets.insert(key) {
                    conflict = Some(format!("Duplicate target name: {new_name}"));
                } else {
                    planned_sources.insert(src.clone());
                    resolved_pairs.push((idx, src, dst));
                }
            }
        }
        items.push(BatchRenameItem {
            rel_path: rel.clone(),
            old_name,
            new_name,
            changed,
            conflict,
        });
    }

    // Check against pre-existing files on disk that are NOT part of this batch rename source set.
    let mut executable_pairs: Vec<(usize, PathBuf, PathBuf)> = Vec::new();
    for (idx, src, dst) in resolved_pairs {
        if dst.exists() && !same_canonical_path(&src, &dst) && !planned_sources.contains(&dst) {
            items[idx].conflict = Some(format!(
                "Target already exists: {}",
                items[idx].new_name
            ));
        } else {
            executable_pairs.push((idx, src, dst));
        }
    }

    let conflict_count = items.iter().filter(|i| i.conflict.is_some()).count();
    let mut report = BatchRenameReport {
        items,
        renamed_count: 0,
        conflict_count,
        dry_run: opts.dry_run,
        errors: Vec::new(),
    };

    if opts.dry_run || conflict_count > 0 || executable_pairs.is_empty() {
        return Ok(report);
    }

    // Phase 1: move all sources to unique sibling temp paths so swap/case-only renames never collide
    // and never clobber an existing file of the same temp name.
    let pid = std::process::id();
    let nonce = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut staged: Vec<(usize, PathBuf, PathBuf, PathBuf)> = Vec::with_capacity(executable_pairs.len());
    for (seq, (idx, src, dst)) in executable_pairs.into_iter().enumerate() {
        let parent = src.parent().unwrap_or(root);
        let mut attempt = 0u32;
        let tmp = loop {
            let cand = parent.join(format!(".cleardiff-rename-{pid}-{nonce:x}-{seq}-{attempt}.tmp"));
            if std::fs::symlink_metadata(&cand).is_err() {
                break cand;
            }
            attempt = attempt.saturating_add(1);
            if attempt > 64 {
                break cand;
            }
        };
        match std::fs::rename(&src, &tmp) {
            Ok(()) => staged.push((idx, src, tmp, dst)),
            Err(e) => {
                // Rollback already-staged files cleanly
                for (_, orig, st, _) in staged.drain(..).rev() {
                    let _ = std::fs::rename(&st, &orig);
                }
                report.errors.push(format!("{}: {e}", report.items[idx].old_name));
                return Ok(report);
            }
        }
    }

    // Phase 2: move staged paths to final destinations.
    for (idx, orig, tmp, dst) in staged {
        match std::fs::rename(&tmp, &dst) {
            Ok(()) => report.renamed_count += 1,
            Err(e) => {
                let _ = std::fs::rename(&tmp, &orig);
                report.errors.push(format!("{} -> {}: {e}", report.items[idx].old_name, report.items[idx].new_name));
            }
        }
    }

    Ok(report)
}

/// Helper used by `compare.rs` and `merge.rs` to open a regular file for reading.
#[allow(dead_code)]
pub(crate) fn open_regular(path: &Path) -> CoreResult<File> {
    Ok(File::open(path)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_rel_path_blocks_escapes() {
        assert!(validate_rel_path("sub/report..v2.txt").is_ok());
        for bad in [
            "",
            "   ",
            ".",
            "..",
            "../evil",
            "a/../../b",
            "/etc/passwd",
            "\\Windows\\System32",
            "C:\\victim\\a.txt",
            "D:relative.txt",
            "bad\0file",
        ] {
            assert!(
                validate_rel_path(bad).is_err(),
                "expected error for {bad:?}"
            );
        }
    }

    #[test]
    fn copy_path_rejects_self_descendant_and_preserves_readonly_mtime() {
        let tmp = std::env::temp_dir().join(format!("cleardiff_ops_copy_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let dir_a = tmp.join("dir_a");
        std::fs::create_dir_all(&dir_a).unwrap();

        // Reject copying a directory into itself or its descendant
        assert!(copy_path(&dir_a, &dir_a.join("nested")).is_err());
        assert!(copy_path(&dir_a, &dir_a).is_err());

        // Read-only file copy preserves mtime without failing
        let ro_src = dir_a.join("ro.txt");
        std::fs::write(&ro_src, b"readonly payload").unwrap();
        let target_time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        set_modified_time(&ro_src, target_time).unwrap();
        set_readonly(&ro_src, true).unwrap();

        let ro_dst = tmp.join("ro_copy.txt");
        let copied = copy_path(&ro_src, &ro_dst).unwrap();
        assert_eq!(copied, 16);
        let dst_meta = std::fs::metadata(&ro_dst).unwrap();
        assert!(dst_meta.permissions().readonly());
        let dst_secs = dst_meta
            .modified()
            .unwrap()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert_eq!(dst_secs, 1_700_000_000);

        // Permanent delete removes read-only file cleanly
        delete_path_with_mode(&ro_src, true).unwrap();
        assert!(!ro_src.exists());
        delete_path_with_mode(&ro_dst, true).unwrap();
        assert!(!ro_dst.exists());

        // Reject archive virtual paths for delete & copy dst
        assert!(delete_path_with_mode(Path::new("C:/pkg.zip!/a.txt"), true).is_err());
        assert!(copy_path(&dir_a, Path::new("C:/pkg.zip!/a.txt")).is_err());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn delete_empty_dir_never_wipes_non_empty_folder() {
        let tmp =
            std::env::temp_dir().join(format!("cleardiff_ops_emptydir_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let non_empty = tmp.join("has_files");
        let empty = tmp.join("empty");
        std::fs::create_dir_all(&non_empty).unwrap();
        std::fs::create_dir_all(&empty).unwrap();
        std::fs::write(non_empty.join("keep.txt"), b"keep").unwrap();

        assert!(!delete_empty_dir_with_mode(&non_empty, true).unwrap());
        assert!(non_empty.join("keep.txt").is_file());
        assert!(delete_empty_dir_with_mode(&empty, true).unwrap());
        assert!(!empty.exists());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn rename_path_renames_sibling_and_rejects_traversal() {
        let tmp = std::env::temp_dir().join(format!("cleardiff_ops_rename_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let alpha = tmp.join("alpha.txt");
        std::fs::write(&alpha, "hello").unwrap();

        let renamed = rename_path(&alpha, "beta.txt").unwrap();
        let beta = tmp.join("beta.txt");
        assert!(beta.is_file());
        assert!(!alpha.exists());
        assert_eq!(std::fs::read_to_string(&beta).unwrap(), "hello");
        assert!(renamed.ends_with("beta.txt"));

        // Reject overwriting another existing sibling
        let gamma = tmp.join("gamma.txt");
        std::fs::write(&gamma, "keep").unwrap();
        assert!(rename_path(&beta, "gamma.txt").is_err());
        assert_eq!(std::fs::read_to_string(&gamma).unwrap(), "keep");

        // Reject invalid / traversal names
        for bad in [
            "",
            "   ",
            ".",
            "..",
            "../evil.txt",
            "sub/file.txt",
            "sub\\file.txt",
            "bad\0name",
        ] {
            assert!(
                rename_path(&beta, bad).is_err(),
                "expected error for {bad:?}"
            );
        }

        // Reject missing source
        assert!(rename_path(&tmp.join("missing.txt"), "ok.txt").is_err());

        // Rename directory cleanly
        let dir_a = tmp.join("dir_a");
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::write(dir_a.join("nested.txt"), "inside").unwrap();
        let dir_b_str = rename_path(&dir_a, "dir_b").unwrap();
        assert!(dir_b_str.ends_with("dir_b"));
        assert!(tmp.join("dir_b/nested.txt").is_file());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn create_dir_path_creates_folder_and_validates_name() {
        let tmp = std::env::temp_dir().join(format!("cleardiff_ops_mkdir_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let created = create_dir_path(&tmp, "sub_folder").unwrap();
        assert!(created.ends_with("sub_folder"));
        assert!(tmp.join("sub_folder").is_dir());

        // Reject duplicate creation
        assert!(create_dir_path(&tmp, "sub_folder").is_err());

        // Reject invalid / traversal directory names
        for bad in ["", "  ", ".", "..", "../escape", "a/b", "a\\b", "bad\0dir"] {
            assert!(
                create_dir_path(&tmp, bad).is_err(),
                "expected error for {bad:?}"
            );
        }

        // Reject non-directory parent and missing parent
        let file_parent = tmp.join("plain.txt");
        std::fs::write(&file_parent, "x").unwrap();
        assert!(create_dir_path(&file_parent, "child").is_err());
        assert!(create_dir_path(&tmp.join("no_such_parent"), "child").is_err());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn refuses_deleting_filesystem_root() {
        #[cfg(target_os = "windows")]
        let root = Path::new("C:\\");
        #[cfg(not(target_os = "windows"))]
        let root = Path::new("/");
        assert!(is_dangerous_delete_target(root));
        assert!(delete_path_with_mode(root, true).is_err());
    }

    #[test]
    fn copy_entries_to_folder_and_batch_rename_work_safely() {
        let tmp =
            std::env::temp_dir().join(format!("cleardiff_ops_batch_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let src = tmp.join("src");
        let export_dir = tmp.join("export");
        std::fs::create_dir_all(src.join("nested")).unwrap();
        std::fs::write(src.join("alpha.txt"), b"AAA").unwrap();
        std::fs::write(src.join("nested/beta.txt"), b"BBB").unwrap();

        let cp = copy_entries_to_folder(
            &src,
            &export_dir,
            &["alpha.txt".into(), "nested/beta.txt".into()],
        )
        .unwrap();
        assert_eq!(cp.copied_files, 2);
        assert!(cp.errors.is_empty());
        assert_eq!(
            std::fs::read_to_string(export_dir.join("nested/beta.txt")).unwrap(),
            "BBB"
        );

        // Batch rename dry-run + execute with prefix, regex replace, and sequential index
        let preview = batch_rename_entries(
            &export_dir,
            &["alpha.txt".into(), "nested/beta.txt".into()],
            &BatchRenameOptions {
                find: "[a-z]+".into(),
                replace: "item".into(),
                use_regex: true,
                prefix: "v2_".into(),
                suffix: "_{n:02}".into(),
                case_mode: BatchRenameCase::Keep,
                start_index: 1,
                dry_run: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(preview.conflict_count, 0);
        assert_eq!(preview.items[0].new_name, "v2_item_01.txt");
        assert_eq!(preview.items[1].new_name, "v2_item_02.txt");

        let applied = batch_rename_entries(
            &export_dir,
            &["alpha.txt".into(), "nested/beta.txt".into()],
            &BatchRenameOptions {
                find: "[a-z]+".into(),
                replace: "item".into(),
                use_regex: true,
                prefix: "v2_".into(),
                suffix: "_{n:02}".into(),
                case_mode: BatchRenameCase::Keep,
                start_index: 1,
                dry_run: false,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(applied.renamed_count, 2);
        assert!(export_dir.join("v2_item_01.txt").is_file());
        assert!(export_dir.join("nested/v2_item_02.txt").is_file());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn move_path_moves_files_and_dirs_with_safety_guards_and_verified_fallback() {
        let tmp = std::env::temp_dir().join(format!("cleardiff_ops_move_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let src_dir = tmp.join("src_dir");
        let dst_dir = tmp.join("dst_dir");
        std::fs::create_dir_all(src_dir.join("sub")).unwrap();
        std::fs::create_dir_all(&dst_dir).unwrap();

        // 1. Move single file across directories (creates missing parent automatically)
        let f1 = src_dir.join("hello.txt");
        std::fs::write(&f1, b"move payload").unwrap();
        let f1_dst = dst_dir.join("nested/moved_hello.txt");
        move_path(&f1, &f1_dst).unwrap();
        assert!(!f1.exists());
        assert_eq!(std::fs::read(&f1_dst).unwrap(), b"move payload");

        // 2. Move directory tree across directories
        let tree_src = src_dir.join("sub");
        std::fs::write(tree_src.join("inside.txt"), b"tree data").unwrap();
        let tree_dst = dst_dir.join("relocated_sub");
        move_path(&tree_src, &tree_dst).unwrap();
        assert!(!tree_src.exists());
        assert_eq!(
            std::fs::read(tree_dst.join("inside.txt")).unwrap(),
            b"tree data"
        );

        // 3. Verified copy+remove fallback (simulating cross-volume move) for both file & dir
        let f2 = tmp.join("fallback_file.bin");
        std::fs::write(&f2, b"cross-volume file bytes").unwrap();
        let f2_meta = std::fs::symlink_metadata(&f2).unwrap();
        let f2_dst = dst_dir.join("fallback_file_dst.bin");
        move_path_via_copy_remove(&f2, &f2_dst, &f2_meta).unwrap();
        assert!(!f2.exists());
        assert_eq!(std::fs::read(&f2_dst).unwrap(), b"cross-volume file bytes");

        let d2 = tmp.join("fallback_dir");
        std::fs::create_dir_all(d2.join("deep")).unwrap();
        std::fs::write(d2.join("deep/a.txt"), b"alpha").unwrap();
        let d2_meta = std::fs::symlink_metadata(&d2).unwrap();
        let d2_dst = dst_dir.join("fallback_dir_dst");
        move_path_via_copy_remove(&d2, &d2_dst, &d2_meta).unwrap();
        assert!(!d2.exists());
        assert_eq!(
            std::fs::read(d2_dst.join("deep/a.txt")).unwrap(),
            b"alpha"
        );

        // 4. Safety guards: reject self-descendant, root, traversal, archive virtual, missing src
        assert!(move_path(&dst_dir, &dst_dir.join("child")).is_err());
        assert!(move_path(&f1_dst, &tmp.join("../escape.txt")).is_err());
        assert!(move_path(Path::new("C:/pkg.zip!/a.txt"), &dst_dir.join("x.txt")).is_err());
        assert!(move_path(&f1_dst, Path::new("C:/pkg.zip!/x.txt")).is_err());
        assert!(matches!(
            move_path(&tmp.join("does_not_exist.txt"), &dst_dir.join("y.txt")),
            Err(CoreError::NotFound(_))
        ));
        #[cfg(target_os = "windows")]
        let root = Path::new("C:\\");
        #[cfg(not(target_os = "windows"))]
        let root = Path::new("/");
        assert!(move_path(root, &dst_dir.join("root_copy")).is_err());
        assert!(move_path(&f1_dst, root).is_err());

        // Reject moving directory onto non-empty existing directory
        let non_empty_a = tmp.join("ne_a");
        let non_empty_b = tmp.join("ne_b");
        std::fs::create_dir_all(&non_empty_a).unwrap();
        std::fs::create_dir_all(&non_empty_b).unwrap();
        std::fs::write(non_empty_b.join("keep.txt"), b"stay").unwrap();
        assert!(move_path(&non_empty_a, &non_empty_b).is_err());
        assert!(non_empty_a.is_dir());
        assert!(non_empty_b.join("keep.txt").is_file());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn copy_folder_structure_only_mirrors_dirs_respects_depth_and_guards_safety() {
        let tmp = std::env::temp_dir().join(format!(
            "cleardiff_ops_struct_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let src = tmp.join("src");
        let dst = tmp.join("dst");
        std::fs::create_dir_all(src.join("a/b/c")).unwrap();
        std::fs::create_dir_all(src.join("empty_top")).unwrap();
        std::fs::write(src.join("root.txt"), b"must not be copied").unwrap();
        std::fs::write(src.join("a/b/secret.bin"), b"must not be copied").unwrap();

        // 1. Depth-limited copy (max_depth = Some(1)): creates only top-level `a` and `empty_top`
        let dst_d1 = tmp.join("dst_d1");
        let rep_d1 = copy_folder_structure_only(
            &src.to_string_lossy(),
            &dst_d1.to_string_lossy(),
            Some(1),
        )
        .unwrap();
        assert_eq!(rep_d1.created_dirs, 2);
        assert_eq!(rep_d1.existing_dirs, 0);
        assert_eq!(rep_d1.skipped_symlinks, 0);
        assert!(dst_d1.join("a").is_dir());
        assert!(dst_d1.join("empty_top").is_dir());
        assert!(!dst_d1.join("a/b").exists());
        assert!(!dst_d1.join("root.txt").exists());

        // 2. Depth 0 creates destination root if missing but 0 subdirs
        let dst_d0 = tmp.join("dst_d0");
        let rep_d0 = copy_folder_structure_only(
            &src.to_string_lossy(),
            &dst_d0.to_string_lossy(),
            Some(0),
        )
        .unwrap();
        assert_eq!(rep_d0.created_dirs, 0);
        assert!(dst_d0.is_dir());

        // 3. Full recursive copy (max_depth = None) creates all 4 subdirs and zero files
        let rep_full = copy_folder_structure_only(
            &src.to_string_lossy(),
            &dst.to_string_lossy(),
            None,
        )
        .unwrap();
        assert_eq!(rep_full.created_dirs, 4);
        assert_eq!(rep_full.existing_dirs, 0);
        assert!(dst.join("a/b/c").is_dir());
        assert!(dst.join("empty_top").is_dir());
        assert!(!dst.join("root.txt").exists());
        assert!(!dst.join("a/b/secret.bin").exists());

        // 4. Re-running on existing target counts existing_dirs and creates 0 new dirs
        let rep_again = copy_folder_structure_only(
            &src.to_string_lossy(),
            &dst.to_string_lossy(),
            None,
        )
        .unwrap();
        assert_eq!(rep_again.created_dirs, 0);
        assert_eq!(rep_again.existing_dirs, 4);

        // 5. Safety guards: reject traversal, self/descendant, archive virtual, missing src
        assert!(copy_folder_structure_only(&src.to_string_lossy(), "../escape_dst", None).is_err());
        assert!(copy_folder_structure_only("../escape_src", &dst.to_string_lossy(), None).is_err());
        assert!(
            copy_folder_structure_only(&src.to_string_lossy(), &src.to_string_lossy(), None)
                .is_err()
        );
        assert!(copy_folder_structure_only(
            &src.to_string_lossy(),
            &src.join("a/nested_dst").to_string_lossy(),
            None
        )
        .is_err());
        assert!(copy_folder_structure_only(
            &tmp.join("no_such_src").to_string_lossy(),
            &dst.to_string_lossy(),
            None
        )
        .is_err());
        assert!(
            copy_folder_structure_only("C:/pkg.zip!/sub", &dst.to_string_lossy(), None).is_err()
        );

        // 6. Symlink skipping (Unix always allows unprivileged symlinks; Windows best-effort)
        #[cfg(unix)]
        {
            let outside = tmp.join("outside_dir");
            std::fs::create_dir_all(&outside).unwrap();
            std::os::unix::fs::symlink(&outside, src.join("link_out")).unwrap();
            let dst_sym = tmp.join("dst_sym");
            let rep_sym = copy_folder_structure_only(
                &src.to_string_lossy(),
                &dst_sym.to_string_lossy(),
                None,
            )
            .unwrap();
            assert_eq!(rep_sym.skipped_symlinks, 1);
            assert!(!dst_sym.join("link_out").exists());
        }

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
