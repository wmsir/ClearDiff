use std::fs::{File, OpenOptions};
use std::io::Read;
use std::path::{Component, Path};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cleardiff_core::{clean_display_path, validate_path, CoreError, CoreResult};

/// Reads a single file entry from inside a `.zip` / `.jar` archive.
pub fn read_archive_entry_bytes(archive_path: &Path, entry_rel: &str) -> CoreResult<Vec<u8>> {
    validate_path(archive_path)?;
    let file = File::open(archive_path)?;
    let mut zip = zip::ZipArchive::new(file)
        .map_err(|e| CoreError::ParseError(format!("读取压缩包失败: {e}")))?;
    let mut entry = zip
        .by_name(entry_rel)
        .map_err(|_| CoreError::NotFound(format!("{}!/{}", archive_path.display(), entry_rel)))?;
    let mut buf = Vec::with_capacity(entry.size().min(64 * 1024 * 1024) as usize);
    entry.read_to_end(&mut buf)?;
    Ok(buf)
}

fn set_modified_time(path: &Path, mtime: SystemTime) -> std::io::Result<()> {
    let f = OpenOptions::new().write(true).open(path)?;
    f.set_modified(mtime)
}

/// Recursively copies a file or directory from `src` to `dst`, preserving modified timestamp.
pub fn copy_path(src: &Path, dst: &Path) -> CoreResult<u64> {
    validate_path(src)?;
    validate_path(dst)?;
    if !src.exists() {
        return Err(CoreError::NotFound(src.display().to_string()));
    }
    if src.is_dir() {
        std::fs::create_dir_all(dst)?;
        let mut total = 0u64;
        for entry in std::fs::read_dir(src)? {
            let entry = entry?;
            let child_dst = dst.join(entry.file_name());
            total += copy_path(&entry.path(), &child_dst)?;
        }
        return Ok(total);
    }
    if let Some(parent) = dst.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let meta = std::fs::metadata(src)?;
    let bytes = std::fs::copy(src, dst)?;
    if let Ok(mtime) = meta.modified() {
        let _ = set_modified_time(dst, mtime);
    }
    Ok(bytes)
}

/// Deletes a file or recursively removes a directory.
pub fn delete_path(target: &Path) -> CoreResult<()> {
    validate_path(target)?;
    if !target.exists() {
        return Ok(());
    }
    if target.is_dir() {
        std::fs::remove_dir_all(target)?;
    } else {
        std::fs::remove_file(target)?;
    }
    Ok(())
}

/// Updates the modification timestamp of a file (Beyond Compare "Touch" action).
pub fn touch_path(target: &Path, timestamp_ms: Option<i64>) -> CoreResult<()> {
    validate_path(target)?;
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
    set_modified_time(target, sys_time)?;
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
    if dst.exists() {
        let same_target = match (std::fs::canonicalize(src), std::fs::canonicalize(&dst)) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        };
        if !same_target {
            return Err(CoreError::InvalidInput(format!(
                "目标路径已存在: {}",
                clean_display_path(&dst)
            )));
        }
    }
    std::fs::rename(src, &dst)?;
    Ok(clean_display_path(&dst))
}

/// Creates a new child directory named `dir_name` inside `parent`.
pub fn create_dir_path(parent: &Path, dir_name: &str) -> CoreResult<String> {
    validate_path(parent)?;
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

#[cfg(test)]
mod tests {
    use super::*;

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
