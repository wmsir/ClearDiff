pub mod encoding;
pub mod error;
pub mod session;

use std::path::{Component, Path, PathBuf};

pub use encoding::{
    decode_bytes, decode_bytes_raw, detect_line_ending, encode_text, is_probably_binary,
    read_text_file, write_text_file, LineEnding, TextFileDocument, TextFileStats,
};
pub use error::{CoreError, CoreResult};
pub use session::{
    AppPreferences, FolderFilterPreset, RecentComparison, SavedSession, SessionKind,
    SessionStoreData,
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
    /// Single-file gzip stream `.gz` (exposes exactly one inner entry)
    Gzip,
    /// 7-Zip `.7z` container (pure-Rust LZMA/LZMA2)
    SevenZ,
}

/// Detects the archive format purely from the file name (no filesystem access).
pub fn archive_kind_from_name(name: &str) -> Option<ArchiveKind> {
    let lower = name.trim_end_matches(['/', '\\']).to_ascii_lowercase();
    if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        return Some(ArchiveKind::TarGz);
    }
    let ext = lower.rsplit_once('.').map(|(_, e)| e)?;
    match ext {
        "zip" | "jar" | "war" | "ear" | "apk" | "aar" | "nupkg" | "vsix" | "whl" => {
            Some(ArchiveKind::Zip)
        }
        "tar" => Some(ArchiveKind::Tar),
        "gz" => Some(ArchiveKind::Gzip),
        "7z" => Some(ArchiveKind::SevenZ),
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

/// Splits a virtual archive entry path `C:\x\pkg.tar.gz!/dir/file.txt` into
/// `("C:\x\pkg.tar.gz", "dir/file.txt")`. Returns `None` for ordinary paths.
pub fn split_archive_virtual_path(raw: &str) -> Option<(&str, &str)> {
    let (arch, inner) = raw.split_once("!/")?;
    if arch.trim().is_empty() || inner.trim().is_empty() {
        return None;
    }
    archive_kind_from_name(arch)?;
    Some((arch, inner))
}

/// Rejects empty paths, NUL bytes, and parent directory traversal (`..`) components.
pub fn validate_path(path: &Path) -> CoreResult<()> {
    let raw = path.as_os_str().to_string_lossy();
    if raw.trim().is_empty() {
        return Err(CoreError::InvalidInput("路径不能为空 / Path cannot be empty".into()));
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

/// Resolves a user-supplied path (expanding `~` on Unix/macOS when appropriate).
pub fn resolve_user_path(raw: &str) -> CoreResult<PathBuf> {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        return Err(CoreError::InvalidInput("路径不能为空".into()));
    }
    let path = PathBuf::from(trimmed);
    validate_path(&path)?;
    Ok(path)
}

/// Detects the most appropriate Beyond Compare-style session kind from 1–3 paths.
pub fn detect_session_kind(left: &Path, right: &Path, base: Option<&Path>) -> SessionKind {
    let l_dir = left.is_dir() || is_archive_path(left);
    let r_dir = right.is_dir() || is_archive_path(right);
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
    // Support virtual archive entry paths (`archive.zip!/inner/file.png`) by inspecting the inner name.
    let effective_left = left.to_string_lossy();
    let effective_right = right.to_string_lossy();
    let ext_from = |raw: &str, p: &Path| -> Option<String> {
        let target = split_archive_virtual_path(raw)
            .map(|(_, inner)| Path::new(inner))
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
        "exe" | "dll" | "so" | "dylib" | "bin" | "dat" | "o" | "obj" | "a" | "lib" | "wasm"
        | "class" | "pyc" | "pdf" | "mp3" | "mp4" | "mkv" | "wav" | "flac" | "sqlite" | "db"
        | "tar" | "gz" | "7z" | "rar" => SessionKind::HexCompare,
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
        assert_eq!(archive_kind_from_name("log.txt.gz"), Some(ArchiveKind::Gzip));
        assert_eq!(archive_kind_from_name("pkg.7z"), Some(ArchiveKind::SevenZ));
        assert_eq!(archive_kind_from_name("notes.txt"), None);
        assert_eq!(archive_kind_from_name("gz"), None);
        assert_eq!(
            split_archive_virtual_path(r"C:\d\p.tgz!/src/a.rs"),
            Some((r"C:\d\p.tgz", "src/a.rs"))
        );
        assert_eq!(split_archive_virtual_path("/plain/file!/x"), None);
        assert_eq!(split_archive_virtual_path("/a.zip!/"), None);

        let tmp = std::env::temp_dir().join(format!("cleardiff_core_arch_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("dir.zip")).unwrap();
        std::fs::write(tmp.join("f.tar.gz"), b"x").unwrap();
        assert!(!is_archive_path(&tmp.join("dir.zip")), "directories are never archives");
        assert!(is_archive_path(&tmp.join("f.tar.gz")));
        assert!(!is_archive_path(&tmp.join("missing.zip")));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn detects_languages() {
        assert_eq!(detect_language_from_path("src/main.rs"), "rust");
        assert_eq!(detect_language_from_path("app.tsx"), "tsx");
        assert_eq!(detect_language_from_path("data.json"), "json");
        assert_eq!(detect_language_from_path("notes.txt"), "plaintext");
    }
}
