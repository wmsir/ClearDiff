//! Stateful two-way folder synchronization database (`.cdsyncdb`).
//!
//! Stores a compact snapshot of the last synchronized state between a `(left_root, right_root)`
//! folder pair inside the application's state directory (never polluting user folders). On
//! subsequent two-way synchronizations, comparing current orphans and modified items against the
//! recorded baseline accurately distinguishes newly created files from deletions and flags
//! delete-vs-modify or dual-modify conflicts instead of silently resurrecting deleted files.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

use cleardiff_core::{atomic_write_bytes, clean_display_path, validate_path, CoreError, CoreResult};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::compare::{FolderCompareResult, FolderDiffStatus, SideFileMeta};
use crate::ops::is_symlink_or_reparse;

pub use crate::sync::plan_stateful_two_way_sync;

/// Current on-disk schema version for `.cdsyncdb` state files.
pub const SYNC_STATE_DB_VERSION: u32 = 1;

/// File extension used for persisted stateful sync databases.
pub const SYNC_STATE_DB_EXT: &str = "cdsyncdb";

/// Default modification timestamp matching tolerance (2 seconds) used when comparing live file
/// metadata against the persisted sync state baseline across NTFS / FAT / SMB filesystems.
pub const DEFAULT_STATE_MTIME_TOLERANCE_MS: i64 = 2_000;

/// Maximum `.cdsyncdb` payload size loaded into memory (64 MiB).
const MAX_SYNC_STATE_DB_BYTES: u64 = 64 * 1024 * 1024;

/// Persisted baseline state for a single synchronized relative path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncStateEntry {
    pub rel_path: String,
    pub is_dir: bool,
    pub size: u64,
    pub mtime_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

/// Persisted baseline state database for a synchronized `(left_root, right_root)` folder pair.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncStateDb {
    pub version: u32,
    pub left_root: String,
    pub right_root: String,
    pub updated_at_ms: i64,
    pub entries: BTreeMap<String, SyncStateEntry>,
}

fn normalize_root_key(raw: &str) -> String {
    let trimmed = raw.trim().replace('\\', "/");
    let stripped = trimmed.trim_end_matches('/');
    let base = if stripped.is_empty() && !trimmed.is_empty() {
        "/"
    } else {
        stripped
    };
    #[cfg(windows)]
    {
        base.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        base.to_string()
    }
}

/// Computes a deterministic, SHA-256 keyed `.cdsyncdb` file path inside `state_dir` for the
/// given `(left_root, right_root)` pair so user folders remain completely untouched.
pub fn default_sync_state_db_path(state_dir: &Path, left_root: &str, right_root: &str) -> PathBuf {
    let norm_left = normalize_root_key(left_root);
    let norm_right = normalize_root_key(right_root);
    let mut hasher = Sha256::new();
    hasher.update(b"cleardiff-sync-db-v1\0");
    hasher.update(norm_left.as_bytes());
    hasher.update(b"\0");
    hasher.update(norm_right.as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        let _ = write!(&mut hex, "{b:02x}");
    }
    state_dir.join(format!("{hex}.{SYNC_STATE_DB_EXT}"))
}

/// Loads an existing `.cdsyncdb` file from `db_path`.
///
/// Returns `Ok(None)` when `db_path` does not exist yet (first synchronization of the folder pair).
pub fn load_sync_state_db(db_path: &Path) -> CoreResult<Option<SyncStateDb>> {
    validate_path(db_path)?;
    let meta = match std::fs::symlink_metadata(db_path) {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(CoreError::Io(e)),
    };
    if is_symlink_or_reparse(&meta) {
        return Err(CoreError::PermissionDenied(format!(
            "拒绝读取符号链接类型的同步状态数据库 / Refusing to read symlink sync state database: {}",
            clean_display_path(db_path)
        )));
    }
    if !meta.is_file() {
        return Err(CoreError::InvalidInput(format!(
            "同步状态数据库路径不是普通文件 / Sync state database path is not a regular file: {}",
            clean_display_path(db_path)
        )));
    }
    if meta.len() > MAX_SYNC_STATE_DB_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "同步状态数据库超出 64 MB 安全上限 / Sync state database exceeds 64 MB limit: {}",
            clean_display_path(db_path)
        )));
    }

    let file = File::open(db_path)?;
    let mut raw = Vec::with_capacity((meta.len() as usize).min(1024 * 1024));
    file.take(MAX_SYNC_STATE_DB_BYTES.saturating_add(1))
        .read_to_end(&mut raw)?;
    if raw.len() as u64 > MAX_SYNC_STATE_DB_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "同步状态数据库超出 64 MB 安全上限 / Sync state database exceeds 64 MB limit: {}",
            clean_display_path(db_path)
        )));
    }

    let db: SyncStateDb = serde_json::from_slice(&raw).map_err(|e| {
        CoreError::ParseError(format!(
            "解析同步状态数据库失败 / Failed to parse sync state database ({}): {e}",
            clean_display_path(db_path)
        ))
    })?;
    if db.version == 0 || db.version > SYNC_STATE_DB_VERSION {
        return Err(CoreError::ParseError(format!(
            "不支持的同步状态数据库版本 {} / Unsupported sync state database version {}",
            db.version, db.version
        )));
    }
    Ok(Some(db))
}

/// Atomically writes `db` to `db_path` (creating parent directories as needed).
pub fn save_sync_state_db(db_path: &Path, db: &SyncStateDb) -> CoreResult<()> {
    validate_path(db_path)?;
    if let Ok(meta) = std::fs::symlink_metadata(db_path) {
        if is_symlink_or_reparse(&meta) {
            return Err(CoreError::PermissionDenied(format!(
                "拒绝通过符号链接写入同步状态数据库 / Refusing to write sync state database through symlink: {}",
                clean_display_path(db_path)
            )));
        }
        if meta.is_dir() {
            return Err(CoreError::InvalidInput(format!(
                "同步状态数据库目标不能是目录 / Sync state database target cannot be a directory: {}",
                clean_display_path(db_path)
            )));
        }
    }
    let json = serde_json::to_vec_pretty(db).map_err(|e| {
        CoreError::ParseError(format!(
            "序列化同步状态数据库失败 / Failed to serialize sync state database: {e}"
        ))
    })?;
    atomic_write_bytes(db_path, &json)?;
    Ok(())
}

/// Builds a fresh [`SyncStateDb`] snapshot from all paired, synchronized entries in `compare`.
///
/// Paired files whose status is [`FolderDiffStatus::Same`] and paired directories present on both
/// sides are recorded so subsequent runs can track deletions and modifications accurately.
pub fn build_sync_state_db_from_compare(compare: &FolderCompareResult) -> SyncStateDb {
    let mut entries = BTreeMap::new();
    for node in &compare.entries {
        if node.manually_ignored {
            continue;
        }
        let (Some(left), Some(right)) = (&node.left, &node.right) else {
            continue;
        };
        if left.is_dir != right.is_dir {
            continue;
        }
        if left.is_dir {
            entries.insert(
                node.rel_path.clone(),
                SyncStateEntry {
                    rel_path: node.rel_path.clone(),
                    is_dir: true,
                    size: 0,
                    mtime_ms: left.modified_ms.max(right.modified_ms),
                    sha256: None,
                },
            );
        } else if node.status == FolderDiffStatus::Same {
            entries.insert(
                node.rel_path.clone(),
                SyncStateEntry {
                    rel_path: node.rel_path.clone(),
                    is_dir: false,
                    size: left.size,
                    mtime_ms: left.modified_ms.max(right.modified_ms),
                    sha256: None,
                },
            );
        }
    }

    SyncStateDb {
        version: SYNC_STATE_DB_VERSION,
        left_root: compare.left_root.clone(),
        right_root: compare.right_root.clone(),
        updated_at_ms: chrono::Utc::now().timestamp_millis(),
        entries,
    }
}

/// Checks whether live side metadata still matches the recorded baseline entry within `tolerance_ms`.
pub(crate) fn entry_matches_meta(
    prev: &SyncStateEntry,
    meta: &SideFileMeta,
    tolerance_ms: i64,
) -> bool {
    if prev.is_dir != meta.is_dir {
        return false;
    }
    if prev.is_dir {
        return true;
    }
    if prev.size != meta.size {
        return false;
    }
    let tol = i128::from(tolerance_ms.max(0));
    let delta = (i128::from(meta.modified_ms) - i128::from(prev.mtime_ms)).abs();
    delta <= tol
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cleardiff_syncdb_{tag}_{}_{}",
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
    fn default_db_path_is_deterministic_keyed_in_state_dir_and_distinct_per_pair() {
        let state_dir = Path::new("/app/state/sync");
        let p1 = default_sync_state_db_path(state_dir, "/data/left/", "/data/right");
        let p2 = default_sync_state_db_path(state_dir, "/data/left", "/data/right/");
        let p3 = default_sync_state_db_path(state_dir, "/data/left", "/data/other");

        assert_eq!(p1, p2);
        assert_ne!(p1, p3);
        assert_eq!(p1.parent(), Some(state_dir));
        assert_eq!(
            p1.extension().and_then(|e| e.to_str()),
            Some(SYNC_STATE_DB_EXT)
        );
        let stem = p1.file_stem().and_then(|s| s.to_str()).unwrap();
        assert_eq!(stem.len(), 64);
        assert!(stem.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn save_and_load_sync_state_db_round_trips_and_rejects_corrupt_or_traversal() {
        let tmp = make_temp_dir("roundtrip");
        let db_path = default_sync_state_db_path(&tmp, "/a", "/b");

        // Non-existent db returns Ok(None)
        assert_eq!(load_sync_state_db(&db_path).unwrap(), None);

        let mut entries = BTreeMap::new();
        entries.insert(
            "docs/spec.md".into(),
            SyncStateEntry {
                rel_path: "docs/spec.md".into(),
                is_dir: false,
                size: 4096,
                mtime_ms: 1_700_000_000_000,
                sha256: Some("abc123".into()),
            },
        );
        let db = SyncStateDb {
            version: SYNC_STATE_DB_VERSION,
            left_root: "/a".into(),
            right_root: "/b".into(),
            updated_at_ms: 1_700_000_100_000,
            entries,
        };

        save_sync_state_db(&db_path, &db).unwrap();
        let loaded = load_sync_state_db(&db_path).unwrap().unwrap();
        assert_eq!(loaded, db);

        // Traversal path rejected
        assert!(load_sync_state_db(Path::new("../escape.cdsyncdb")).is_err());
        assert!(save_sync_state_db(Path::new("../escape.cdsyncdb"), &db).is_err());

        // Unsupported version rejected
        let bad_ver = tmp.join("bad_ver.cdsyncdb");
        let mut future_db = db.clone();
        future_db.version = 99;
        save_sync_state_db(&bad_ver, &future_db).unwrap();
        assert!(matches!(
            load_sync_state_db(&bad_ver),
            Err(CoreError::ParseError(_))
        ));

        // Corrupt JSON rejected
        let corrupt = tmp.join("corrupt.cdsyncdb");
        std::fs::write(&corrupt, b"{not json").unwrap();
        assert!(matches!(
            load_sync_state_db(&corrupt),
            Err(CoreError::ParseError(_))
        ));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
