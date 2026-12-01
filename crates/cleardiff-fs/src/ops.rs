use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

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

/// Recursively copies a file, directory, or archive virtual entry (`archive!/inner`) from `src`
/// to `dst`, preserving modified timestamp and guarding against symlink loops and self-descendant copies.
pub fn copy_path(src: &Path, dst: &Path) -> CoreResult<u64> {
    validate_path(src)?;
    validate_path(dst)?;
    reject_archive_virtual(dst, "写入")?;

    // Support copying/extracting a single file out of an archive virtual path (`pkg.tar.gz!/a.txt`)
    let src_str = src.to_string_lossy();
    if let Some((arch, inner)) = split_archive_virtual_path(&src_str) {
        let bytes = read_archive_entry_bytes(Path::new(arch), inner)?;
        if let Some(parent) = dst.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        if dst.exists() {
            let _ = set_readonly(dst, false);
        }
        std::fs::write(dst, &bytes)?;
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
    copy_single_file(src, dst)
}

fn copy_dir_recursive(src: &Path, dst: &Path, visited: &mut HashSet<PathBuf>) -> CoreResult<u64> {
    std::fs::create_dir_all(dst)?;
    let mut total = 0u64;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let child_src = entry.path();
        let child_dst = dst.join(entry.file_name());
        let sym_meta = std::fs::symlink_metadata(&child_src)?;
        if sym_meta.file_type().is_symlink() {
            // Check symlink target safely; skip broken links or cycles
            let Ok(target_meta) = std::fs::metadata(&child_src) else {
                continue;
            };
            if target_meta.is_dir() {
                let Ok(canon) = std::fs::canonicalize(&child_src) else {
                    continue;
                };
                if !visited.insert(canon.clone()) {
                    continue; // Symlink loop detected — skip safely
                }
                let res = copy_dir_recursive(&child_src, &child_dst, visited);
                visited.remove(&canon);
                total += res?;
            } else {
                total += copy_single_file(&child_src, &child_dst)?;
            }
        } else if sym_meta.is_dir() {
            if let Ok(canon) = std::fs::canonicalize(&child_src) {
                if !visited.insert(canon.clone()) {
                    continue;
                }
                let res = copy_dir_recursive(&child_src, &child_dst, visited);
                visited.remove(&canon);
                total += res?;
            } else {
                total += copy_dir_recursive(&child_src, &child_dst, visited)?;
            }
        } else {
            total += copy_single_file(&child_src, &child_dst)?;
        }
    }
    Ok(total)
}

fn copy_single_file(src: &Path, dst: &Path) -> CoreResult<u64> {
    if let Some(parent) = dst.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    if dst.exists() {
        let _ = set_readonly(dst, false);
    }
    let meta = std::fs::metadata(src)?;
    let src_readonly = meta.permissions().readonly();
    let bytes = std::fs::copy(src, dst)?;
    // If source was read-only, std::fs::copy may have copied the read-only attribute onto dst;
    // temporarily clear it before updating modified timestamp, then restore it cleanly.
    if src_readonly {
        let _ = set_readonly(dst, false);
    }
    if let Ok(mtime) = meta.modified() {
        let _ = set_modified_time(dst, mtime);
    }
    if src_readonly {
        let _ = set_readonly(dst, true);
    }
    Ok(bytes)
}

fn clear_readonly_recursive(target: &Path) {
    let Ok(meta) = std::fs::symlink_metadata(target) else {
        return;
    };
    if meta.file_type().is_symlink() {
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
    if meta.file_type().is_symlink() {
        if std::fs::remove_file(target).is_err() {
            // On Windows, directory symlinks are removed with remove_dir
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

/// Updates the modification timestamp of a file (Beyond Compare "Touch" action).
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
    let parent = src.parent().ok_or_else(|| {
        CoreError::InvalidInput(format!("无法确定父目录: {}", src.display()))
    })?;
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
            assert!(validate_rel_path(bad).is_err(), "expected error for {bad:?}");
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
        let tmp = std::env::temp_dir().join(format!("cleardiff_ops_emptydir_{}", std::process::id()));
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
        for bad in ["", "   ", ".", "..", "../evil.txt", "sub/file.txt", "sub\\file.txt", "bad\0name"] {
            assert!(rename_path(&beta, bad).is_err(), "expected error for {bad:?}");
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
            assert!(create_dir_path(&tmp, bad).is_err(), "expected error for {bad:?}");
        }

        // Reject non-directory parent and missing parent
        let file_parent = tmp.join("plain.txt");
        std::fs::write(&file_parent, "x").unwrap();
        assert!(create_dir_path(&file_parent, "child").is_err());
        assert!(create_dir_path(&tmp.join("no_such_parent"), "child").is_err());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
