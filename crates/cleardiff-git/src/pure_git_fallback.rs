//! Pure-Rust read-only `.git/` fallback engine (requires zero external `git` binary).
//!
//! Activated automatically when spawning `git` fails with `PermissionDenied` (for example inside
//! an OS application sandbox) or `NotFound` (when Git is not installed on the host).

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use cleardiff_core::encoding::MAX_TEXT_FILE_BYTES;
use cleardiff_core::{clean_display_path, validate_path, CoreError, CoreResult};
use flate2::read::ZlibDecoder;
use serde::{Deserialize, Serialize};

use crate::repo::{resolve_confined_worktree_path, validate_git_ref, validate_rel_path};
use crate::{GitCommitInfo, GitRepoInfo, GIT_EMPTY_TREE_SHA, REF_INDEX, REF_WORKING_TREE};

const MAX_REF_FILE_BYTES: u64 = 16 * 1024;
const MAX_PACKED_REFS_BYTES: u64 = 16 * 1024 * 1024;
const MAX_INDEX_BYTES: u64 = 64 * 1024 * 1024;
const MAX_INDEX_ENTRIES: usize = 500_000;
const MAX_REF_SCAN_DEPTH: usize = 16;
const MAX_FALLBACK_COMMITS: usize = 40;
const MAX_TAG_PEEL_DEPTH: usize = 8;

/// One parsed entry from `.git/index` (format version 2 or 3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitIndexEntry {
    pub path: String,
    pub sha1: String,
    pub mode: u32,
    pub file_size: u32,
    /// Conflict stage: `0` = normal, `1` = base, `2` = ours, `3` = theirs.
    pub stage: u8,
}

/// Returns `true` when `err` indicates that the external `git` executable could not be spawned
/// because it is missing (`NotFound`) or blocked by an OS sandbox (`PermissionDenied`).
pub(crate) fn is_git_unavailable_err(err: &CoreError) -> bool {
    match err {
        CoreError::NotFound(msg) => msg == crate::repo::GIT_BIN_NOT_FOUND_MSG,
        CoreError::Io(io_err) => matches!(
            io_err.kind(),
            std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
        ),
        _ => false,
    }
}

fn read_bytes_bounded(path: &Path, max_bytes: u64) -> CoreResult<Vec<u8>> {
    let mut file = File::open(path)?;
    let mut buf = Vec::new();
    file.by_ref()
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)?;
    if buf.len() as u64 > max_bytes {
        return Err(CoreError::FileTooLarge(format!(
            "{} 超过内置读取安全上限 / File exceeds built-in reader safety limit",
            clean_display_path(path)
        )));
    }
    Ok(buf)
}

fn read_text_bounded(path: &Path, max_bytes: u64) -> CoreResult<String> {
    let raw = read_bytes_bounded(path, max_bytes)?;
    Ok(String::from_utf8_lossy(&raw).into_owned())
}

fn is_valid_sha1_hex(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn bytes_to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Walks upward from `path` to locate the Git worktree root, `.git` directory (following
/// worktree / submodule `gitdir:` pointer files), and shared common directory (`commondir`).
///
/// Returns `(worktree_root, git_dir, common_dir)`.
pub fn resolve_git_dir(path: &Path) -> CoreResult<(PathBuf, PathBuf, PathBuf)> {
    validate_path(path)?;
    let start = if path.is_file() {
        path.parent().unwrap_or(path)
    } else {
        path
    };
    if !start.exists() {
        return Err(CoreError::NotFound(clean_display_path(path)));
    }
    let start_canon = fs::canonicalize(start).unwrap_or_else(|_| start.to_path_buf());
    let mut current = Some(start_canon.as_path());

    while let Some(dir) = current {
        let dot_git = dir.join(".git");
        if dot_git.is_dir() {
            let git_dir = fs::canonicalize(&dot_git).unwrap_or(dot_git);
            let common_dir = resolve_common_dir(&git_dir);
            return Ok((
                PathBuf::from(clean_display_path(dir)),
                PathBuf::from(clean_display_path(&git_dir)),
                PathBuf::from(clean_display_path(&common_dir)),
            ));
        }
        if dot_git.is_file() {
            let text = read_text_bounded(&dot_git, MAX_REF_FILE_BYTES)?;
            let first = text.lines().next().unwrap_or("").trim();
            if let Some(target_raw) = first.strip_prefix("gitdir:") {
                let target_str = target_raw.trim();
                if target_str.is_empty() {
                    return Err(CoreError::ParseError(
                        "无效的 .git 指针文件（缺少 gitdir 目标）/ Invalid .git pointer file"
                            .to_string(),
                    ));
                }
                let target_path = Path::new(target_str);
                let resolved = if target_path.is_absolute() {
                    target_path.to_path_buf()
                } else {
                    dir.join(target_path)
                };
                if !resolved.is_dir() {
                    return Err(CoreError::NotFound(format!(
                        ".git 指向的目录不存在 / .git pointer target not found: {}",
                        clean_display_path(&resolved)
                    )));
                }
                let git_dir = fs::canonicalize(&resolved).unwrap_or(resolved);
                let common_dir = resolve_common_dir(&git_dir);
                return Ok((
                    PathBuf::from(clean_display_path(dir)),
                    PathBuf::from(clean_display_path(&git_dir)),
                    PathBuf::from(clean_display_path(&common_dir)),
                ));
            }
        }
        current = dir.parent();
    }

    Err(CoreError::InvalidInput(format!(
        "不是有效的 Git 仓库 / Not a Git repository: {}",
        clean_display_path(start)
    )))
}

fn resolve_common_dir(git_dir: &Path) -> PathBuf {
    let commondir_file = git_dir.join("commondir");
    if let Ok(text) = read_text_bounded(&commondir_file, MAX_REF_FILE_BYTES) {
        let rel = text.lines().next().unwrap_or("").trim();
        if !rel.is_empty() {
            let p = Path::new(rel);
            let joined = if p.is_absolute() {
                p.to_path_buf()
            } else {
                git_dir.join(p)
            };
            if joined.is_dir() {
                return fs::canonicalize(&joined).unwrap_or(joined);
            }
        }
    }
    git_dir.to_path_buf()
}

fn collect_packed_refs(common_dir: &Path) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let packed = common_dir.join("packed-refs");
    let Ok(text) = read_text_bounded(&packed, MAX_PACKED_REFS_BYTES) else {
        return map;
    };
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('^') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(sha) = parts.next() else {
            continue;
        };
        let Some(refname) = parts.next() else {
            continue;
        };
        if is_valid_sha1_hex(sha) {
            map.insert(refname.to_string(), sha.to_ascii_lowercase());
        }
    }
    map
}

fn scan_loose_refs_dir(
    base_dir: &Path,
    prefix: &str,
    depth: usize,
    out: &mut HashMap<String, String>,
) {
    if depth > MAX_REF_SCAN_DEPTH {
        return;
    }
    let Ok(entries) = fs::read_dir(base_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let full_ref = format!("{prefix}/{name}");
        if ft.is_dir() {
            scan_loose_refs_dir(&entry.path(), &full_ref, depth + 1, out);
        } else if ft.is_file() {
            if let Ok(text) = read_text_bounded(&entry.path(), MAX_REF_FILE_BYTES) {
                let first = text.lines().next().unwrap_or("").trim();
                if is_valid_sha1_hex(first) {
                    out.insert(full_ref, first.to_ascii_lowercase());
                } else if let Some(sym) = first.strip_prefix("ref:") {
                    let target = sym.trim();
                    if !target.is_empty() {
                        out.insert(full_ref, format!("ref:{target}"));
                    }
                }
            }
        }
    }
}

fn collect_all_refs(common_dir: &Path) -> HashMap<String, String> {
    let mut refs = collect_packed_refs(common_dir);
    let refs_root = common_dir.join("refs");
    for sub in ["heads", "remotes", "tags"] {
        let dir = refs_root.join(sub);
        if dir.is_dir() {
            scan_loose_refs_dir(&dir, &format!("refs/{sub}"), 0, &mut refs);
        }
    }
    refs
}

fn resolve_ref_value(refs: &HashMap<String, String>, name: &str) -> Option<String> {
    let mut current = name.to_string();
    for _ in 0..8 {
        let val = refs.get(&current)?;
        if let Some(target) = val.strip_prefix("ref:") {
            current = target.trim().to_string();
        } else if is_valid_sha1_hex(val) {
            return Some(val.clone());
        } else {
            return None;
        }
    }
    None
}

fn read_head_ref_and_sha(
    git_dir: &Path,
    refs: &HashMap<String, String>,
) -> (String, Option<String>) {
    let head_path = git_dir.join("HEAD");
    let Ok(text) = read_text_bounded(&head_path, MAX_REF_FILE_BYTES) else {
        return ("HEAD".to_string(), None);
    };
    let first = text.lines().next().unwrap_or("").trim();
    if let Some(sym) = first.strip_prefix("ref:") {
        let target = sym.trim();
        let branch = target
            .strip_prefix("refs/heads/")
            .unwrap_or(target)
            .to_string();
        let sha = resolve_ref_value(refs, target);
        (branch, sha)
    } else if is_valid_sha1_hex(first) {
        let lower = first.to_ascii_lowercase();
        let label = format!("HEAD ({})", &lower[..7]);
        (label, Some(lower))
    } else {
        ("HEAD".to_string(), None)
    }
}

/// Decompresses a loose Git object from `<common_dir>/objects/xx/yyyy...` via zlib and returns
/// `(object_type, payload_bytes)`.
pub fn read_loose_object(common_dir: &Path, sha: &str) -> CoreResult<(String, Vec<u8>)> {
    let trimmed = sha.trim().to_ascii_lowercase();
    if !is_valid_sha1_hex(&trimmed) {
        return Err(CoreError::InvalidInput(format!(
            "非法的 Git 对象哈希 / Invalid Git object SHA: {sha}"
        )));
    }
    let obj_path = common_dir
        .join("objects")
        .join(&trimmed[0..2])
        .join(&trimmed[2..]);
    if !obj_path.is_file() {
        return Err(CoreError::NotFound(format!(
            "未找到松散 Git 对象（可能已打包在 packfile 中）/ Loose Git object not found: {trimmed}"
        )));
    }
    let file = File::open(&obj_path)?;
    let mut decoder = ZlibDecoder::new(file);
    let max_obj = MAX_TEXT_FILE_BYTES.saturating_add(1024);
    let mut decompressed = Vec::new();
    decoder
        .by_ref()
        .take(max_obj.saturating_add(1))
        .read_to_end(&mut decompressed)?;
    if decompressed.len() as u64 > max_obj {
        return Err(CoreError::FileTooLarge(format!(
            "Git 对象 {trimmed} 超过大小上限 / Git object exceeds size limit"
        )));
    }
    let Some(nul_pos) = decompressed.iter().position(|&b| b == 0) else {
        return Err(CoreError::ParseError(format!(
            "损坏的 Git 对象头 / Malformed Git object header: {trimmed}"
        )));
    };
    let header = std::str::from_utf8(&decompressed[..nul_pos]).map_err(|_| {
        CoreError::ParseError(format!("非 UTF-8 Git 对象头 / Invalid UTF-8 object header: {trimmed}"))
    })?;
    let (obj_type, size_str) = header.split_once(' ').ok_or_else(|| {
        CoreError::ParseError(format!("损坏的 Git 对象头 / Malformed Git object header: {trimmed}"))
    })?;
    let expected_size = size_str.parse::<usize>().map_err(|_| {
        CoreError::ParseError(format!("损坏的 Git 对象长度 / Invalid Git object size: {trimmed}"))
    })?;
    let body = &decompressed[nul_pos + 1..];
    if body.len() != expected_size {
        return Err(CoreError::ParseError(format!(
            "Git 对象长度校验失败 / Git object size mismatch for {trimmed}"
        )));
    }
    Ok((obj_type.to_string(), body.to_vec()))
}

struct ParsedCommit {
    tree_sha: String,
    first_parent: Option<String>,
    info: GitCommitInfo,
}

fn format_git_identity_date(unix_secs: i64, tz_str: &str) -> String {
    let Some(utc) = chrono::DateTime::from_timestamp(unix_secs, 0) else {
        return String::new();
    };
    let trimmed = tz_str.trim();
    if trimmed.len() == 5 && trimmed.is_ascii() {
        let sign = match trimmed.as_bytes()[0] {
            b'+' => Some(1),
            b'-' => Some(-1),
            _ => None,
        };
        if let (Some(s), Ok(h), Ok(m)) = (
            sign,
            trimmed[1..3].parse::<i32>(),
            trimmed[3..5].parse::<i32>(),
        ) {
            if h <= 23 && m <= 59 {
                if let Some(offset) = chrono::FixedOffset::east_opt(s * (h * 3600 + m * 60)) {
                    return utc
                        .with_timezone(&offset)
                        .format("%Y-%m-%d %H:%M")
                        .to_string();
                }
            }
        }
    }
    utc.format("%Y-%m-%d %H:%M").to_string()
}

fn parse_author_line(line: &str) -> (String, String) {
    let trimmed = line.trim();
    let Some(lt) = trimmed.find('<') else {
        return (trimmed.to_string(), String::new());
    };
    let author = trimmed[..lt].trim().to_string();
    let Some(gt_rel) = trimmed[lt..].find('>') else {
        return (author, String::new());
    };
    let after_email = trimmed[lt + gt_rel + 1..].trim();
    let mut parts = after_email.split_whitespace();
    let ts = parts.next().and_then(|s| s.parse::<i64>().ok());
    let tz = parts.next().unwrap_or("+0000");
    let date = ts
        .map(|secs| format_git_identity_date(secs, tz))
        .unwrap_or_default();
    (author, date)
}

fn parse_commit_object(sha: &str, body: &[u8]) -> Option<ParsedCommit> {
    let text = String::from_utf8_lossy(body);
    let (headers_part, msg_part) = text.split_once("\n\n").unwrap_or((text.as_ref(), ""));
    let mut tree_sha = String::new();
    let mut first_parent: Option<String> = None;
    let mut author = String::new();
    let mut date = String::new();

    for line in headers_part.lines() {
        if let Some(t) = line.strip_prefix("tree ") {
            let trimmed = t.trim();
            if is_valid_sha1_hex(trimmed) {
                tree_sha = trimmed.to_ascii_lowercase();
            }
        } else if let Some(p) = line.strip_prefix("parent ") {
            if first_parent.is_none() {
                let trimmed = p.trim();
                if is_valid_sha1_hex(trimmed) {
                    first_parent = Some(trimmed.to_ascii_lowercase());
                }
            }
        } else if let Some(a) = line.strip_prefix("author ") {
            let (parsed_author, parsed_date) = parse_author_line(a);
            author = parsed_author;
            date = parsed_date;
        }
    }
    if tree_sha.is_empty() {
        return None;
    }
    let subject = msg_part
        .lines()
        .next()
        .unwrap_or("")
        .trim_matches(['\r', '\n'])
        .to_string();
    let short_hash = sha.chars().take(7).collect();
    Some(ParsedCommit {
        tree_sha,
        first_parent,
        info: GitCommitInfo {
            hash: sha.to_string(),
            short_hash,
            author,
            date,
            subject,
        },
    })
}

fn peel_to_commit(common_dir: &Path, start_sha: &str) -> CoreResult<ParsedCommit> {
    let mut cur = start_sha.to_ascii_lowercase();
    for _ in 0..MAX_TAG_PEEL_DEPTH {
        let (obj_type, body) = read_loose_object(common_dir, &cur)?;
        match obj_type.as_str() {
            "commit" => {
                return parse_commit_object(&cur, &body).ok_or_else(|| {
                    CoreError::ParseError(format!(
                        "无法解析提交对象 / Failed to parse commit object: {cur}"
                    ))
                });
            }
            "tag" => {
                let text = String::from_utf8_lossy(&body);
                let target = text
                    .lines()
                    .find_map(|l| l.strip_prefix("object "))
                    .map(str::trim)
                    .filter(|s| is_valid_sha1_hex(s));
                match target {
                    Some(next) => cur = next.to_ascii_lowercase(),
                    None => {
                        return Err(CoreError::ParseError(format!(
                            "损坏的标签对象 / Malformed tag object: {cur}"
                        )))
                    }
                }
            }
            other => {
                return Err(CoreError::InvalidInput(format!(
                    "对象 {cur} 类型为 {other} 而非提交 / Object is {other}, not a commit"
                )));
            }
        }
    }
    Err(CoreError::ParseError(
        "标签嵌套过深 / Tag indirection depth exceeded".to_string(),
    ))
}

struct TreeEntry {
    mode: String,
    name: String,
    sha: String,
}

fn parse_tree_entries(body: &[u8]) -> Vec<TreeEntry> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < body.len() {
        let Some(space_rel) = body[pos..].iter().position(|&b| b == b' ') else {
            break;
        };
        let mode_end = pos + space_rel;
        let mode = String::from_utf8_lossy(&body[pos..mode_end]).into_owned();
        let name_start = mode_end + 1;
        let Some(nul_rel) = body[name_start..].iter().position(|&b| b == 0) else {
            break;
        };
        let name_end = name_start + nul_rel;
        let name = String::from_utf8_lossy(&body[name_start..name_end]).into_owned();
        let sha_start = name_end + 1;
        let Some(sha_bytes) = body.get(sha_start..sha_start + 20) else {
            break;
        };
        out.push(TreeEntry {
            mode,
            name,
            sha: bytes_to_hex(sha_bytes),
        });
        pos = sha_start + 20;
    }
    out
}

/// Parses `.git/index` binary format (version 2 and version 3) into structured entries.
pub fn parse_git_index(raw: &[u8]) -> CoreResult<Vec<GitIndexEntry>> {
    if raw.len() < 12 || &raw[0..4] != b"DIRC" {
        return Err(CoreError::ParseError(
            "无效的 .git/index 文件头 / Invalid .git/index signature (expected DIRC)".to_string(),
        ));
    }
    let version = u32::from_be_bytes([raw[4], raw[5], raw[6], raw[7]]);
    if version != 2 && version != 3 {
        return Err(CoreError::ParseError(format!(
            "不支持的 .git/index 版本 {version}（仅支持 v2/v3）/ Unsupported .git/index version {version}"
        )));
    }
    let count = u32::from_be_bytes([raw[8], raw[9], raw[10], raw[11]]) as usize;
    if count > MAX_INDEX_ENTRIES {
        return Err(CoreError::FileTooLarge(format!(
            ".git/index 条目数 ({count}) 超过安全上限 {MAX_INDEX_ENTRIES}"
        )));
    }

    let mut entries = Vec::with_capacity(count.min(4096));
    let mut pos = 12usize;
    for _ in 0..count {
        let entry_start = pos;
        // Minimum fixed header per entry: 40 bytes stat + 20 bytes SHA-1 + 2 bytes flags = 62 bytes.
        if pos.saturating_add(62) > raw.len() {
            return Err(CoreError::ParseError(
                "截断的 .git/index 条目 / Truncated .git/index entry".to_string(),
            ));
        }
        let mode = u32::from_be_bytes([raw[pos + 24], raw[pos + 25], raw[pos + 26], raw[pos + 27]]);
        let file_size =
            u32::from_be_bytes([raw[pos + 36], raw[pos + 37], raw[pos + 38], raw[pos + 39]]);
        let sha1 = bytes_to_hex(&raw[pos + 40..pos + 60]);
        let flags = u16::from_be_bytes([raw[pos + 60], raw[pos + 61]]);
        let stage = ((flags >> 12) & 0x3) as u8;
        let extended = (flags & 0x4000) != 0;
        let name_len = usize::from(flags & 0x0FFF);
        pos += 62;

        if version >= 3 && extended {
            if pos.saturating_add(2) > raw.len() {
                return Err(CoreError::ParseError(
                    "截断的 .git/index v3 扩展标志 / Truncated .git/index v3 extended flags"
                        .to_string(),
                ));
            }
            pos += 2;
        }

        let name_end = if name_len < 0x0FFF {
            let candidate = pos.saturating_add(name_len);
            if candidate >= raw.len() {
                return Err(CoreError::ParseError(
                    "截断的 .git/index 路径名 / Truncated .git/index entry path".to_string(),
                ));
            }
            candidate
        } else {
            let rel_nul = raw[pos..]
                .iter()
                .position(|&b| b == 0)
                .ok_or_else(|| {
                    CoreError::ParseError(
                        "缺少 .git/index 路径终止符 / Missing NUL terminator in .git/index entry"
                            .to_string(),
                    )
                })?;
            pos + rel_nul
        };

        let path = String::from_utf8_lossy(&raw[pos..name_end]).into_owned();
        entries.push(GitIndexEntry {
            path,
            sha1,
            mode,
            file_size,
            stage,
        });

        // Entry length including 1..=8 NUL padding bytes is rounded up to a multiple of 8 bytes.
        let unpadded = name_end - entry_start;
        let padded = (unpadded + 8) & !7;
        pos = entry_start.saturating_add(padded);
        if pos > raw.len() {
            return Err(CoreError::ParseError(
                ".git/index 条目填充越界 / .git/index entry padding out of bounds".to_string(),
            ));
        }
    }
    Ok(entries)
}

fn read_index_entries(git_dir: &Path) -> Vec<GitIndexEntry> {
    let index_path = git_dir.join("index");
    let Ok(raw) = read_bytes_bounded(&index_path, MAX_INDEX_BYTES) else {
        return Vec::new();
    };
    parse_git_index(&raw).unwrap_or_default()
}

fn detect_dirty_and_conflicts(worktree_root: &Path, entries: &[GitIndexEntry]) -> (bool, Vec<String>) {
    let mut conflicts = Vec::new();
    let mut seen_conflicts = HashSet::new();
    let mut dirty = false;

    for entry in entries {
        if entry.stage > 0 {
            dirty = true;
            if seen_conflicts.insert(entry.path.clone()) {
                conflicts.push(entry.path.clone());
            }
            continue;
        }
        // Quick stat check on regular files (mode 0100644 / 0100755)
        if !dirty && (entry.mode & 0o170000) == 0o100000 {
            if let Ok(norm) = validate_rel_path(&entry.path) {
                if let Ok(full) = resolve_confined_worktree_path(worktree_root, &norm) {
                    match fs::symlink_metadata(&full) {
                        Ok(meta) if meta.is_file() => {
                            if meta.len() != u64::from(entry.file_size) {
                                dirty = true;
                            }
                        }
                        _ => dirty = true,
                    }
                }
            }
        }
    }
    (dirty, conflicts)
}

/// Pure-Rust fallback for [`crate::inspect_git_repo`] that reads `.git/` metadata directly from
/// disk without spawning an external `git` process.
pub fn inspect_repo_fallback(path: &Path) -> CoreResult<GitRepoInfo> {
    let (worktree_root, git_dir, common_dir) = resolve_git_dir(path)?;
    let refs = collect_all_refs(&common_dir);
    let (current_branch, head_sha) = read_head_ref_and_sha(&git_dir, &refs);
    let head_short_sha = head_sha
        .as_deref()
        .map(|s| s.chars().take(7).collect())
        .unwrap_or_default();

    let mut local_branches: Vec<String> = refs
        .keys()
        .filter_map(|k| k.strip_prefix("refs/heads/").map(String::from))
        .collect();
    local_branches.sort();

    let mut remote_branches: Vec<String> = refs
        .keys()
        .filter_map(|k| k.strip_prefix("refs/remotes/").map(String::from))
        .filter(|short| !short.ends_with("/HEAD") && short != "origin")
        .collect();
    remote_branches.sort();

    let mut tags: Vec<String> = refs
        .keys()
        .filter_map(|k| k.strip_prefix("refs/tags/").map(String::from))
        .collect();
    tags.sort();

    // Walk up to 40 first-parent loose commits from HEAD.
    let mut commits = Vec::new();
    let mut visited = HashSet::new();
    let mut cur_sha = head_sha;
    while let Some(sha) = cur_sha {
        if commits.len() >= MAX_FALLBACK_COMMITS || !visited.insert(sha.clone()) {
            break;
        }
        let Ok(parsed) = peel_to_commit(&common_dir, &sha) else {
            break;
        };
        commits.push(parsed.info);
        cur_sha = parsed.first_parent;
    }

    let index_entries = read_index_entries(&git_dir);
    let (is_dirty, conflict_files) = detect_dirty_and_conflicts(&worktree_root, &index_entries);

    Ok(GitRepoInfo {
        repo_root: clean_display_path(&worktree_root),
        current_branch,
        head_short_sha,
        is_dirty,
        local_branches,
        remote_branches,
        tags,
        commits,
        stashes: Vec::new(),
        conflict_files,
    })
}

fn resolve_ref_to_commit_sha(
    git_dir: &Path,
    common_dir: &Path,
    refs: &HashMap<String, String>,
    git_ref: &str,
) -> CoreResult<String> {
    // Support trailing `^` parent suffixes (e.g. `HEAD^`, `<sha>^`, `main^^`).
    let mut base_ref = git_ref;
    let mut parent_steps = 0usize;
    while let Some(stripped) = base_ref.strip_suffix('^') {
        base_ref = stripped;
        parent_steps += 1;
        if parent_steps > 32 {
            return Err(CoreError::InvalidInput(format!(
                "无效的 Git 引用 / Invalid Git ref: {git_ref}"
            )));
        }
    }

    let resolved = if base_ref == "HEAD" {
        let (_, head_sha) = read_head_ref_and_sha(git_dir, refs);
        head_sha
    } else if is_valid_sha1_hex(base_ref) {
        Some(base_ref.to_ascii_lowercase())
    } else {
        resolve_ref_value(refs, base_ref)
            .or_else(|| resolve_ref_value(refs, &format!("refs/heads/{base_ref}")))
            .or_else(|| resolve_ref_value(refs, &format!("refs/tags/{base_ref}")))
            .or_else(|| resolve_ref_value(refs, &format!("refs/remotes/{base_ref}")))
    };

    let mut sha = resolved.ok_or_else(|| {
        CoreError::NotFound(format!("无效的 Git 引用 / Invalid Git ref: {git_ref}"))
    })?;

    for _ in 0..parent_steps {
        let commit = peel_to_commit(common_dir, &sha)?;
        sha = commit.first_parent.ok_or_else(|| {
            CoreError::NotFound(format!(
                "提交没有父提交 / Commit has no parent: {git_ref}"
            ))
        })?;
    }
    Ok(sha)
}

fn find_blob_in_tree(common_dir: &Path, root_tree_sha: &str, norm_rel: &str) -> CoreResult<Option<String>> {
    let mut cur_tree_sha = root_tree_sha.to_string();
    let segments: Vec<&str> = norm_rel.split('/').collect();
    for (idx, seg) in segments.iter().enumerate() {
        let (obj_type, body) = read_loose_object(common_dir, &cur_tree_sha)?;
        if obj_type != "tree" {
            return Ok(None);
        }
        let entries = parse_tree_entries(&body);
        let Some(found) = entries.into_iter().find(|e| e.name == *seg) else {
            return Ok(None);
        };
        let is_last = idx + 1 == segments.len();
        if is_last {
            return Ok(if found.mode == "40000" || found.mode == "040000" {
                None
            } else {
                Some(found.sha)
            });
        }
        if found.mode != "40000" && found.mode != "040000" {
            return Ok(None);
        }
        cur_tree_sha = found.sha;
    }
    Ok(None)
}

/// Pure-Rust fallback for reading raw file bytes from `WORKING_TREE`, `INDEX`, or any loose-object
/// branch/tag/commit ref without spawning an external `git` process.
///
/// Returns `Ok(Vec::new())` cleanly when the ref is valid but the file does not exist in that tree.
pub fn read_blob_fallback(
    repo_root: &Path,
    git_ref: &str,
    rel_path: &str,
) -> CoreResult<Vec<u8>> {
    let (worktree_root, git_dir, common_dir) = resolve_git_dir(repo_root)?;
    let valid_ref = validate_git_ref(git_ref)?;
    let norm_rel = validate_rel_path(rel_path)?;

    if valid_ref == REF_WORKING_TREE {
        let disk_path = resolve_confined_worktree_path(&worktree_root, &norm_rel)?;
        if !disk_path.is_file() {
            return Ok(Vec::new());
        }
        return read_bytes_bounded(&disk_path, MAX_TEXT_FILE_BYTES);
    }

    if valid_ref == GIT_EMPTY_TREE_SHA {
        return Ok(Vec::new());
    }

    if valid_ref == REF_INDEX {
        let entries = read_index_entries(&git_dir);
        let Some(entry) = entries
            .iter()
            .find(|e| e.stage == 0 && e.path == norm_rel)
        else {
            return Ok(Vec::new());
        };
        let (obj_type, body) = read_loose_object(&common_dir, &entry.sha1)?;
        if obj_type != "blob" {
            return Ok(Vec::new());
        }
        return Ok(body);
    }

    let refs = collect_all_refs(&common_dir);
    let commit_sha = resolve_ref_to_commit_sha(&git_dir, &common_dir, &refs, valid_ref)?;
    let commit = peel_to_commit(&common_dir, &commit_sha)?;
    let Some(blob_sha) = find_blob_in_tree(&common_dir, &commit.tree_sha, &norm_rel)? else {
        return Ok(Vec::new());
    };
    let (obj_type, body) = read_loose_object(&common_dir, &blob_sha)?;
    if obj_type != "blob" {
        return Ok(Vec::new());
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::ZlibEncoder;
    use flate2::Compression;
    use std::io::Write as _;

    fn write_loose_obj(common_dir: &Path, sha_hex: &str, obj_type: &str, body: &[u8]) {
        let dir = common_dir.join("objects").join(&sha_hex[0..2]);
        fs::create_dir_all(&dir).unwrap();
        let mut raw = format!("{obj_type} {}\0", body.len()).into_bytes();
        raw.extend_from_slice(body);
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&raw).unwrap();
        let compressed = enc.finish().unwrap();
        fs::write(dir.join(&sha_hex[2..]), compressed).unwrap();
    }

    fn hex_to_20(hex: &str) -> [u8; 20] {
        let mut out = [0u8; 20];
        for (i, chunk) in hex.as_bytes().as_chunks::<2>().0.iter().enumerate() {
            let s = std::str::from_utf8(chunk).unwrap();
            out[i] = u8::from_str_radix(s, 16).unwrap();
        }
        out
    }

    fn build_index_v2_or_v3(version: u32, entries: &[(&str, &str, u32, u8)]) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"DIRC");
        buf.extend_from_slice(&version.to_be_bytes());
        buf.extend_from_slice(&(entries.len() as u32).to_be_bytes());
        for &(path, sha_hex, file_size, stage) in entries {
            let start = buf.len();
            // 40 bytes stat: mode at +24 (0100644), file_size at +36
            let mut stat = [0u8; 40];
            stat[24..28].copy_from_slice(&0o100644u32.to_be_bytes());
            stat[36..40].copy_from_slice(&file_size.to_be_bytes());
            buf.extend_from_slice(&stat);
            buf.extend_from_slice(&hex_to_20(sha_hex));
            let name_bytes = path.as_bytes();
            let mut flags = ((u16::from(stage) & 0x3) << 12) | ((name_bytes.len().min(0x0FFF)) as u16);
            if version == 3 {
                flags |= 0x4000;
            }
            buf.extend_from_slice(&flags.to_be_bytes());
            if version == 3 {
                buf.extend_from_slice(&0u16.to_be_bytes());
            }
            buf.extend_from_slice(name_bytes);
            let unpadded = buf.len() - start;
            let padded = (unpadded + 8) & !7;
            buf.resize(start + padded, 0);
        }
        buf
    }

    #[test]
    fn pure_rust_fallback_inspects_worktree_packed_refs_index_and_loose_blobs() {
        let tmp = std::env::temp_dir().join(format!(
            "cleardiff_pure_git_fallback_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let common_dir = tmp.join("main_repo").join(".git");
        let worktree_git_dir = common_dir.join("worktrees").join("wt1");
        let worktree_root = tmp.join("wt1_checkout");
        fs::create_dir_all(&worktree_git_dir).unwrap();
        fs::create_dir_all(&worktree_root).unwrap();

        // Worktree `.git` pointer file + `commondir` pointing back to shared common_dir
        fs::write(
            worktree_root.join(".git"),
            format!("gitdir: {}\n", worktree_git_dir.display()),
        )
        .unwrap();
        fs::write(worktree_git_dir.join("commondir"), "../..\n").unwrap();

        let blob_sha = "1111111111111111111111111111111111111111";
        let sub_tree_sha = "2222222222222222222222222222222222222222";
        let root_tree_sha = "3333333333333333333333333333333333333333";
        let commit_sha = "4444444444444444444444444444444444444444";
        let index_blob_sha = "5555555555555555555555555555555555555555";

        let committed_content = b"fn hello() -> &'static str { \"sandbox\" }\n";
        let staged_content = b"fn hello() -> &'static str { \"staged\" }\n";

        write_loose_obj(&common_dir, blob_sha, "blob", committed_content);
        write_loose_obj(&common_dir, index_blob_sha, "blob", staged_content);

        // Build `src` subtree containing `lib.rs`
        let mut sub_tree = Vec::new();
        sub_tree.extend_from_slice(b"100644 lib.rs\0");
        sub_tree.extend_from_slice(&hex_to_20(blob_sha));
        write_loose_obj(&common_dir, sub_tree_sha, "tree", &sub_tree);

        // Build root tree containing `src`
        let mut root_tree = Vec::new();
        root_tree.extend_from_slice(b"40000 src\0");
        root_tree.extend_from_slice(&hex_to_20(sub_tree_sha));
        write_loose_obj(&common_dir, root_tree_sha, "tree", &root_tree);

        // Build commit object
        let commit_body = format!(
            "tree {root_tree_sha}\nauthor Sandbox User <s@example.com> 1700000000 +0800\ncommitter Sandbox User <s@example.com> 1700000000 +0800\n\nBuilt-in fallback commit\n"
        );
        write_loose_obj(&common_dir, commit_sha, "commit", commit_body.as_bytes());

        // Write HEAD, packed-refs, and loose branch override
        fs::write(worktree_git_dir.join("HEAD"), "ref: refs/heads/feature\n").unwrap();
        fs::write(
            common_dir.join("packed-refs"),
            format!("# pack-refs\n{commit_sha} refs/heads/main\n{commit_sha} refs/tags/v1.0\n"),
        )
        .unwrap();
        fs::create_dir_all(common_dir.join("refs/heads")).unwrap();
        fs::write(
            common_dir.join("refs/heads/feature"),
            format!("{commit_sha}\n"),
        )
        .unwrap();

        // Write v3 .git/index with a staged file and a conflicted file (stage 2)
        let idx_bytes = build_index_v2_or_v3(
            3,
            &[
                ("src/lib.rs", index_blob_sha, staged_content.len() as u32, 0),
                ("conflict.txt", blob_sha, 10, 2),
            ],
        );
        fs::write(worktree_git_dir.join("index"), &idx_bytes).unwrap();
        fs::create_dir_all(worktree_root.join("src")).unwrap();
        fs::write(worktree_root.join("src/lib.rs"), staged_content).unwrap();

        let parsed_idx = parse_git_index(&idx_bytes).unwrap();
        assert_eq!(parsed_idx.len(), 2);
        assert_eq!(parsed_idx[0].path, "src/lib.rs");
        assert_eq!(parsed_idx[0].sha1, index_blob_sha);
        assert_eq!(parsed_idx[1].stage, 2);

        let info = inspect_repo_fallback(&worktree_root).unwrap();
        assert_eq!(info.current_branch, "feature");
        assert_eq!(info.head_short_sha, "4444444");
        assert!(info.is_dirty);
        assert!(info.local_branches.contains(&"main".to_string()));
        assert!(info.local_branches.contains(&"feature".to_string()));
        assert!(info.tags.contains(&"v1.0".to_string()));
        assert_eq!(info.commits.len(), 1);
        assert_eq!(info.commits[0].subject, "Built-in fallback commit");
        assert_eq!(info.commits[0].author, "Sandbox User");
        assert_eq!(info.conflict_files, vec!["conflict.txt".to_string()]);

        // Read committed blob from HEAD / branch / tag
        assert_eq!(
            read_blob_fallback(&worktree_root, "HEAD", "src/lib.rs").unwrap(),
            committed_content
        );
        assert_eq!(
            read_blob_fallback(&worktree_root, "v1.0", "src/lib.rs").unwrap(),
            committed_content
        );
        // Read staged blob from INDEX
        assert_eq!(
            read_blob_fallback(&worktree_root, REF_INDEX, "src/lib.rs").unwrap(),
            staged_content
        );
        // Missing file in valid commit returns empty Vec cleanly
        assert!(read_blob_fallback(&worktree_root, "HEAD", "no/such.rs")
            .unwrap()
            .is_empty());

        let _ = fs::remove_dir_all(&tmp);
    }
}
