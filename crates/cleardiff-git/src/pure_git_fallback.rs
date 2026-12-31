//! Pure-Rust read-only `.git/` fallback engine (requires zero external `git` binary).
//!
//! Activated automatically when spawning `git` fails with `PermissionDenied` (for example inside
//! an OS application sandbox) or `NotFound` (when Git is not installed on the host).

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{BufReader, Read, Seek, SeekFrom};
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
const MAX_DELTA_DEPTH: usize = 32;
const MAX_PACK_OBJECT_BYTES: u64 = 64 * 1024 * 1024;
const MAX_PACK_IDX_FILES: usize = 512;
const PACK_IDX_V2_MAGIC: [u8; 4] = [0xff, b't', b'O', b'c'];
const PACK_HEADER_MAGIC: [u8; 4] = *b"PACK";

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

fn collect_packed_refs_and_peeled(
    common_dir: &Path,
) -> (HashMap<String, String>, HashMap<String, (String, String)>) {
    let mut map = HashMap::new();
    let mut peeled = HashMap::new();
    let packed = common_dir.join("packed-refs");
    let Ok(text) = read_text_bounded(&packed, MAX_PACKED_REFS_BYTES) else {
        return (map, peeled);
    };
    let mut last_entry: Option<(String, String)> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(peel_sha) = trimmed.strip_prefix('^') {
            let peel_sha = peel_sha.trim();
            if is_valid_sha1_hex(peel_sha) {
                if let Some((refname, raw_sha)) = last_entry.as_ref() {
                    peeled.insert(
                        refname.clone(),
                        (raw_sha.clone(), peel_sha.to_ascii_lowercase()),
                    );
                }
            }
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(sha) = parts.next() else {
            last_entry = None;
            continue;
        };
        let Some(refname) = parts.next() else {
            last_entry = None;
            continue;
        };
        if is_valid_sha1_hex(sha) {
            let sha_lower = sha.to_ascii_lowercase();
            map.insert(refname.to_string(), sha_lower.clone());
            last_entry = Some((refname.to_string(), sha_lower));
        } else {
            last_entry = None;
        }
    }
    (map, peeled)
}

fn collect_packed_refs(common_dir: &Path) -> HashMap<String, String> {
    collect_packed_refs_and_peeled(common_dir).0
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

fn read_head_details(
    git_dir: &Path,
    refs: &HashMap<String, String>,
) -> (String, Option<String>, Option<String>) {
    let head_path = git_dir.join("HEAD");
    let Ok(text) = read_text_bounded(&head_path, MAX_REF_FILE_BYTES) else {
        return ("HEAD".to_string(), None, None);
    };
    let first = text.lines().next().unwrap_or("").trim();
    if let Some(sym) = first.strip_prefix("ref:") {
        let target = sym.trim();
        let branch = target
            .strip_prefix("refs/heads/")
            .unwrap_or(target)
            .to_string();
        let sha = resolve_ref_value(refs, target);
        (branch, sha, Some(target.to_string()))
    } else if is_valid_sha1_hex(first) {
        let lower = first.to_ascii_lowercase();
        let label = format!("HEAD ({})", &lower[..7]);
        (label, Some(lower), None)
    } else {
        ("HEAD".to_string(), None, None)
    }
}

fn read_head_ref_and_sha(
    git_dir: &Path,
    refs: &HashMap<String, String>,
) -> (String, Option<String>) {
    let (branch, sha, _) = read_head_details(git_dir, refs);
    (branch, sha)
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

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn hex_to_sha1_bytes(sha: &str) -> CoreResult<[u8; 20]> {
    let trimmed = sha.trim();
    if !is_valid_sha1_hex(trimmed) {
        return Err(CoreError::InvalidInput(format!(
            "非法的 Git 对象哈希 / Invalid Git object SHA: {sha}"
        )));
    }
    let bytes = trimmed.as_bytes();
    let mut out = [0u8; 20];
    for (i, slot) in out.iter_mut().enumerate() {
        let hi = hex_nibble(bytes[i * 2]).ok_or_else(|| {
            CoreError::InvalidInput(format!("非法的 Git 对象哈希 / Invalid Git object SHA: {sha}"))
        })?;
        let lo = hex_nibble(bytes[i * 2 + 1]).ok_or_else(|| {
            CoreError::InvalidInput(format!("非法的 Git 对象哈希 / Invalid Git object SHA: {sha}"))
        })?;
        *slot = (hi << 4) | lo;
    }
    Ok(out)
}

fn read_delta_varint(data: &[u8], pos: &mut usize) -> CoreResult<usize> {
    let mut result = 0u64;
    let mut shift = 0u32;
    loop {
        let &byte = data.get(*pos).ok_or_else(|| {
            CoreError::ParseError(
                "截断的 Git delta 长度字段 / Truncated Git delta size varint".to_string(),
            )
        })?;
        *pos += 1;
        if shift >= 64 {
            return Err(CoreError::ParseError(
                "Git delta 长度字段溢出 / Git delta size varint overflow".to_string(),
            ));
        }
        let chunk = u64::from(byte & 0x7F);
        let shifted = chunk.checked_shl(shift).ok_or_else(|| {
            CoreError::ParseError(
                "Git delta 长度字段溢出 / Git delta size varint overflow".to_string(),
            )
        })?;
        if (shifted >> shift) != chunk {
            return Err(CoreError::ParseError(
                "Git delta 长度字段溢出 / Git delta size varint overflow".to_string(),
            ));
        }
        result |= shifted;
        if (byte & 0x80) == 0 {
            break;
        }
        shift += 7;
    }
    usize::try_from(result).map_err(|_| {
        CoreError::FileTooLarge(
            "Git delta 对象大小超出平台上限 / Git delta size exceeds platform limit".to_string(),
        )
    })
}

/// Reconstructs a Git delta-compressed object from its `base` payload and `delta` instruction
/// stream according to the Git packfile delta specification (`patch-delta`), enforcing the 64 MiB
/// maximum reconstructed object size cap.
pub fn apply_git_delta(base: &[u8], delta: &[u8]) -> CoreResult<Vec<u8>> {
    let mut pos = 0usize;
    let src_size = read_delta_varint(delta, &mut pos)?;
    if src_size != base.len() {
        return Err(CoreError::ParseError(format!(
            "Git delta 源对象长度不匹配（期望 {src_size}，实际 {}）/ Git delta source size mismatch",
            base.len()
        )));
    }
    let dst_size = read_delta_varint(delta, &mut pos)?;
    if dst_size as u64 > MAX_PACK_OBJECT_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "Git delta 目标对象大小 ({dst_size}) 超过 64 MiB 安全上限 / Git delta target size exceeds 64 MiB limit"
        )));
    }

    let mut out = Vec::with_capacity(dst_size.min(1024 * 1024));
    while pos < delta.len() {
        let cmd = delta[pos];
        pos += 1;
        if (cmd & 0x80) != 0 {
            let mut cp_off = 0usize;
            for bit in 0..4u32 {
                if (cmd & (1u8 << bit)) != 0 {
                    let &b = delta.get(pos).ok_or_else(|| {
                        CoreError::ParseError(
                            "截断的 Git delta 复制偏移 / Truncated Git delta copy offset"
                                .to_string(),
                        )
                    })?;
                    pos += 1;
                    cp_off |= usize::from(b) << (bit * 8);
                }
            }
            let mut cp_size = 0usize;
            for bit in 0..3u32 {
                if (cmd & (1u8 << (bit + 4))) != 0 {
                    let &b = delta.get(pos).ok_or_else(|| {
                        CoreError::ParseError(
                            "截断的 Git delta 复制长度 / Truncated Git delta copy size".to_string(),
                        )
                    })?;
                    pos += 1;
                    cp_size |= usize::from(b) << (bit * 8);
                }
            }
            if cp_size == 0 {
                cp_size = 0x10000;
            }
            let end = cp_off.checked_add(cp_size).ok_or_else(|| {
                CoreError::ParseError(
                    "Git delta 复制区间溢出 / Git delta copy range overflow".to_string(),
                )
            })?;
            if end > base.len() {
                return Err(CoreError::ParseError(
                    "Git delta 复制区间超出基础对象边界 / Git delta copy out of base bounds"
                        .to_string(),
                ));
            }
            if out.len().saturating_add(cp_size) > dst_size {
                return Err(CoreError::ParseError(
                    "Git delta 输出超出目标长度 / Git delta output exceeds target size".to_string(),
                ));
            }
            out.extend_from_slice(&base[cp_off..end]);
        } else if cmd != 0 {
            let ins_len = usize::from(cmd);
            let end = pos.checked_add(ins_len).ok_or_else(|| {
                CoreError::ParseError(
                    "Git delta 插入区间溢出 / Git delta insert range overflow".to_string(),
                )
            })?;
            if end > delta.len() {
                return Err(CoreError::ParseError(
                    "截断的 Git delta 插入字节 / Truncated Git delta insert bytes".to_string(),
                ));
            }
            if out.len().saturating_add(ins_len) > dst_size {
                return Err(CoreError::ParseError(
                    "Git delta 插入超出目标长度 / Git delta insert exceeds target size".to_string(),
                ));
            }
            out.extend_from_slice(&delta[pos..end]);
            pos = end;
        } else {
            return Err(CoreError::ParseError(
                "非法的 Git delta 指令字节 0x00 / Invalid Git delta reserved opcode 0x00"
                    .to_string(),
            ));
        }
    }

    if out.len() != dst_size {
        return Err(CoreError::ParseError(format!(
            "Git delta 还原长度不匹配（期望 {dst_size}，实际 {}）/ Git delta reconstructed size mismatch",
            out.len()
        )));
    }
    Ok(out)
}

/// Searches a Git pack index v2 (`.idx`) file for `target_sha` using the 256-entry fanout table
/// and O(log N) binary search over the sorted 20-byte SHA-1 table, supporting both 32-bit offsets
/// and MSB-flagged 64-bit large offsets.
fn lookup_pack_idx_v2(idx_path: &Path, target_sha: &[u8; 20]) -> CoreResult<Option<u64>> {
    let mut file = File::open(idx_path)?;
    let file_len = file.metadata()?.len();
    if file_len < 1072 {
        return Ok(None);
    }

    let mut head_and_fanout = [0u8; 1032];
    file.read_exact(&mut head_and_fanout)?;
    if head_and_fanout[0..4] != PACK_IDX_V2_MAGIC {
        // Pack index v1 or unrelated file; skip cleanly.
        return Ok(None);
    }
    let version = u32::from_be_bytes([
        head_and_fanout[4],
        head_and_fanout[5],
        head_and_fanout[6],
        head_and_fanout[7],
    ]);
    if version != 2 {
        return Ok(None);
    }

    let mut fanout = [0u32; 256];
    let mut prev = 0u32;
    for (i, slot) in fanout.iter_mut().enumerate() {
        let off = 8 + i * 4;
        let val = u32::from_be_bytes([
            head_and_fanout[off],
            head_and_fanout[off + 1],
            head_and_fanout[off + 2],
            head_and_fanout[off + 3],
        ]);
        if val < prev {
            return Err(CoreError::ParseError(format!(
                "损坏的 Git pack 索引 fanout 表 / Non-monotonic pack idx fanout table: {}",
                clean_display_path(idx_path)
            )));
        }
        *slot = val;
        prev = val;
    }

    let total_objects = u64::from(fanout[255]);
    let sha_table_start = 1032u64;
    let crc_table_start = total_objects
        .checked_mul(20)
        .and_then(|n| sha_table_start.checked_add(n))
        .ok_or_else(|| CoreError::ParseError("Git pack 索引表偏移溢出".to_string()))?;
    let off32_table_start = total_objects
        .checked_mul(4)
        .and_then(|n| crc_table_start.checked_add(n))
        .ok_or_else(|| CoreError::ParseError("Git pack 索引表偏移溢出".to_string()))?;
    let off64_table_start = total_objects
        .checked_mul(4)
        .and_then(|n| off32_table_start.checked_add(n))
        .ok_or_else(|| CoreError::ParseError("Git pack 索引表偏移溢出".to_string()))?;
    // Trailing 40 bytes hold the 20-byte pack checksum + 20-byte idx checksum.
    let min_idx_len = off64_table_start
        .checked_add(40)
        .ok_or_else(|| CoreError::ParseError("Git pack 索引长度溢出".to_string()))?;
    if file_len < min_idx_len {
        return Err(CoreError::ParseError(format!(
            "截断的 Git pack 索引文件 / Truncated Git pack idx file: {}",
            clean_display_path(idx_path)
        )));
    }
    let off64_table_end = file_len - 40;

    let first_byte = usize::from(target_sha[0]);
    let mut lo = if first_byte == 0 {
        0u32
    } else {
        fanout[first_byte - 1]
    };
    let mut hi = fanout[first_byte];
    if lo >= hi {
        return Ok(None);
    }

    let mut found_idx: Option<u64> = None;
    let mut candidate = [0u8; 20];
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let sha_pos = sha_table_start + u64::from(mid) * 20;
        file.seek(SeekFrom::Start(sha_pos))?;
        file.read_exact(&mut candidate)?;
        match candidate.cmp(target_sha) {
            Ordering::Equal => {
                found_idx = Some(u64::from(mid));
                break;
            }
            Ordering::Less => lo = mid + 1,
            Ordering::Greater => hi = mid,
        }
    }

    let Some(obj_idx) = found_idx else {
        return Ok(None);
    };

    let off32_pos = off32_table_start + obj_idx * 4;
    file.seek(SeekFrom::Start(off32_pos))?;
    let mut off32_bytes = [0u8; 4];
    file.read_exact(&mut off32_bytes)?;
    let off32 = u32::from_be_bytes(off32_bytes);

    if (off32 & 0x8000_0000) == 0 {
        return Ok(Some(u64::from(off32)));
    }

    let large_idx = u64::from(off32 & 0x7FFF_FFFF);
    let off64_pos = large_idx
        .checked_mul(8)
        .and_then(|n| off64_table_start.checked_add(n))
        .ok_or_else(|| CoreError::ParseError("Git pack 64 位大偏移索引溢出".to_string()))?;
    let off64_end = off64_pos
        .checked_add(8)
        .ok_or_else(|| CoreError::ParseError("Git pack 64 位大偏移索引溢出".to_string()))?;
    if off64_end > off64_table_end {
        return Err(CoreError::ParseError(format!(
            "Git pack 64 位大偏移表越界 / Large offset table out of bounds: {}",
            clean_display_path(idx_path)
        )));
    }
    file.seek(SeekFrom::Start(off64_pos))?;
    let mut off64_bytes = [0u8; 8];
    file.read_exact(&mut off64_bytes)?;
    Ok(Some(u64::from_be_bytes(off64_bytes)))
}

fn read_pack_byte(file: &mut File) -> CoreResult<u8> {
    let mut byte = [0u8; 1];
    file.read_exact(&mut byte).map_err(|err| {
        if err.kind() == std::io::ErrorKind::UnexpectedEof {
            CoreError::ParseError(
                "截断的 Git pack 对象头 / Truncated Git packfile object header".to_string(),
            )
        } else {
            CoreError::Io(err)
        }
    })?;
    Ok(byte[0])
}

fn inflate_pack_stream(pack_file: &mut File, expected_size: u64) -> CoreResult<Vec<u8>> {
    if expected_size > MAX_PACK_OBJECT_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "Git pack 对象大小 ({expected_size}) 超过 64 MiB 安全上限 / Git pack object exceeds 64 MiB limit"
        )));
    }
    let buffered = BufReader::new(pack_file.by_ref());
    let mut decoder = ZlibDecoder::new(buffered);
    let mut out = Vec::with_capacity((expected_size as usize).min(1024 * 1024));
    decoder
        .by_ref()
        .take(expected_size.saturating_add(1))
        .read_to_end(&mut out)?;
    if out.len() as u64 != expected_size {
        return Err(CoreError::ParseError(format!(
            "Git pack 对象解压长度不匹配（期望 {expected_size}，实际 {}）/ Git pack inflated size mismatch",
            out.len()
        )));
    }
    Ok(out)
}

fn read_pack_entry_from_file(
    common_dir: &Path,
    pack_file: &mut File,
    pack_len: u64,
    entry_offset: u64,
    depth: usize,
) -> CoreResult<(String, Vec<u8>)> {
    if depth > MAX_DELTA_DEPTH {
        return Err(CoreError::ParseError(format!(
            "Git delta 递归深度超过上限 ({MAX_DELTA_DEPTH}) / Git delta recursion depth limit exceeded"
        )));
    }
    if entry_offset < 12 || entry_offset >= pack_len {
        return Err(CoreError::ParseError(format!(
            "Git pack 对象偏移越界 ({entry_offset}) / Git pack object offset out of bounds"
        )));
    }
    pack_file.seek(SeekFrom::Start(entry_offset))?;

    let first = read_pack_byte(pack_file)?;
    let obj_type = (first >> 4) & 0x07;
    let mut size = u64::from(first & 0x0F);
    let mut shift = 4u32;
    let mut cont = (first & 0x80) != 0;
    while cont {
        let b = read_pack_byte(pack_file)?;
        if shift >= 64 {
            return Err(CoreError::ParseError(
                "Git pack 对象长度变长整数溢出 / Git pack object size varint overflow".to_string(),
            ));
        }
        let chunk = u64::from(b & 0x7F);
        let shifted = chunk.checked_shl(shift).ok_or_else(|| {
            CoreError::ParseError(
                "Git pack 对象长度变长整数溢出 / Git pack object size varint overflow".to_string(),
            )
        })?;
        if (shifted >> shift) != chunk {
            return Err(CoreError::ParseError(
                "Git pack 对象长度变长整数溢出 / Git pack object size varint overflow".to_string(),
            ));
        }
        size |= shifted;
        cont = (b & 0x80) != 0;
        shift += 7;
    }

    if size > MAX_PACK_OBJECT_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "Git pack 对象大小 ({size}) 超过 64 MiB 安全上限 / Git pack object exceeds 64 MiB limit"
        )));
    }

    match obj_type {
        1..=4 => {
            let type_name = match obj_type {
                1 => "commit",
                2 => "tree",
                3 => "blob",
                _ => "tag",
            };
            let body = inflate_pack_stream(pack_file, size)?;
            Ok((type_name.to_string(), body))
        }
        6 => {
            // OBJ_OFS_DELTA: negative varint distance to base entry in the same packfile.
            if depth >= MAX_DELTA_DEPTH {
                return Err(CoreError::ParseError(format!(
                    "Git delta 递归深度超过上限 ({MAX_DELTA_DEPTH}) / Git delta recursion depth limit exceeded"
                )));
            }
            let mut b = read_pack_byte(pack_file)?;
            let mut neg_offset = u64::from(b & 0x7F);
            while (b & 0x80) != 0 {
                b = read_pack_byte(pack_file)?;
                neg_offset = neg_offset
                    .checked_add(1)
                    .and_then(|v| v.checked_shl(7))
                    .ok_or_else(|| {
                        CoreError::ParseError(
                            "Git OFS_DELTA 偏移量溢出 / OFS_DELTA offset overflow".to_string(),
                        )
                    })?;
                neg_offset |= u64::from(b & 0x7F);
            }
            if neg_offset == 0 {
                return Err(CoreError::ParseError(
                    "非法的 Git OFS_DELTA 零偏移 / Invalid zero OFS_DELTA base offset".to_string(),
                ));
            }
            let base_offset = entry_offset.checked_sub(neg_offset).ok_or_else(|| {
                CoreError::ParseError(
                    "Git OFS_DELTA 基础偏移下溢 / OFS_DELTA base offset underflow".to_string(),
                )
            })?;
            if base_offset < 12 {
                return Err(CoreError::ParseError(
                    "Git OFS_DELTA 基础偏移指向文件头 / OFS_DELTA base offset points into pack header"
                        .to_string(),
                ));
            }
            let delta_bytes = inflate_pack_stream(pack_file, size)?;
            let (base_type, base_bytes) =
                read_pack_entry_from_file(common_dir, pack_file, pack_len, base_offset, depth + 1)?;
            let reconstructed = apply_git_delta(&base_bytes, &delta_bytes)?;
            Ok((base_type, reconstructed))
        }
        7 => {
            // OBJ_REF_DELTA: 20-byte base SHA-1 resolved via loose objects or packfiles.
            if depth >= MAX_DELTA_DEPTH {
                return Err(CoreError::ParseError(format!(
                    "Git delta 递归深度超过上限 ({MAX_DELTA_DEPTH}) / Git delta recursion depth limit exceeded"
                )));
            }
            let mut base_sha = [0u8; 20];
            pack_file.read_exact(&mut base_sha).map_err(|err| {
                if err.kind() == std::io::ErrorKind::UnexpectedEof {
                    CoreError::ParseError(
                        "截断的 Git REF_DELTA 基础哈希 / Truncated REF_DELTA base SHA-1"
                            .to_string(),
                    )
                } else {
                    CoreError::Io(err)
                }
            })?;
            let delta_bytes = inflate_pack_stream(pack_file, size)?;
            let base_sha_hex = bytes_to_hex(&base_sha);
            let (base_type, base_bytes) =
                read_git_object_with_depth(common_dir, &base_sha_hex, depth + 1)?;
            let reconstructed = apply_git_delta(&base_bytes, &delta_bytes)?;
            Ok((base_type, reconstructed))
        }
        other => Err(CoreError::ParseError(format!(
            "不支持的 Git pack 对象类型 ({other}) / Unsupported Git pack object type: {other}"
        ))),
    }
}

fn read_pack_object_at(
    common_dir: &Path,
    pack_path: &Path,
    entry_offset: u64,
    depth: usize,
) -> CoreResult<(String, Vec<u8>)> {
    let mut pack_file = File::open(pack_path)?;
    let pack_len = pack_file.metadata()?.len();
    if pack_len < 12 {
        return Err(CoreError::ParseError(format!(
            "截断的 Git pack 文件 / Truncated Git packfile: {}",
            clean_display_path(pack_path)
        )));
    }
    let mut header = [0u8; 12];
    pack_file.read_exact(&mut header)?;
    if header[0..4] != PACK_HEADER_MAGIC {
        return Err(CoreError::ParseError(format!(
            "无效的 Git pack 文件头 / Invalid Git packfile magic: {}",
            clean_display_path(pack_path)
        )));
    }
    let version = u32::from_be_bytes([header[4], header[5], header[6], header[7]]);
    if version != 2 && version != 3 {
        return Err(CoreError::ParseError(format!(
            "不支持的 Git pack 版本 ({version}) / Unsupported Git packfile version {version}"
        )));
    }
    read_pack_entry_from_file(common_dir, &mut pack_file, pack_len, entry_offset, depth)
}

fn read_object_from_packs(
    common_dir: &Path,
    target_sha: &[u8; 20],
    depth: usize,
) -> CoreResult<Option<(String, Vec<u8>)>> {
    let pack_dir = common_dir.join("objects").join("pack");
    if !pack_dir.is_dir() {
        return Ok(None);
    }
    let Ok(dir_entries) = fs::read_dir(&pack_dir) else {
        return Ok(None);
    };
    let mut idx_files: Vec<PathBuf> = dir_entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("idx"))
        })
        .collect();
    idx_files.sort();

    for idx_path in idx_files.into_iter().take(MAX_PACK_IDX_FILES) {
        let pack_path = idx_path.with_extension("pack");
        if !pack_path.is_file() {
            continue;
        }
        if let Some(pack_offset) = lookup_pack_idx_v2(&idx_path, target_sha)? {
            let obj = read_pack_object_at(common_dir, &pack_path, pack_offset, depth)?;
            return Ok(Some(obj));
        }
    }
    Ok(None)
}

fn read_git_object_with_depth(
    common_dir: &Path,
    sha: &str,
    depth: usize,
) -> CoreResult<(String, Vec<u8>)> {
    if depth > MAX_DELTA_DEPTH {
        return Err(CoreError::ParseError(format!(
            "Git delta 递归深度超过上限 ({MAX_DELTA_DEPTH}) / Git delta recursion depth limit exceeded"
        )));
    }
    let target_bytes = hex_to_sha1_bytes(sha)?;
    let normalized = sha.trim().to_ascii_lowercase();
    match read_loose_object(common_dir, &normalized) {
        Ok(obj) => Ok(obj),
        Err(CoreError::NotFound(_)) => {
            if let Some(obj) = read_object_from_packs(common_dir, &target_bytes, depth)? {
                Ok(obj)
            } else {
                Err(CoreError::NotFound(format!(
                    "未找到 Git 对象（松散对象与 packfile 中均不存在）/ Git object not found: {normalized}"
                )))
            }
        }
        Err(other) => Err(other),
    }
}

/// Reads a Git object by its 40-character hex SHA-1 OID from `<common_dir>/objects/`,
/// checking loose objects first and automatically falling back to Git Packfile v2
/// (`.git/objects/pack/*.idx` + `.pack`, including `OBJ_OFS_DELTA` and `OBJ_REF_DELTA`
/// reconstruction).
pub fn read_git_object(common_dir: &Path, sha: &str) -> CoreResult<(String, Vec<u8>)> {
    read_git_object_with_depth(common_dir, sha, 0)
}

struct ParsedCommit {
    tree_sha: String,
    first_parent: Option<String>,
    sort_timestamp: i64,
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

fn parse_identity_line(line: &str) -> (String, String, Option<i64>) {
    let trimmed = line.trim();
    let Some(lt) = trimmed.find('<') else {
        return (trimmed.to_string(), String::new(), None);
    };
    let author = trimmed[..lt].trim().to_string();
    let Some(gt_rel) = trimmed[lt..].find('>') else {
        return (author, String::new(), None);
    };
    let after_email = trimmed[lt + gt_rel + 1..].trim();
    let mut parts = after_email.split_whitespace();
    let ts = parts.next().and_then(|s| s.parse::<i64>().ok());
    let tz = parts.next().unwrap_or("+0000");
    let date = ts
        .map(|secs| format_git_identity_date(secs, tz))
        .unwrap_or_default();
    (author, date, ts)
}

fn parse_commit_object(sha: &str, body: &[u8]) -> Option<ParsedCommit> {
    let text = String::from_utf8_lossy(body);
    let (headers_part, msg_part) = text.split_once("\n\n").unwrap_or((text.as_ref(), ""));
    let mut tree_sha = String::new();
    let mut parents: Vec<String> = Vec::new();
    let mut author = String::new();
    let mut date = String::new();
    let mut author_ts: Option<i64> = None;
    let mut committer_ts: Option<i64> = None;

    for line in headers_part.lines() {
        if let Some(t) = line.strip_prefix("tree ") {
            let trimmed = t.trim();
            if is_valid_sha1_hex(trimmed) {
                tree_sha = trimmed.to_ascii_lowercase();
            }
        } else if let Some(p) = line.strip_prefix("parent ") {
            let trimmed = p.trim();
            if is_valid_sha1_hex(trimmed) {
                parents.push(trimmed.to_ascii_lowercase());
            }
        } else if let Some(a) = line.strip_prefix("author ") {
            let (parsed_author, parsed_date, parsed_ts) = parse_identity_line(a);
            author = parsed_author;
            date = parsed_date;
            author_ts = parsed_ts;
        } else if let Some(c) = line.strip_prefix("committer ") {
            let (_, _, parsed_ts) = parse_identity_line(c);
            committer_ts = parsed_ts;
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
    let first_parent = parents.first().cloned();
    Some(ParsedCommit {
        tree_sha,
        first_parent,
        sort_timestamp: committer_ts.or(author_ts).unwrap_or(0),
        info: GitCommitInfo {
            hash: sha.to_string(),
            short_hash,
            author,
            date,
            subject,
            parents,
            refs: Vec::new(),
        },
    })
}

fn peel_to_commit(common_dir: &Path, start_sha: &str) -> CoreResult<ParsedCommit> {
    let mut cur = start_sha.to_ascii_lowercase();
    for _ in 0..MAX_TAG_PEEL_DEPTH {
        let (obj_type, body) = read_git_object(common_dir, &cur)?;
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

struct CommitQueueItem {
    timestamp: i64,
    priority: usize,
    commit: ParsedCommit,
}

impl PartialEq for CommitQueueItem {
    fn eq(&self, other: &Self) -> bool {
        self.timestamp == other.timestamp && self.priority == other.priority
    }
}

impl Eq for CommitQueueItem {}

impl PartialOrd for CommitQueueItem {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for CommitQueueItem {
    fn cmp(&self, other: &Self) -> Ordering {
        self.timestamp
            .cmp(&other.timestamp)
            .then_with(|| self.priority.cmp(&other.priority))
    }
}

fn attach_fallback_ref_decorations(
    common_dir: &Path,
    refs: &HashMap<String, String>,
    peeled_packed: &HashMap<String, (String, String)>,
    head_sha: Option<&str>,
    head_sym_target: Option<&str>,
    commits: &mut [GitCommitInfo],
) {
    if commits.is_empty() {
        return;
    }
    let walked_shas: HashSet<&str> = commits.iter().map(|c| c.hash.as_str()).collect();
    let mut head_by_sha: HashMap<String, String> = HashMap::new();
    let mut tags_by_sha: HashMap<String, Vec<String>> = HashMap::new();
    let mut remotes_by_sha: HashMap<String, Vec<String>> = HashMap::new();
    let mut locals_by_sha: HashMap<String, Vec<String>> = HashMap::new();

    let head_branch_ref = head_sym_target.filter(|t| t.starts_with("refs/heads/"));
    if let Some(h_sha) = head_sha {
        if walked_shas.contains(h_sha) {
            let label = match head_branch_ref.and_then(|t| t.strip_prefix("refs/heads/")) {
                Some(branch) => format!("HEAD -> {branch}"),
                None => "HEAD".to_string(),
            };
            head_by_sha.insert(h_sha.to_string(), label);
        }
    }

    const MAX_LOOSE_TAG_PEELS: usize = 256;
    let mut loose_tag_peels = 0usize;

    for refname in refs.keys() {
        let Some(target_sha) = resolve_ref_value(refs, refname) else {
            continue;
        };
        if let Some(short) = refname.strip_prefix("refs/heads/") {
            if head_branch_ref == Some(refname.as_str()) {
                continue;
            }
            if walked_shas.contains(target_sha.as_str()) {
                locals_by_sha
                    .entry(target_sha)
                    .or_default()
                    .push(short.to_string());
            }
        } else if let Some(short) = refname.strip_prefix("refs/remotes/") {
            if short.ends_with("/HEAD") || short == "origin" {
                continue;
            }
            if walked_shas.contains(target_sha.as_str()) {
                remotes_by_sha
                    .entry(target_sha)
                    .or_default()
                    .push(short.to_string());
            }
        } else if let Some(short) = refname.strip_prefix("refs/tags/") {
            let resolved_commit_sha = if walked_shas.contains(target_sha.as_str()) {
                Some(target_sha)
            } else if let Some((packed_tag_sha, peeled)) = peeled_packed.get(refname) {
                if packed_tag_sha == &target_sha && walked_shas.contains(peeled.as_str()) {
                    Some(peeled.clone())
                } else if loose_tag_peels < MAX_LOOSE_TAG_PEELS {
                    loose_tag_peels += 1;
                    peel_to_commit(common_dir, &target_sha)
                        .ok()
                        .map(|c| c.info.hash)
                        .filter(|h| walked_shas.contains(h.as_str()))
                } else {
                    None
                }
            } else if loose_tag_peels < MAX_LOOSE_TAG_PEELS {
                loose_tag_peels += 1;
                peel_to_commit(common_dir, &target_sha)
                    .ok()
                    .map(|c| c.info.hash)
                    .filter(|h| walked_shas.contains(h.as_str()))
            } else {
                None
            };
            if let Some(c_sha) = resolved_commit_sha {
                tags_by_sha
                    .entry(c_sha)
                    .or_default()
                    .push(format!("tag: {short}"));
            }
        }
    }

    for commit in commits.iter_mut() {
        let mut decs = Vec::new();
        if let Some(h) = head_by_sha.remove(&commit.hash) {
            decs.push(h);
        }
        if let Some(mut tags) = tags_by_sha.remove(&commit.hash) {
            tags.sort();
            decs.extend(tags);
        }
        if let Some(mut remotes) = remotes_by_sha.remove(&commit.hash) {
            remotes.sort();
            decs.extend(remotes);
        }
        if let Some(mut locals) = locals_by_sha.remove(&commit.hash) {
            locals.sort();
            decs.extend(locals);
        }
        commit.refs = decs;
    }
}

/// Pure-Rust fallback for [`crate::inspect_git_repo`] that reads `.git/` metadata directly from
/// disk without spawning an external `git` process.
pub fn inspect_repo_fallback(path: &Path) -> CoreResult<GitRepoInfo> {
    let (worktree_root, git_dir, common_dir) = resolve_git_dir(path)?;
    let (mut refs, peeled_packed) = collect_packed_refs_and_peeled(&common_dir);
    let refs_root = common_dir.join("refs");
    for sub in ["heads", "remotes", "tags"] {
        let dir = refs_root.join(sub);
        if dir.is_dir() {
            scan_loose_refs_dir(&dir, &format!("refs/{sub}"), 0, &mut refs);
        }
    }
    let (current_branch, head_sha, head_sym_target) = read_head_details(&git_dir, &refs);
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

    // Walk up to 40 commits (including merge parents) in newest-first order from HEAD.
    let mut commits = Vec::new();
    let mut seen = HashSet::new();
    let mut heap = BinaryHeap::new();
    let mut next_priority = usize::MAX;
    if let Some(ref start_sha) = head_sha {
        if seen.insert(start_sha.clone()) {
            if let Ok(parsed) = peel_to_commit(&common_dir, start_sha) {
                heap.push(CommitQueueItem {
                    timestamp: parsed.sort_timestamp,
                    priority: next_priority,
                    commit: parsed,
                });
                next_priority = next_priority.saturating_sub(1);
            }
        }
    }
    while let Some(item) = heap.pop() {
        if commits.len() >= MAX_FALLBACK_COMMITS {
            break;
        }
        let parent_shas = item.commit.info.parents.clone();
        commits.push(item.commit.info);
        for parent_sha in parent_shas {
            if seen.insert(parent_sha.clone()) {
                if let Ok(parsed_parent) = peel_to_commit(&common_dir, &parent_sha) {
                    heap.push(CommitQueueItem {
                        timestamp: parsed_parent.sort_timestamp,
                        priority: next_priority,
                        commit: parsed_parent,
                    });
                    next_priority = next_priority.saturating_sub(1);
                }
            }
        }
    }

    attach_fallback_ref_decorations(
        &common_dir,
        &refs,
        &peeled_packed,
        head_sha.as_deref(),
        head_sym_target.as_deref(),
        &mut commits,
    );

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
        let (obj_type, body) = read_git_object(common_dir, &cur_tree_sha)?;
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

/// Pure-Rust fallback for reading raw file bytes from `WORKING_TREE`, `INDEX`, or any loose or
/// packfile-backed branch/tag/commit ref without spawning an external `git` process.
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
        let (obj_type, body) = read_git_object(&common_dir, &entry.sha1)?;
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
    let (obj_type, body) = read_git_object(&common_dir, &blob_sha)?;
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

    fn zlib_compress(data: &[u8]) -> Vec<u8> {
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(data).unwrap();
        enc.finish().unwrap()
    }

    fn encode_pack_obj_header(obj_type: u8, mut size: usize) -> Vec<u8> {
        let mut out = Vec::new();
        let mut first = ((obj_type & 0x07) << 4) | ((size & 0x0F) as u8);
        size >>= 4;
        if size > 0 {
            first |= 0x80;
        }
        out.push(first);
        while size > 0 {
            let mut b = (size & 0x7F) as u8;
            size >>= 7;
            if size > 0 {
                b |= 0x80;
            }
            out.push(b);
        }
        out
    }

    fn encode_ofs_delta_dist(mut dist: u64) -> Vec<u8> {
        let mut out = vec![(dist & 0x7F) as u8];
        while dist >= 128 {
            dist = (dist >> 7) - 1;
            out.push(((dist & 0x7F) as u8) | 0x80);
        }
        out.reverse();
        out
    }

    fn encode_delta_varint(mut val: usize, out: &mut Vec<u8>) {
        loop {
            let mut b = (val & 0x7F) as u8;
            val >>= 7;
            if val > 0 {
                b |= 0x80;
            }
            out.push(b);
            if val == 0 {
                break;
            }
        }
    }

    fn encode_delta_copy(off: usize, size: usize, out: &mut Vec<u8>) {
        let mut cmd = 0x80u8;
        let mut extra = Vec::new();
        for bit in 0..4u32 {
            let b = ((off >> (bit * 8)) & 0xFF) as u8;
            if b != 0 {
                cmd |= 1u8 << bit;
                extra.push(b);
            }
        }
        let enc_size = if size == 0x10000 { 0 } else { size };
        for bit in 0..3u32 {
            let b = ((enc_size >> (bit * 8)) & 0xFF) as u8;
            if b != 0 {
                cmd |= 1u8 << (bit + 4);
                extra.push(b);
            }
        }
        out.push(cmd);
        out.extend_from_slice(&extra);
    }

    fn encode_delta_insert(bytes: &[u8], out: &mut Vec<u8>) {
        for chunk in bytes.chunks(127) {
            out.push(chunk.len() as u8);
            out.extend_from_slice(chunk);
        }
    }

    fn build_pack_idx_v2(
        entries: &[([u8; 20], u64)],
        force_large_offset_sha: Option<[u8; 20]>,
    ) -> Vec<u8> {
        let mut sorted = entries.to_vec();
        sorted.sort_by_key(|(sha, _)| *sha);

        let mut idx = Vec::new();
        idx.extend_from_slice(&PACK_IDX_V2_MAGIC);
        idx.extend_from_slice(&2u32.to_be_bytes());

        // 256-entry fanout table
        let mut fanout = [0u32; 256];
        for (sha, _) in &sorted {
            for slot in &mut fanout[usize::from(sha[0])..] {
                *slot += 1;
            }
        }
        for count in fanout {
            idx.extend_from_slice(&count.to_be_bytes());
        }

        // Sorted 20-byte SHA-1 table
        for (sha, _) in &sorted {
            idx.extend_from_slice(sha);
        }

        // CRC32 table (4 bytes per entry)
        for _ in &sorted {
            idx.extend_from_slice(&0u32.to_be_bytes());
        }

        // 32-bit offset table + MSB-flagged 64-bit large-offset table
        let mut large_offsets = Vec::new();
        for &(sha, offset) in &sorted {
            let use_large =
                offset >= 0x8000_0000 || force_large_offset_sha.is_some_and(|s| s == sha);
            if use_large {
                let large_idx = large_offsets.len() as u32;
                large_offsets.push(offset);
                idx.extend_from_slice(&(0x8000_0000u32 | large_idx).to_be_bytes());
            } else {
                idx.extend_from_slice(&(offset as u32).to_be_bytes());
            }
        }
        for off64 in large_offsets {
            idx.extend_from_slice(&off64.to_be_bytes());
        }

        // 20-byte pack checksum + 20-byte idx checksum trailer
        idx.extend_from_slice(&[0xAAu8; 20]);
        idx.extend_from_slice(&[0xBBu8; 20]);
        idx
    }

    #[test]
    fn apply_git_delta_handles_copy_insert_64k_and_rejects_corrupt_deltas() {
        let base = b"Alpha line 1\nBeta line 2\nGamma line 3\nDelta line 4\n".repeat(6);
        let expected_prefix = b"HEADER\n";
        let expected_suffix = b"\nFOOTER";
        let mut expected = Vec::new();
        expected.extend_from_slice(expected_prefix);
        expected.extend_from_slice(&base[13..180]);
        expected.extend_from_slice(expected_suffix);

        let mut delta = Vec::new();
        encode_delta_varint(base.len(), &mut delta);
        encode_delta_varint(expected.len(), &mut delta);
        encode_delta_insert(expected_prefix, &mut delta);
        encode_delta_copy(13, 167, &mut delta);
        encode_delta_insert(expected_suffix, &mut delta);

        let reconstructed = apply_git_delta(&base, &delta).expect("apply copy+insert delta");
        assert_eq!(reconstructed, expected);

        // Spec detail: cp_size == 0 in a copy instruction copies exactly 0x10000 (65536) bytes.
        let big_base = vec![b'Z'; 0x10000 + 16];
        let mut delta_64k = Vec::new();
        encode_delta_varint(big_base.len(), &mut delta_64k);
        encode_delta_varint(0x10000, &mut delta_64k);
        encode_delta_copy(8, 0x10000, &mut delta_64k);
        let copy_64k = apply_git_delta(&big_base, &delta_64k).expect("apply 64KiB copy");
        assert_eq!(copy_64k.len(), 0x10000);
        assert!(copy_64k.iter().all(|&b| b == b'Z'));

        // Reject source size mismatch, reserved opcode 0x00, out-of-bounds copy, and >64 MiB target.
        assert!(apply_git_delta(b"short", &delta).is_err());

        let mut bad_opcode = Vec::new();
        encode_delta_varint(4, &mut bad_opcode);
        encode_delta_varint(4, &mut bad_opcode);
        bad_opcode.push(0x00);
        assert!(apply_git_delta(b"abcd", &bad_opcode).is_err());

        let mut oob_copy = Vec::new();
        encode_delta_varint(4, &mut oob_copy);
        encode_delta_varint(10, &mut oob_copy);
        encode_delta_copy(0, 10, &mut oob_copy);
        assert!(apply_git_delta(b"abcd", &oob_copy).is_err());

        let mut huge_target = Vec::new();
        encode_delta_varint(4, &mut huge_target);
        encode_delta_varint((MAX_PACK_OBJECT_BYTES as usize) + 1, &mut huge_target);
        assert!(matches!(
            apply_git_delta(b"abcd", &huge_target),
            Err(CoreError::FileTooLarge(_))
        ));
    }

    #[test]
    fn synthetic_packfile_v2_reads_base_ofs_delta_ref_delta_large_offset_and_enforces_depth_cap() {
        let tmp = std::env::temp_dir().join(format!(
            "cleardiff_packfile_v2_synth_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let common_dir = tmp.join(".git");
        let pack_dir = common_dir.join("objects").join("pack");
        fs::create_dir_all(&pack_dir).unwrap();

        let base_sha = "1000000000000000000000000000000000000001";
        let empty_sha = "2000000000000000000000000000000000000002";
        let ofs_sha = "3000000000000000000000000000000000000003";
        let ref_sha = "4000000000000000000000000000000000000004";
        let tree_sha = "5000000000000000000000000000000000000005";
        let commit_sha = "6000000000000000000000000000000000000006";
        let tag_sha = "7000000000000000000000000000000000000007";

        // Base blob large enough (>200 compressed bytes) so OFS_DELTA distance exercises multi-byte
        // negative varint encoding (>= 128).
        let base_blob: Vec<u8> = (0..40)
            .map(|i| format!("line-{i:02}: clear-diff packfile payload #{:04x}\n", i * 7919))
            .collect::<String>()
            .into_bytes();

        // OFS_DELTA target: insert header + copy middle of base_blob + insert footer.
        let mut ofs_expected = Vec::new();
        ofs_expected.extend_from_slice(b"OFS-TOP\n");
        ofs_expected.extend_from_slice(&base_blob[20..260]);
        ofs_expected.extend_from_slice(b"OFS-END\n");

        let mut ofs_delta = Vec::new();
        encode_delta_varint(base_blob.len(), &mut ofs_delta);
        encode_delta_varint(ofs_expected.len(), &mut ofs_delta);
        encode_delta_insert(b"OFS-TOP\n", &mut ofs_delta);
        encode_delta_copy(20, 240, &mut ofs_delta);
        encode_delta_insert(b"OFS-END\n", &mut ofs_delta);

        // REF_DELTA target chained onto the OFS_DELTA object!
        let mut ref_expected = Vec::new();
        ref_expected.extend_from_slice(b"REF-WRAP:");
        ref_expected.extend_from_slice(&ofs_expected);
        ref_expected.extend_from_slice(b":DONE");

        let mut ref_delta = Vec::new();
        encode_delta_varint(ofs_expected.len(), &mut ref_delta);
        encode_delta_varint(ref_expected.len(), &mut ref_delta);
        encode_delta_insert(b"REF-WRAP:", &mut ref_delta);
        encode_delta_copy(0, ofs_expected.len(), &mut ref_delta);
        encode_delta_insert(b":DONE", &mut ref_delta);

        let mut tree_body = Vec::new();
        tree_body.extend_from_slice(b"100644 chained.txt\0");
        tree_body.extend_from_slice(&hex_to_20(ref_sha));

        let commit_body = format!(
            "tree {tree_sha}\nauthor Pack Tester <p@example.com> 1700000000 +0000\ncommitter Pack Tester <p@example.com> 1700000000 +0000\n\nSynthetic pack commit\n"
        );
        let tag_body = format!(
            "object {commit_sha}\ntype commit\ntag v-synth\ntagger Pack Tester <p@example.com> 1700000000 +0000\n\nAnnotated pack tag\n"
        );

        let mut pack = Vec::new();
        pack.extend_from_slice(&PACK_HEADER_MAGIC);
        pack.extend_from_slice(&2u32.to_be_bytes());
        pack.extend_from_slice(&7u32.to_be_bytes());

        let base_off = pack.len() as u64;
        pack.extend_from_slice(&encode_pack_obj_header(3, base_blob.len()));
        pack.extend_from_slice(&zlib_compress(&base_blob));

        let empty_off = pack.len() as u64;
        pack.extend_from_slice(&encode_pack_obj_header(3, 0));
        pack.extend_from_slice(&zlib_compress(&[]));

        let ofs_off = pack.len() as u64;
        let ofs_dist = ofs_off - base_off;
        assert!(
            ofs_dist >= 128,
            "expected multi-byte OFS_DELTA distance >= 128, got {ofs_dist}"
        );
        pack.extend_from_slice(&encode_pack_obj_header(6, ofs_delta.len()));
        pack.extend_from_slice(&encode_ofs_delta_dist(ofs_dist));
        pack.extend_from_slice(&zlib_compress(&ofs_delta));

        let ref_off = pack.len() as u64;
        pack.extend_from_slice(&encode_pack_obj_header(7, ref_delta.len()));
        pack.extend_from_slice(&hex_to_20(ofs_sha));
        pack.extend_from_slice(&zlib_compress(&ref_delta));

        let tree_off = pack.len() as u64;
        pack.extend_from_slice(&encode_pack_obj_header(2, tree_body.len()));
        pack.extend_from_slice(&zlib_compress(&tree_body));

        let commit_off = pack.len() as u64;
        pack.extend_from_slice(&encode_pack_obj_header(1, commit_body.len()));
        pack.extend_from_slice(&zlib_compress(commit_body.as_bytes()));

        let tag_off = pack.len() as u64;
        pack.extend_from_slice(&encode_pack_obj_header(4, tag_body.len()));
        pack.extend_from_slice(&zlib_compress(tag_body.as_bytes()));

        // Packfile 20-byte trailing checksum
        pack.extend_from_slice(&[0xCCu8; 20]);

        let idx = build_pack_idx_v2(
            &[
                (hex_to_20(base_sha), base_off),
                (hex_to_20(empty_sha), empty_off),
                (hex_to_20(ofs_sha), ofs_off),
                (hex_to_20(ref_sha), ref_off),
                (hex_to_20(tree_sha), tree_off),
                (hex_to_20(commit_sha), commit_off),
                (hex_to_20(tag_sha), tag_off),
            ],
            // Exercise MSB-flagged 64-bit large-offset table lookup on `tag_sha`!
            Some(hex_to_20(tag_sha)),
        );

        fs::write(pack_dir.join("pack-synth.pack"), &pack).unwrap();
        fs::write(pack_dir.join("pack-synth.idx"), &idx).unwrap();

        // Verify base blob, empty blob, OFS_DELTA, chained REF_DELTA, tree, commit, and 64-bit idx tag!
        assert_eq!(
            read_git_object(&common_dir, base_sha).unwrap(),
            ("blob".to_string(), base_blob)
        );
        assert_eq!(
            read_git_object(&common_dir, empty_sha).unwrap(),
            ("blob".to_string(), Vec::new())
        );
        assert_eq!(
            read_git_object(&common_dir, ofs_sha).unwrap(),
            ("blob".to_string(), ofs_expected)
        );
        assert_eq!(
            read_git_object(&common_dir, ref_sha).unwrap(),
            ("blob".to_string(), ref_expected.clone())
        );
        assert_eq!(
            read_git_object(&common_dir, tree_sha).unwrap(),
            ("tree".to_string(), tree_body)
        );
        assert_eq!(
            read_git_object(&common_dir, commit_sha).unwrap(),
            ("commit".to_string(), commit_body.into_bytes())
        );
        assert_eq!(
            read_git_object(&common_dir, tag_sha).unwrap(),
            ("tag".to_string(), tag_body.into_bytes())
        );
        assert!(matches!(
            read_git_object(&common_dir, "ffffffffffffffffffffffffffffffffffffffff"),
            Err(CoreError::NotFound(_))
        ));

        // Verify fallback blob reading through packed tag -> packed commit -> packed tree -> REF_DELTA -> OFS_DELTA -> base!
        fs::write(common_dir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::create_dir_all(common_dir.join("refs/heads")).unwrap();
        fs::create_dir_all(common_dir.join("refs/tags")).unwrap();
        fs::write(common_dir.join("refs/heads/main"), format!("{commit_sha}\n")).unwrap();
        fs::write(common_dir.join("refs/tags/v-synth"), format!("{tag_sha}\n")).unwrap();
        assert_eq!(
            read_blob_fallback(&tmp, "v-synth", "chained.txt").unwrap(),
            ref_expected
        );

        // Verify MAX_DELTA_DEPTH (32) enforcement via a 33-hop OFS_DELTA chain and a cyclic REF_DELTA.
        let mut deep_pack = Vec::new();
        deep_pack.extend_from_slice(&PACK_HEADER_MAGIC);
        deep_pack.extend_from_slice(&2u32.to_be_bytes());
        deep_pack.extend_from_slice(&35u32.to_be_bytes());

        let mut prev_off = deep_pack.len() as u64;
        deep_pack.extend_from_slice(&encode_pack_obj_header(3, 4));
        deep_pack.extend_from_slice(&zlib_compress(b"base"));

        let mut identity_delta = Vec::new();
        encode_delta_varint(4, &mut identity_delta);
        encode_delta_varint(4, &mut identity_delta);
        encode_delta_copy(0, 4, &mut identity_delta);
        let identity_z = zlib_compress(&identity_delta);

        let mut depth32_off = 0u64;
        let mut depth33_off = 0u64;
        for hop in 1..=33usize {
            let cur_off = deep_pack.len() as u64;
            let dist = cur_off - prev_off;
            deep_pack.extend_from_slice(&encode_pack_obj_header(6, identity_delta.len()));
            deep_pack.extend_from_slice(&encode_ofs_delta_dist(dist));
            deep_pack.extend_from_slice(&identity_z);
            prev_off = cur_off;
            if hop == 32 {
                depth32_off = cur_off;
            } else if hop == 33 {
                depth33_off = cur_off;
            }
        }
        let cycle_sha = "9900000000000000000000000000000000000099";
        let cycle_off = deep_pack.len() as u64;
        deep_pack.extend_from_slice(&encode_pack_obj_header(7, identity_delta.len()));
        deep_pack.extend_from_slice(&hex_to_20(cycle_sha));
        deep_pack.extend_from_slice(&identity_z);
        deep_pack.extend_from_slice(&[0xDDu8; 20]);

        let depth32_sha = "8800000000000000000000000000000000000032";
        let depth33_sha = "8800000000000000000000000000000000000033";
        let deep_idx = build_pack_idx_v2(
            &[
                (hex_to_20(depth32_sha), depth32_off),
                (hex_to_20(depth33_sha), depth33_off),
                (hex_to_20(cycle_sha), cycle_off),
            ],
            None,
        );
        fs::write(pack_dir.join("pack-deep.pack"), &deep_pack).unwrap();
        fs::write(pack_dir.join("pack-deep.idx"), &deep_idx).unwrap();

        assert_eq!(
            read_git_object(&common_dir, depth32_sha).unwrap(),
            ("blob".to_string(), b"base".to_vec())
        );
        assert!(matches!(
            read_git_object(&common_dir, depth33_sha),
            Err(CoreError::ParseError(_))
        ));
        assert!(matches!(
            read_git_object(&common_dir, cycle_sha),
            Err(CoreError::ParseError(_))
        ));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn reads_commits_trees_and_blobs_after_real_git_gc_removes_loose_objects() {
        let tmp = std::env::temp_dir().join(format!(
            "cleardiff_pure_git_gc_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let run_git = |args: &[&str]| -> String {
            let out = std::process::Command::new("git")
                .current_dir(&tmp)
                .args(args)
                .output()
                .expect("spawn git for packfile gc test");
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };

        run_git(&["init"]);
        run_git(&["symbolic-ref", "HEAD", "refs/heads/main"]);
        run_git(&["config", "user.name", "GC Pack Tester"]);
        run_git(&["config", "user.email", "gc@cleardiff.local"]);
        run_git(&["config", "core.autocrlf", "false"]);

        // Create multiple revisions with shared text so `git gc` produces real OFS_DELTA objects.
        let shared_body: String = (0..60)
            .map(|i| format!("row {i:03}: shared packfile content for delta compression\n"))
            .collect();
        let v1_text = format!("version 1\n{shared_body}tail v1\n");
        let v2_text = format!("version 2\n{shared_body}tail v2\n");
        let v3_text = format!("version 3\n{shared_body}tail v3\n");

        fs::create_dir_all(tmp.join("src")).unwrap();
        fs::write(tmp.join("src/data.txt"), &v1_text).unwrap();
        fs::write(tmp.join("empty.txt"), "").unwrap();
        run_git(&["add", "."]);
        run_git(&["commit", "-m", "Commit 1 base"]);
        run_git(&["tag", "-a", "v1.0", "-m", "Annotated tag v1.0"]);
        let c1_sha = run_git(&["rev-parse", "HEAD"]);

        fs::write(tmp.join("src/data.txt"), &v2_text).unwrap();
        run_git(&["add", "."]);
        run_git(&["commit", "-m", "Commit 2 delta"]);

        run_git(&["checkout", "-b", "feature/packed"]);
        fs::write(tmp.join("src/data.txt"), &v3_text).unwrap();
        run_git(&["add", "."]);
        run_git(&["commit", "-m", "Commit 3 feature"]);
        let head_sha = run_git(&["rev-parse", "HEAD"]);

        // Pack everything and remove all loose objects.
        run_git(&["gc", "--aggressive", "--prune=now"]);

        let objects_dir = tmp.join(".git").join("objects");
        let pack_dir = objects_dir.join("pack");
        let idx_count = fs::read_dir(&pack_dir)
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|ext| ext == "idx"))
            .count();
        assert!(idx_count >= 1, "expected at least one .idx file after git gc");

        // Confirm every two-hex loose-object fanout subdir is gone or empty.
        let mut loose_files = 0usize;
        for entry in fs::read_dir(&objects_dir).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.len() == 2 && name.bytes().all(|b| b.is_ascii_hexdigit()) && entry.path().is_dir()
            {
                loose_files += fs::read_dir(entry.path()).unwrap().flatten().count();
            }
        }
        assert_eq!(
            loose_files, 0,
            "expected zero loose objects remaining after git gc"
        );

        let common_dir = tmp.join(".git");
        // Loose reader cannot find the packed commit, but `read_git_object` reads it seamlessly!
        assert!(matches!(
            read_loose_object(&common_dir, &head_sha),
            Err(CoreError::NotFound(_))
        ));
        let (obj_type, commit_bytes) = read_git_object(&common_dir, &head_sha).unwrap();
        assert_eq!(obj_type, "commit");
        assert!(String::from_utf8_lossy(&commit_bytes).contains("Commit 3 feature"));

        // `inspect_repo_fallback` reads branches, tags, and all 3 packed commits!
        let info = inspect_repo_fallback(&tmp).unwrap();
        assert_eq!(info.current_branch, "feature/packed");
        assert_eq!(info.head_short_sha, &head_sha[..7]);
        assert!(info.local_branches.contains(&"main".to_string()));
        assert!(info.local_branches.contains(&"feature/packed".to_string()));
        assert!(info.tags.contains(&"v1.0".to_string()));
        assert_eq!(info.commits.len(), 3);
        assert_eq!(info.commits[0].subject, "Commit 3 feature");
        assert_eq!(info.commits[0].parents, vec![info.commits[1].hash.clone()]);
        assert_eq!(info.commits[0].refs, vec!["HEAD -> feature/packed".to_string()]);
        assert_eq!(info.commits[1].subject, "Commit 2 delta");
        assert_eq!(info.commits[1].parents, vec![c1_sha.clone()]);
        assert_eq!(info.commits[1].refs, vec!["main".to_string()]);
        assert_eq!(info.commits[2].subject, "Commit 1 base");
        assert_eq!(info.commits[2].hash, c1_sha);
        assert!(info.commits[2].parents.is_empty());
        assert_eq!(info.commits[2].refs, vec!["tag: v1.0".to_string()]);

        // `read_blob_fallback` reads blobs across HEAD, HEAD^, main, annotated tag v1.0, and INDEX!
        assert_eq!(
            read_blob_fallback(&tmp, "HEAD", "src/data.txt").unwrap(),
            v3_text.as_bytes()
        );
        assert_eq!(
            read_blob_fallback(&tmp, "HEAD^", "src/data.txt").unwrap(),
            v2_text.as_bytes()
        );
        assert_eq!(
            read_blob_fallback(&tmp, "main", "src/data.txt").unwrap(),
            v2_text.as_bytes()
        );
        assert_eq!(
            read_blob_fallback(&tmp, "v1.0", "src/data.txt").unwrap(),
            v1_text.as_bytes()
        );
        assert_eq!(
            read_blob_fallback(&tmp, REF_INDEX, "src/data.txt").unwrap(),
            v3_text.as_bytes()
        );
        assert!(read_blob_fallback(&tmp, "HEAD", "empty.txt")
            .unwrap()
            .is_empty());

        let _ = fs::remove_dir_all(&tmp);
    }
}
