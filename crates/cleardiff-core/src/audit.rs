//! Tamper-evident local operation audit log (`audit.jsonl`).
//!
//! Records write/destructive/license actions (timestamp, OS user, action, outcome, paths, summary)
//! with a SHA-256 hash chain (`prevHash` -> `entryHash`). Never logs file contents and never uploads.

use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::CoreResult;

const MAX_AUDIT_BYTES: u64 = 16 * 1024 * 1024;
const AUDIT_TAIL_SEEK_BYTES: u64 = 64 * 1024;
const GENESIS_HASH: &str = "0000000000000000000000000000000000000000000000000000000000000000";

static AUDIT_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AuditLogEntry {
    pub seq: u64,
    pub timestamp: String,
    pub os_user: String,
    pub action: String,
    pub outcome: String,
    pub targets: Vec<String>,
    pub detail: String,
    pub prev_hash: String,
    pub entry_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AuditVerifyReport {
    pub path: String,
    pub total_entries: usize,
    pub intact: bool,
    pub broken_at_seq: Option<u64>,
}

pub fn resolve_audit_log_path(workspace_dir: &Path, custom_path: Option<&str>) -> PathBuf {
    if let Some(custom) = custom_path.map(str::trim).filter(|s| !s.is_empty()) {
        let p = PathBuf::from(custom);
        if p.extension().is_some() {
            return p;
        }
        return p.join("audit.jsonl");
    }
    workspace_dir.join("logs").join("audit.jsonl")
}

fn current_os_user() -> String {
    std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "unknown".into())
}

fn compute_entry_hash(entry: &AuditLogEntry) -> String {
    let mut h = Sha256::new();
    h.update(entry.seq.to_string().as_bytes());
    h.update(b"|");
    h.update(entry.timestamp.as_bytes());
    h.update(b"|");
    h.update(entry.os_user.as_bytes());
    h.update(b"|");
    h.update(entry.action.as_bytes());
    h.update(b"|");
    h.update(entry.outcome.as_bytes());
    h.update(b"|");
    for t in &entry.targets {
        h.update(t.as_bytes());
        h.update(b"\x1f");
    }
    h.update(b"|");
    h.update(entry.detail.as_bytes());
    h.update(b"|");
    h.update(entry.prev_hash.as_bytes());
    let digest = h.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
    }
    hex
}

fn read_last_entry(path: &Path) -> Option<AuditLogEntry> {
    let mut f = File::open(path).ok()?;
    let file_len = f.metadata().ok()?.len();
    if file_len == 0 {
        return None;
    }
    let start_offset = file_len.saturating_sub(AUDIT_TAIL_SEEK_BYTES);
    if start_offset > 0 {
        f.seek(SeekFrom::Start(start_offset)).ok()?;
    }
    let mut buf = Vec::with_capacity((file_len - start_offset) as usize);
    f.take(AUDIT_TAIL_SEEK_BYTES + 1).read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    let last_line = text.lines().rev().find(|l| !l.trim().is_empty())?;
    serde_json::from_str::<AuditLogEntry>(last_line).ok()
}

pub fn append_audit_event(
    workspace_dir: &Path,
    custom_path: Option<&str>,
    action: &str,
    outcome: &str,
    targets: Vec<String>,
    detail: impl Into<String>,
) -> CoreResult<AuditLogEntry> {
    let _guard = match AUDIT_LOCK.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    let path = resolve_audit_log_path(workspace_dir, custom_path);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    // Rotate if audit log grows past 16 MB
    if let Ok(meta) = fs::metadata(&path) {
        if meta.len() >= MAX_AUDIT_BYTES {
            let rotated =
                path.with_extension(format!("jsonl.{}", Utc::now().format("%Y%m%d-%H%M%S")));
            let _ = fs::rename(&path, rotated);
        }
    }

    let (seq, prev_hash) = match read_last_entry(&path) {
        Some(prev) => (prev.seq.saturating_add(1), prev.entry_hash),
        None => (1, GENESIS_HASH.to_string()),
    };

    let clean_targets = targets
        .into_iter()
        .map(|s| s.replace(['\r', '\n'], " "))
        .take(32)
        .collect();
    let clean_detail = detail.into().replace(['\r', '\n'], " ");

    let mut entry = AuditLogEntry {
        seq,
        timestamp: Utc::now().to_rfc3339(),
        os_user: current_os_user(),
        action: action.to_string(),
        outcome: outcome.to_string(),
        targets: clean_targets,
        detail: clean_detail,
        prev_hash,
        entry_hash: String::new(),
    };
    entry.entry_hash = compute_entry_hash(&entry);

    let line = serde_json::to_string(&entry).unwrap_or_default();
    let mut f = OpenOptions::new().create(true).append(true).open(&path)?;
    writeln!(f, "{line}")?;
    Ok(entry)
}

pub fn read_recent_audit_entries(
    workspace_dir: &Path,
    custom_path: Option<&str>,
    limit: usize,
) -> Vec<AuditLogEntry> {
    let path = resolve_audit_log_path(workspace_dir, custom_path);
    let Ok(mut f) = File::open(&path) else {
        return Vec::new();
    };
    let cap = limit.max(1);
    let file_len = f.metadata().map(|m| m.len()).unwrap_or(0);
    // Tail-seek for large audit logs so UI queries don't parse up to 16 MB from offset 0.
    let tail_budget = (cap as u64).saturating_mul(2048).clamp(64 * 1024, 2 * 1024 * 1024);
    let seek_start = file_len.saturating_sub(tail_budget);
    let mut ring = std::collections::VecDeque::with_capacity(cap.min(512));
    if seek_start > 0 && f.seek(SeekFrom::Start(seek_start)).is_ok() {
        let mut br = BufReader::new(f);
        let mut discard = String::new();
        let _ = br.read_line(&mut discard); // drop partial first line
        for line in br.lines().map_while(Result::ok) {
            if line.trim().is_empty() {
                continue;
            }
            if let Ok(entry) = serde_json::from_str::<AuditLogEntry>(&line) {
                if ring.len() == cap {
                    ring.pop_front();
                }
                ring.push_back(entry);
            }
        }
    } else {
        for line in BufReader::new(f).lines().map_while(Result::ok) {
            if line.trim().is_empty() {
                continue;
            }
            if let Ok(entry) = serde_json::from_str::<AuditLogEntry>(&line) {
                if ring.len() == cap {
                    ring.pop_front();
                }
                ring.push_back(entry);
            }
        }
    }
    let mut entries: Vec<AuditLogEntry> = ring.into_iter().collect();
    entries.reverse();
    entries
}

pub fn verify_audit_log(workspace_dir: &Path, custom_path: Option<&str>) -> AuditVerifyReport {
    let path = resolve_audit_log_path(workspace_dir, custom_path);
    let display = crate::clean_display_path(&path);
    let Ok(f) = File::open(&path) else {
        return AuditVerifyReport {
            path: display,
            total_entries: 0,
            intact: true,
            broken_at_seq: None,
        };
    };
    let mut prev_hash = GENESIS_HASH.to_string();
    let mut count = 0usize;
    for line_res in BufReader::new(f).lines() {
        let Ok(line) = line_res else {
            return AuditVerifyReport {
                path: display,
                total_entries: count,
                intact: false,
                broken_at_seq: Some((count + 1) as u64),
            };
        };
        if line.trim().is_empty() {
            continue;
        }
        count += 1;
        let Ok(entry) = serde_json::from_str::<AuditLogEntry>(&line) else {
            return AuditVerifyReport {
                path: display,
                total_entries: count,
                intact: false,
                broken_at_seq: Some(count as u64),
            };
        };
        let expected = compute_entry_hash(&entry);
        if entry.prev_hash != prev_hash || entry.entry_hash != expected {
            return AuditVerifyReport {
                path: display,
                total_entries: count,
                intact: false,
                broken_at_seq: Some(entry.seq),
            };
        }
        prev_hash = entry.entry_hash;
    }
    AuditVerifyReport {
        path: display,
        total_entries: count,
        intact: true,
        broken_at_seq: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_chained_audit_log_verifies_and_detects_tampering() {
        let tmp = std::env::temp_dir().join(format!("cd-audit-test-{}", uuid::Uuid::new_v4()));
        append_audit_event(
            &tmp,
            None,
            "folder_sync",
            "ok",
            vec!["/a".into(), "/b".into()],
            "copied 3 files",
        )
        .unwrap();
        append_audit_event(
            &tmp,
            None,
            "license_activate",
            "ok",
            vec!["license.cdlic".into()],
            "ProLifetime",
        )
        .unwrap();

        let rep = verify_audit_log(&tmp, None);
        assert!(rep.intact);
        assert_eq!(rep.total_entries, 2);

        // Tamper with first entry detail
        let log_path = resolve_audit_log_path(&tmp, None);
        let raw = fs::read_to_string(&log_path).unwrap();
        fs::write(&log_path, raw.replace("copied 3 files", "copied 999 files")).unwrap();

        let broken = verify_audit_log(&tmp, None);
        assert!(!broken.intact);
        assert_eq!(broken.broken_at_seq, Some(1));

        let _ = fs::remove_dir_all(&tmp);
    }
}
