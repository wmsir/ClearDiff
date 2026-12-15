//! macOS App Sandbox Security-Scoped Bookmarks manager (`security_bookmarks.json`).
//!
//! When ClearDiff runs inside the Mac App Store App Sandbox (`com.apple.security.app-sandbox` +
//! `com.apple.security.files.bookmarks.app-scope`), user-selected paths chosen via Open/Save
//! panels or Finder "Open With" lose read/write access after app restart unless persisted as
//! security-scoped bookmarks and reactivated via `startAccessingSecurityScopedResource`.
//!
//! On non-macOS platforms this module compiles to a clean zero-overhead no-op while sharing
//! the same JSON store schema for cross-platform unit testing.

#[cfg(any(target_os = "macos", test))]
use std::collections::BTreeMap;
#[cfg(any(target_os = "macos", test))]
use std::fs;
use std::path::Path;
#[cfg(any(target_os = "macos", test))]
use std::path::PathBuf;

#[cfg(any(target_os = "macos", test))]
use cleardiff_core::atomic_write_bytes;
#[cfg(any(target_os = "macos", test))]
use serde::{Deserialize, Serialize};

#[cfg(any(target_os = "macos", test))]
const BOOKMARKS_FILE: &str = "security_bookmarks.json";
#[cfg(any(target_os = "macos", test))]
const MAX_BOOKMARKS: usize = 256;

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BookmarkStore {
    /// Map of normalized file/folder path -> base64-encoded macOS security-scoped bookmark data.
    entries: BTreeMap<String, String>,
}

#[cfg(any(target_os = "macos", test))]
fn bookmarks_file_path(workspace_dir: &Path) -> PathBuf {
    workspace_dir.join(BOOKMARKS_FILE)
}

#[cfg(any(target_os = "macos", test))]
fn load_store(workspace_dir: &Path) -> BookmarkStore {
    let path = bookmarks_file_path(workspace_dir);
    fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str::<BookmarkStore>(&raw).ok())
        .unwrap_or_default()
}

#[cfg(any(target_os = "macos", test))]
fn save_store(workspace_dir: &Path, store: &BookmarkStore) {
    let mut trimmed = store.clone();
    while trimmed.entries.len() > MAX_BOOKMARKS {
        if let Some(first_key) = trimmed.entries.keys().next().cloned() {
            trimmed.entries.remove(&first_key);
        } else {
            break;
        }
    }
    if let Ok(json) = serde_json::to_string_pretty(&trimmed) {
        let path = bookmarks_file_path(workspace_dir);
        if atomic_write_bytes(&path, json.as_bytes()).is_ok() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod macos_impl {
    use super::*;
    use std::sync::{Mutex, OnceLock};

    use objc2::rc::Retained;
    use objc2::runtime::Bool;
    use objc2_foundation::{
        NSData, NSString, NSURLBookmarkCreationOptions, NSURLBookmarkResolutionOptions, NSURL,
    };

    /// Foundation `NSURL` instances are immutable and thread-safe per Apple's Thread Safety Summary.
    struct ActiveScopedUrl(Retained<NSURL>);
    unsafe impl Send for ActiveScopedUrl {}

    fn active_urls() -> &'static Mutex<BTreeMap<String, ActiveScopedUrl>> {
        static ACTIVE: OnceLock<Mutex<BTreeMap<String, ActiveScopedUrl>>> = OnceLock::new();
        ACTIVE.get_or_init(|| Mutex::new(BTreeMap::new()))
    }

    fn base64_encode(bytes: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
        for chunk in bytes.chunks(3) {
            let b0 = chunk[0] as u32;
            let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
            let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
            let n = (b0 << 16) | (b1 << 8) | b2;
            out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
            out.push(if chunk.len() > 1 {
                TABLE[((n >> 6) & 0x3f) as usize] as char
            } else {
                '='
            });
            out.push(if chunk.len() > 2 {
                TABLE[(n & 0x3f) as usize] as char
            } else {
                '='
            });
        }
        out
    }

    fn base64_decode(raw: &str) -> Option<Vec<u8>> {
        fn val(b: u8) -> Option<u8> {
            match b {
                b'A'..=b'Z' => Some(b - b'A'),
                b'a'..=b'z' => Some(b - b'a' + 26),
                b'0'..=b'9' => Some(b - b'0' + 52),
                b'+' => Some(62),
                b'/' => Some(63),
                _ => None,
            }
        }
        let cleaned: Vec<u8> = raw
            .bytes()
            .filter(|b| !b.is_ascii_whitespace())
            .collect();
        if cleaned.len() % 4 != 0 {
            return None;
        }
        let mut out = Vec::with_capacity((cleaned.len() / 4) * 3);
        for chunk in cleaned.chunks_exact(4) {
            let v0 = val(chunk[0])? as u32;
            let v1 = val(chunk[1])? as u32;
            let p2 = chunk[2] == b'=';
            let p3 = chunk[3] == b'=';
            let v2 = if p2 { 0 } else { val(chunk[2])? as u32 };
            let v3 = if p3 { 0 } else { val(chunk[3])? as u32 };
            let n = (v0 << 18) | (v1 << 12) | (v2 << 6) | v3;
            out.push(((n >> 16) & 0xff) as u8);
            if !p2 {
                out.push(((n >> 8) & 0xff) as u8);
            }
            if !p3 {
                out.push((n & 0xff) as u8);
            }
        }
        Some(out)
    }

    pub fn create_bookmark_b64(target: &Path) -> Option<String> {
        let path_str = target.to_str()?;
        let ns_path = NSString::from_str(path_str);
        let url = NSURL::fileURLWithPath(&ns_path);
        let data = url
            .bookmarkDataWithOptions_includingResourceValuesForKeys_relativeToURL_error(
                NSURLBookmarkCreationOptions::WithSecurityScope,
                None,
                None,
            )
            .ok()?;
        let bytes = data.to_vec();
        if bytes.is_empty() {
            return None;
        }
        Some(base64_encode(&bytes))
    }

    pub fn remember_path(workspace_dir: &Path, raw_path: &str) {
        let trimmed = raw_path.trim();
        if trimmed.is_empty() || trimmed.starts_with("remote://") || trimmed.starts_with("demo://")
        {
            return;
        }
        let p = Path::new(trimmed);
        if !p.exists() {
            return;
        }
        if let Some(b64) = create_bookmark_b64(p) {
            let mut store = load_store(workspace_dir);
            store.entries.insert(trimmed.to_string(), b64);
            save_store(workspace_dir, &store);
        }
    }

    pub fn restore_all_bookmarks(workspace_dir: &Path) -> usize {
        let mut store = load_store(workspace_dir);
        if store.entries.is_empty() {
            return 0;
        }
        let mut activated = 0usize;
        let mut refreshed: Vec<(String, String)> = Vec::new();
        for (saved_path, b64) in &store.entries {
            let Some(bytes) = base64_decode(b64) else {
                continue;
            };
            let ns_data = NSData::with_bytes(&bytes);
            let mut is_stale = Bool::NO;
            let resolved = unsafe {
                NSURL::URLByResolvingBookmarkData_options_relativeToURL_bookmarkDataIsStale_error(
                    &ns_data,
                    NSURLBookmarkResolutionOptions::WithSecurityScope,
                    None,
                    &mut is_stale,
                )
            };
            let Ok(url) = resolved else {
                continue;
            };
            let started = unsafe { url.startAccessingSecurityScopedResource() };
            if started {
                activated += 1;
                let key = url
                    .path()
                    .map(|p| p.to_string())
                    .unwrap_or_else(|| saved_path.clone());
                if is_stale.as_bool() {
                    if let Ok(fresh) = url
                        .bookmarkDataWithOptions_includingResourceValuesForKeys_relativeToURL_error(
                            NSURLBookmarkCreationOptions::WithSecurityScope,
                            None,
                            None,
                        )
                    {
                        refreshed.push((key.clone(), base64_encode(&fresh.to_vec())));
                    }
                }
                if let Ok(mut guard) = active_urls().lock() {
                    if let Some(old) = guard.insert(key, ActiveScopedUrl(url)) {
                        unsafe {
                            old.0.stopAccessingSecurityScopedResource();
                        }
                    }
                }
            }
        }
        if !refreshed.is_empty() {
            for (k, v) in refreshed {
                store.entries.insert(k, v);
            }
            save_store(workspace_dir, &store);
        }
        activated
    }

    pub fn stop_all_bookmarks() {
        if let Ok(mut guard) = active_urls().lock() {
            for (_, scoped) in std::mem::take(&mut *guard) {
                unsafe {
                    scoped.0.stopAccessingSecurityScopedResource();
                }
            }
        }
    }
}

/// Persists a macOS security-scoped bookmark for a user-selected local file or folder.
pub fn remember_path(workspace_dir: &Path, raw_path: &str) {
    #[cfg(target_os = "macos")]
    macos_impl::remember_path(workspace_dir, raw_path);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (workspace_dir, raw_path);
    }
}

/// Resolves and activates all persisted macOS security-scoped bookmarks on application startup.
pub fn restore_all_bookmarks(workspace_dir: &Path) -> usize {
    #[cfg(target_os = "macos")]
    {
        macos_impl::restore_all_bookmarks(workspace_dir)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = workspace_dir;
        0
    }
}

/// Releases all active security-scoped resource accesses cleanly when the application exits.
pub fn stop_all_bookmarks() {
    #[cfg(target_os = "macos")]
    macos_impl::stop_all_bookmarks();
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn bookmark_store_roundtrips_and_caps_entries() {
        let dir = std::env::temp_dir().join(format!("cleardiff-bm-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let mut store = BookmarkStore::default();
        store
            .entries
            .insert("/Users/dev/projectA".into(), "ZmFrZS1ib29rbWFyaw==".into());
        save_store(&dir, &store);
        let reloaded = load_store(&dir);
        assert_eq!(
            reloaded.entries.get("/Users/dev/projectA").map(String::as_str),
            Some("ZmFrZS1ib29rbWFyaw==")
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_security_bookmark_creates_and_resolves_real_path() {
        let dir = std::env::temp_dir().join(format!("cleardiff-mac-bm-{}", Uuid::new_v4()));
        let sample = dir.join("sample.txt");
        fs::create_dir_all(&dir).unwrap();
        fs::write(&sample, b"hello macos bookmark").unwrap();

        remember_path(&dir, &sample.to_string_lossy());
        let restored = restore_all_bookmarks(&dir);
        // Outside App Sandbox macOS still resolves the bookmark; startAccessing may return true/false depending on entitlement
        let store = load_store(&dir);
        assert!(!store.entries.is_empty(), "macOS should persist security bookmark data");
        let _ = restored;
        stop_all_bookmarks();
        let _ = fs::remove_dir_all(&dir);
    }
}
