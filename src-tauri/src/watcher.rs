//! Active-tab filesystem watcher for external-change auto-refresh.
//!
//! Watches the active tab's file(s) and/or folder(s) via `notify`, debounces bursts
//! (400 ms quiet window, 1200 ms max coalesce), ignores `.git/` and editor temp
//! files, suppresses ClearDiff's own writes for 2.5 s, and emits
//! `cleardiff://external-change` to the active Tauri webview.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cleardiff_core::clean_display_path;
use cleardiff_git::parse_git_virtual_path;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde::Serialize;
use tauri::{AppHandle, Emitter};

pub const EXTERNAL_CHANGE_EVENT: &str = "cleardiff://external-change";

const DEBOUNCE_WINDOW: Duration = Duration::from_millis(400);
const MAX_COALESCE_WINDOW: Duration = Duration::from_millis(1200);
const SELF_WRITE_TTL: Duration = Duration::from_millis(2500);
const SELF_WRITE_PRUNE_TTL: Duration = Duration::from_secs(10);
const MAX_REPORTED_PATHS: usize = 64;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalChangePayload {
    pub tab_id: String,
    pub paths: Vec<String>,
}

#[derive(Debug, Clone)]
enum WatchTarget {
    File { norm: String, canon: Option<String> },
    Dir { norm: String, canon: Option<String> },
}

impl WatchTarget {
    fn matches(&self, ev_norm: &str, ev_canon: Option<&str>) -> bool {
        let eq_or_under = |target: &str, candidate: &str, is_dir: bool| -> bool {
            if candidate == target {
                return true;
            }
            if is_dir {
                if target.ends_with('/') {
                    return candidate.starts_with(target);
                }
                return candidate.len() > target.len()
                    && candidate.starts_with(target)
                    && candidate.as_bytes()[target.len()] == b'/';
            }
            false
        };
        match self {
            Self::File { norm, canon } => {
                eq_or_under(norm, ev_norm, false)
                    || canon
                        .as_deref()
                        .is_some_and(|c| eq_or_under(c, ev_norm, false))
                    || ev_canon.is_some_and(|ec| {
                        eq_or_under(norm, ec, false)
                            || canon.as_deref().is_some_and(|c| eq_or_under(c, ec, false))
                    })
            }
            Self::Dir { norm, canon } => {
                eq_or_under(norm, ev_norm, true)
                    || canon
                        .as_deref()
                        .is_some_and(|c| eq_or_under(c, ev_norm, true))
                    || ev_canon.is_some_and(|ec| {
                        eq_or_under(norm, ec, true)
                            || canon.as_deref().is_some_and(|c| eq_or_under(c, ec, true))
                    })
            }
        }
    }
}

#[derive(Default)]
struct SelfWriteLedger {
    files: HashMap<String, Instant>,
    dirs: HashMap<String, Instant>,
}

impl SelfWriteLedger {
    fn prune(&mut self, now: Instant) {
        self.files
            .retain(|_, ts| now.saturating_duration_since(*ts) < SELF_WRITE_PRUNE_TTL);
        self.dirs
            .retain(|_, ts| now.saturating_duration_since(*ts) < SELF_WRITE_PRUNE_TTL);
    }

    fn record_file(&mut self, path: &Path) {
        let now = Instant::now();
        self.prune(now);
        self.files.insert(normalize_cmp_path(path), now);
        if let Ok(canon) = std::fs::canonicalize(path) {
            self.files.insert(normalize_cmp_path(&canon), now);
        }
    }

    fn record_dir(&mut self, path: &Path) {
        let now = Instant::now();
        self.prune(now);
        self.dirs.insert(normalize_cmp_path(path), now);
        if let Ok(canon) = std::fs::canonicalize(path) {
            self.dirs.insert(normalize_cmp_path(&canon), now);
        }
    }

    fn is_suppressed(&self, ev_norm: &str, ev_canon: Option<&str>) -> bool {
        let now = Instant::now();
        let fresh = |ts: &Instant| now.saturating_duration_since(*ts) <= SELF_WRITE_TTL;
        if self.files.get(ev_norm).is_some_and(fresh) {
            return true;
        }
        if let Some(ec) = ev_canon {
            if self.files.get(ec).is_some_and(fresh) {
                return true;
            }
        }
        for (dir, ts) in &self.dirs {
            if !fresh(ts) {
                continue;
            }
            let under = |cand: &str| {
                cand == dir
                    || (cand.len() > dir.len()
                        && cand.starts_with(dir.as_str())
                        && (dir.ends_with('/') || cand.as_bytes()[dir.len()] == b'/'))
            };
            if under(ev_norm) || ev_canon.is_some_and(under) {
                return true;
            }
        }
        false
    }
}

struct ActiveWatch {
    _watcher: RecommendedWatcher,
    tab_id: String,
    watched_keys: Vec<String>,
}

/// Manages the single active-tab watcher and self-write suppression ledger.
pub struct WatcherManager {
    active: Mutex<Option<ActiveWatch>>,
    self_writes: Arc<Mutex<SelfWriteLedger>>,
}

impl Default for WatcherManager {
    fn default() -> Self {
        Self::new()
    }
}

impl WatcherManager {
    pub fn new() -> Self {
        Self {
            active: Mutex::new(None),
            self_writes: Arc::new(Mutex::new(SelfWriteLedger::default())),
        }
    }

    /// Marks a file path as recently written by ClearDiff so the watcher ignores the echo.
    pub fn mark_self_write(&self, path: &Path) {
        if let Ok(mut guard) = self.self_writes.lock() {
            guard.record_file(path);
        }
    }

    /// Marks a directory tree as recently written by ClearDiff (sync / merge / bulk ops).
    pub fn mark_self_write_dir(&self, dir: &Path) {
        if let Ok(mut guard) = self.self_writes.lock() {
            guard.record_dir(dir);
        }
    }

    /// Replaces the active watch set for `tab_id`. Passing empty `tab_id` or `paths` stops watching.
    pub fn watch_paths(
        &self,
        app: AppHandle,
        tab_id: String,
        raw_paths: Vec<String>,
    ) -> Result<(), String> {
        let mut targets: Vec<WatchTarget> = Vec::new();
        let mut watch_roots: Vec<(PathBuf, RecursiveMode)> = Vec::new();
        let mut seen_roots: HashSet<(String, bool)> = HashSet::new();
        let mut watched_keys: Vec<String> = Vec::new();

        if !tab_id.trim().is_empty() {
            for raw in raw_paths {
                let Some(path) = extract_local_watch_path(&raw) else {
                    continue;
                };
                if !path.exists() {
                    continue;
                }
                let norm = normalize_cmp_path(&path);
                let canon = std::fs::canonicalize(&path)
                    .ok()
                    .map(|p| normalize_cmp_path(&p));
                if path.is_dir() {
                    watched_keys.push(format!("d:{norm}"));
                    targets.push(WatchTarget::Dir {
                        norm: norm.clone(),
                        canon,
                    });
                    if seen_roots.insert((norm, true)) {
                        watch_roots.push((path, RecursiveMode::Recursive));
                    }
                } else {
                    watched_keys.push(format!("f:{norm}"));
                    targets.push(WatchTarget::File { norm, canon });
                    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                        let p_norm = normalize_cmp_path(parent);
                        if seen_roots.insert((p_norm, false)) {
                            watch_roots.push((parent.to_path_buf(), RecursiveMode::NonRecursive));
                        }
                    }
                }
            }
        }
        watched_keys.sort();
        watched_keys.dedup();

        let mut guard = self
            .active
            .lock()
            .map_err(|_| "watcher state lock poisoned".to_string())?;

        // Skip rebuilding if the exact same tab + watch set is already active.
        if let Some(existing) = guard.as_ref() {
            if existing.tab_id == tab_id && existing.watched_keys == watched_keys {
                return Ok(());
            }
        }

        // Drop previous watcher (closes channel & stops old debounce thread).
        *guard = None;

        if tab_id.trim().is_empty() || targets.is_empty() || watch_roots.is_empty() {
            return Ok(());
        }

        let (tx, rx) = mpsc::channel::<Vec<String>>();
        let self_writes = Arc::clone(&self.self_writes);
        let targets = Arc::new(targets);

        let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            let Ok(event) = res else {
                return;
            };
            if !is_relevant_event_kind(&event.kind) {
                return;
            }
            let mut matched: Vec<String> = Vec::new();
            let ledger = self_writes.lock().ok();
            for p in &event.paths {
                if should_ignore_path(p) {
                    continue;
                }
                let ev_norm = normalize_cmp_path(p);
                let ev_canon = std::fs::canonicalize(p)
                    .ok()
                    .map(|c| normalize_cmp_path(&c));
                if !targets
                    .iter()
                    .any(|t| t.matches(&ev_norm, ev_canon.as_deref()))
                {
                    continue;
                }
                if ledger
                    .as_ref()
                    .is_some_and(|l| l.is_suppressed(&ev_norm, ev_canon.as_deref()))
                {
                    continue;
                }
                matched.push(clean_display_path(p));
            }
            if !matched.is_empty() {
                let _ = tx.send(matched);
            }
        })
        .map_err(|e| format!("failed to create file watcher: {e}"))?;

        let mut any_registered = false;
        for (root, mode) in watch_roots {
            if watcher.watch(&root, mode).is_ok() {
                any_registered = true;
            }
        }
        if !any_registered {
            return Ok(());
        }

        let emit_tab_id = tab_id.clone();
        let _ = std::thread::Builder::new()
            .name("cleardiff-fs-watch".into())
            .spawn(move || {
                while let Ok(first) = rx.recv() {
                    let mut pending: BTreeSet<String> = first.into_iter().collect();
                    let burst_start = Instant::now();
                    loop {
                        match rx.recv_timeout(DEBOUNCE_WINDOW) {
                            Ok(more) => {
                                pending.extend(more);
                                if burst_start.elapsed() >= MAX_COALESCE_WINDOW {
                                    break;
                                }
                            }
                            Err(RecvTimeoutError::Timeout) => break,
                            Err(RecvTimeoutError::Disconnected) => return,
                        }
                    }
                    let paths: Vec<String> =
                        pending.into_iter().take(MAX_REPORTED_PATHS).collect();
                    if !paths.is_empty() {
                        let _ = app.emit(
                            EXTERNAL_CHANGE_EVENT,
                            ExternalChangePayload {
                                tab_id: emit_tab_id.clone(),
                                paths,
                            },
                        );
                    }
                }
            });

        *guard = Some(ActiveWatch {
            _watcher: watcher,
            tab_id,
            watched_keys,
        });
        Ok(())
    }
}

pub fn normalize_cmp_path(path: &Path) -> String {
    let cleaned = clean_display_path(path).replace('\\', "/");
    let trimmed = if cleaned.len() > 1 && !(cleaned.len() == 3 && cleaned.ends_with(":/")) {
        cleaned.trim_end_matches('/').to_string()
    } else {
        cleaned
    };
    if cfg!(any(target_os = "windows", target_os = "macos")) {
        trimmed.to_lowercase()
    } else {
        trimmed
    }
}

fn extract_local_watch_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty()
        || trimmed.starts_with("demo://")
        || parse_git_virtual_path(trimmed).is_some()
    {
        return None;
    }
    if let Some((archive, _inner)) = trimmed.split_once("!/") {
        let p = PathBuf::from(archive.trim());
        return (!p.as_os_str().is_empty()).then_some(p);
    }
    Some(PathBuf::from(trimmed))
}

fn is_relevant_event_kind(kind: &EventKind) -> bool {
    matches!(
        kind,
        EventKind::Modify(_) | EventKind::Create(_) | EventKind::Remove(_) | EventKind::Any
    )
}

pub fn should_ignore_path(path: &Path) -> bool {
    for comp in path.components() {
        if let Component::Normal(name) = comp {
            if let Some(s) = name.to_str() {
                if s.eq_ignore_ascii_case(".git") {
                    return true;
                }
            }
        }
    }
    if let Some(file_name) = path.file_name().and_then(|n| n.to_str()) {
        let lower = file_name.to_ascii_lowercase();
        if lower == ".ds_store"
            || lower == "thumbs.db"
            || lower == "desktop.ini"
            || lower.starts_with("~$")
            || lower.ends_with(".tmp")
            || lower.ends_with(".swp")
            || lower.ends_with(".swx")
            || lower.ends_with('~')
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_git_and_temp_files() {
        assert!(should_ignore_path(Path::new("/repo/.git/index")));
        assert!(should_ignore_path(Path::new("/repo/.git/objects/ab/cd")));
        assert!(should_ignore_path(Path::new("/dir/.DS_Store")));
        assert!(should_ignore_path(Path::new("/dir/foo.tmp")));
        assert!(should_ignore_path(Path::new("/dir/~$report.xlsx")));
        assert!(!should_ignore_path(Path::new("/repo/src/main.rs")));
        assert!(!should_ignore_path(Path::new("/repo/.gitignore")));
    }

    #[test]
    fn extracts_only_local_paths() {
        assert!(extract_local_watch_path("").is_none());
        assert!(extract_local_watch_path("demo://text/a.ts").is_none());
        assert!(extract_local_watch_path("git::/repo::HEAD::src/a.rs").is_none());
        assert_eq!(
            extract_local_watch_path("/tmp/bundle.zip!/inner/a.txt"),
            Some(PathBuf::from("/tmp/bundle.zip"))
        );
        assert_eq!(
            extract_local_watch_path("/tmp/a.txt"),
            Some(PathBuf::from("/tmp/a.txt"))
        );
    }

    #[test]
    fn target_matching_separates_file_and_dir() {
        let file_t = WatchTarget::File {
            norm: normalize_cmp_path(Path::new("/work/a.txt")),
            canon: None,
        };
        assert!(file_t.matches(&normalize_cmp_path(Path::new("/work/a.txt")), None));
        assert!(!file_t.matches(&normalize_cmp_path(Path::new("/work/a.txt.bak")), None));
        assert!(!file_t.matches(&normalize_cmp_path(Path::new("/work/b.txt")), None));

        let dir_t = WatchTarget::Dir {
            norm: normalize_cmp_path(Path::new("/work/proj")),
            canon: None,
        };
        assert!(dir_t.matches(&normalize_cmp_path(Path::new("/work/proj/src/lib.rs")), None));
        assert!(!dir_t.matches(&normalize_cmp_path(Path::new("/work/proj2/src/lib.rs")), None));
    }

    #[test]
    fn self_write_suppresses_recent_writes() {
        let mut ledger = SelfWriteLedger::default();
        let p = Path::new("/work/demo/file.txt");
        ledger.record_file(p);
        assert!(ledger.is_suppressed(&normalize_cmp_path(p), None));
        assert!(!ledger.is_suppressed(&normalize_cmp_path(Path::new("/work/demo/other.txt")), None));

        let d = Path::new("/work/sync");
        ledger.record_dir(d);
        assert!(ledger.is_suppressed(&normalize_cmp_path(Path::new("/work/sync/sub/a.txt")), None));
        assert!(!ledger.is_suppressed(&normalize_cmp_path(Path::new("/work/sync2/a.txt")), None));
    }
}
