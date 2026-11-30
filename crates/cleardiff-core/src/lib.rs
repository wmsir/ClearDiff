pub mod encoding;
pub mod error;
pub mod session;

use std::path::{Component, Path, PathBuf};

pub use encoding::{
    decode_bytes, detect_line_ending, encode_text, is_probably_binary, read_text_file,
    write_text_file, LineEnding, TextFileDocument, TextFileStats,
};
pub use error::{CoreError, CoreResult};
pub use session::{
    AppPreferences, RecentComparison, SavedSession, SessionKind, SessionStoreData,
};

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
    if base.is_some() {
        return SessionKind::TextMerge;
    }
    let l_dir = left.is_dir() || is_archive_path(left);
    let r_dir = right.is_dir() || is_archive_path(right);
    if l_dir && r_dir {
        return SessionKind::FolderCompare;
    }
    let ext = left
        .extension()
        .or_else(|| right.extension())
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "ico" | "tif" | "tiff" | "svg" => {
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

pub fn is_archive_path(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| matches!(e.to_ascii_lowercase().as_str(), "zip" | "jar" | "war"))
            .unwrap_or(false)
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
    fn detects_languages() {
        assert_eq!(detect_language_from_path("src/main.rs"), "rust");
        assert_eq!(detect_language_from_path("app.tsx"), "tsx");
        assert_eq!(detect_language_from_path("data.json"), "json");
        assert_eq!(detect_language_from_path("notes.txt"), "plaintext");
    }
}
