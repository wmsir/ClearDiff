use std::fs::{File, OpenOptions};
use std::io::Read;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cleardiff_core::{validate_path, CoreError, CoreResult};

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
