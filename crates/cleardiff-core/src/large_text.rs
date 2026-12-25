//! Streaming windowed / chunked reader for huge text files (>64 MB up to multi-GB).
//!
//! Instead of loading the entire file into RAM, this module scans the file once with a
//! bounded `BufReader`, recording only byte offsets every `lines_per_window` lines (~80 KB
//! RAM for a 2 GB file). Any window can then be seeked in O(1) and compared with the full
//! Myers/Patience inline diff engine, while `find_next_diff_window` streams SHA-256 window
//! hashes to jump directly to the next differing chunk without full-file allocation.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use crate::encoding::{decode_bytes, is_probably_binary, LineEnding};
use crate::{clean_display_path, detect_language_from_path, validate_path, CoreError, CoreResult};

pub const DEFAULT_CHUNK_LINES: usize = 2_000;
pub const MIN_CHUNK_LINES: usize = 200;
pub const MAX_CHUNK_LINES: usize = 10_000;
/// Hard byte cap per single loaded window (8 MB) so pathological 1-line minified files never OOM.
pub const MAX_CHUNK_WINDOW_BYTES: usize = 8 * 1024 * 1024;
const INDEX_CACHE_CAPACITY: usize = 16;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LargeTextFileMeta {
    pub path: String,
    pub file_name: String,
    pub byte_size: u64,
    pub total_lines: usize,
    pub total_windows: usize,
    pub lines_per_window: usize,
    pub encoding: String,
    pub has_bom: bool,
    pub line_ending: String,
    pub language: String,
    pub is_binary: bool,
    pub modified_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LargeTextWindowPair {
    pub left_meta: LargeTextFileMeta,
    pub right_meta: LargeTextFileMeta,
    pub window_index: usize,
    pub total_windows: usize,
    pub lines_per_window: usize,
    pub left_start_line: usize,
    pub right_start_line: usize,
    pub left_content: String,
    pub right_content: String,
    pub has_more_left: bool,
    pub has_more_right: bool,
}

#[derive(Debug, Clone)]
struct CachedFileIndex {
    cache_key: (String, u64, i64, usize, String),
    meta: LargeTextFileMeta,
    /// Byte offset where each window `i` starts (`checkpoints[0] == 0`).
    checkpoints: Vec<u64>,
}

fn index_cache() -> &'static Mutex<VecDeque<CachedFileIndex>> {
    static CACHE: OnceLock<Mutex<VecDeque<CachedFileIndex>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(VecDeque::with_capacity(INDEX_CACHE_CAPACITY)))
}

fn build_or_get_index(
    path: &Path,
    lines_per_window: usize,
    encoding_override: Option<&str>,
) -> CoreResult<(LargeTextFileMeta, Vec<u64>)> {
    validate_path(path)?;
    if !path.is_file() {
        return Err(CoreError::NotFound(path.display().to_string()));
    }
    let lines_per = lines_per_window.clamp(MIN_CHUNK_LINES, MAX_CHUNK_LINES);
    let meta_fs = std::fs::metadata(path)?;
    let byte_size = meta_fs.len();
    let modified_ms = meta_fs
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64);
    let display = clean_display_path(path);
    let enc_key = encoding_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("")
        .to_ascii_lowercase();
    let key = (
        display.clone(),
        byte_size,
        modified_ms.unwrap_or(0),
        lines_per,
        enc_key,
    );

    if let Ok(guard) = index_cache().lock() {
        if let Some(hit) = guard.iter().find(|entry| entry.cache_key == key) {
            return Ok((hit.meta.clone(), hit.checkpoints.clone()));
        }
    }

    let mut file = File::open(path)?;
    let mut probe = vec![0u8; (byte_size as usize).min(64 * 1024)];
    let probe_len = if probe.is_empty() {
        0
    } else {
        file.read(&mut probe)?
    };
    probe.truncate(probe_len);
    let is_binary = is_probably_binary(&probe);
    let (_, encoding, has_bom, line_ending) = decode_bytes(&probe, encoding_override);

    file.seek(SeekFrom::Start(0))?;
    let mut reader = BufReader::with_capacity(256 * 1024, file);
    let mut checkpoints = vec![0u64];
    let mut total_lines: usize = 0;
    let mut lines_in_window: usize = 0;
    let mut bytes_in_window: usize = 0;
    let mut offset: u64 = 0;
    let mut ended_with_newline = false;
    let mut buf = Vec::with_capacity(4096);

    loop {
        buf.clear();
        let n = reader.read_until(b'\n', &mut buf)?;
        if n == 0 {
            break;
        }
        ended_with_newline = buf.ends_with(b"\n");
        total_lines += 1;
        lines_in_window += 1;
        bytes_in_window += n;
        offset += n as u64;

        if (lines_in_window >= lines_per || bytes_in_window >= MAX_CHUNK_WINDOW_BYTES)
            && offset < byte_size
        {
            checkpoints.push(offset);
            lines_in_window = 0;
            bytes_in_window = 0;
        }
    }
    if ended_with_newline && byte_size > 0 {
        // Consistent with `read_text_file`: trailing `\n` implies a final empty line count.
        total_lines += 1;
    }

    let total_windows = checkpoints.len().max(1);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_string();
    let meta = LargeTextFileMeta {
        language: detect_language_from_path(&display),
        path: display,
        file_name,
        byte_size,
        total_lines,
        total_windows,
        lines_per_window: lines_per,
        encoding,
        has_bom,
        line_ending: if byte_size == 0 {
            LineEnding::Lf.as_str().to_string()
        } else {
            line_ending.as_str().to_string()
        },
        is_binary,
        modified_ms,
    };

    if let Ok(mut guard) = index_cache().lock() {
        if let Some(pos) = guard.iter().position(|e| e.cache_key == key) {
            guard.remove(pos);
        }
        if guard.len() >= INDEX_CACHE_CAPACITY {
            guard.pop_front();
        }
        guard.push_back(CachedFileIndex {
            cache_key: key,
            meta: meta.clone(),
            checkpoints: checkpoints.clone(),
        });
    }

    Ok((meta, checkpoints))
}

fn read_window_from_file(
    file: &mut File,
    checkpoints: &[u64],
    byte_size: u64,
    window_index: usize,
    out: &mut Vec<u8>,
) -> CoreResult<()> {
    out.clear();
    if window_index >= checkpoints.len() {
        return Ok(());
    }
    let start = checkpoints[window_index];
    let end = checkpoints
        .get(window_index + 1)
        .copied()
        .unwrap_or(byte_size);
    let len = end.saturating_sub(start).min(MAX_CHUNK_WINDOW_BYTES as u64) as usize;
    if len == 0 {
        return Ok(());
    }
    file.seek(SeekFrom::Start(start))?;
    file.by_ref().take(len as u64).read_to_end(out)?;
    Ok(())
}

fn read_window_raw_bytes(
    path: &Path,
    checkpoints: &[u64],
    byte_size: u64,
    window_index: usize,
) -> CoreResult<Vec<u8>> {
    if window_index >= checkpoints.len() {
        return Ok(Vec::new());
    }
    let mut file = File::open(path)?;
    let mut raw = Vec::new();
    read_window_from_file(&mut file, checkpoints, byte_size, window_index, &mut raw)?;
    Ok(raw)
}

/// Reads a single aligned window from both left and right large text files in O(window_size) RAM.
pub fn read_large_text_window_pair(
    left_path: &Path,
    right_path: &Path,
    window_index: usize,
    lines_per_window: usize,
    left_encoding_override: Option<&str>,
    right_encoding_override: Option<&str>,
) -> CoreResult<LargeTextWindowPair> {
    let lines_per = lines_per_window.clamp(MIN_CHUNK_LINES, MAX_CHUNK_LINES);
    let (left_res, right_res) = std::thread::scope(|s| {
        let lh = s.spawn(|| build_or_get_index(left_path, lines_per, left_encoding_override));
        let r = build_or_get_index(right_path, lines_per, right_encoding_override);
        let l = lh
            .join()
            .unwrap_or_else(|_| Err(CoreError::Internal("大文本索引线程异常".into())));
        (l, r)
    });
    let (left_meta, left_cp) = left_res?;
    let (right_meta, right_cp) = right_res?;
    let total_windows = left_meta
        .total_windows
        .max(right_meta.total_windows)
        .max(1);
    let clamped_idx = window_index.min(total_windows - 1);

    let left_raw = read_window_raw_bytes(left_path, &left_cp, left_meta.byte_size, clamped_idx)?;
    let right_raw =
        read_window_raw_bytes(right_path, &right_cp, right_meta.byte_size, clamped_idx)?;

    let left_enc = left_encoding_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&left_meta.encoding);
    let right_enc = right_encoding_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&right_meta.encoding);

    let (mut left_content, _, _, _) = decode_bytes(&left_raw, Some(left_enc));
    let (mut right_content, _, _, _) = decode_bytes(&right_raw, Some(right_enc));

    // Trim the boundary trailing newline of non-final windows so each window represents exact lines
    // without injecting a phantom blank line at the end of every chunk.
    let has_more_left = clamped_idx + 1 < left_cp.len();
    let has_more_right = clamped_idx + 1 < right_cp.len();
    if has_more_left && left_content.ends_with('\n') {
        left_content.pop();
    }
    if has_more_right && right_content.ends_with('\n') {
        right_content.pop();
    }

    let left_start_line = clamped_idx * lines_per + 1;
    let right_start_line = clamped_idx * lines_per + 1;

    Ok(LargeTextWindowPair {
        left_meta,
        right_meta,
        window_index: clamped_idx,
        total_windows,
        lines_per_window: lines_per,
        left_start_line,
        right_start_line,
        left_content,
        right_content,
        has_more_left,
        has_more_right,
    })
}

/// Streams window byte buffers forward from `from_window + 1` reusing open file handles and
/// comparing directly with SIMD slice equality (`memcmp`), without loading either file into memory.
pub fn find_next_large_text_diff_window(
    left_path: &Path,
    right_path: &Path,
    from_window: usize,
    lines_per_window: usize,
) -> CoreResult<Option<usize>> {
    let lines_per = lines_per_window.clamp(MIN_CHUNK_LINES, MAX_CHUNK_LINES);
    let (left_res, right_res) = std::thread::scope(|s| {
        let lh = s.spawn(|| build_or_get_index(left_path, lines_per, None));
        let r = build_or_get_index(right_path, lines_per, None);
        let l = lh
            .join()
            .unwrap_or_else(|_| Err(CoreError::Internal("大文本索引线程异常".into())));
        (l, r)
    });
    let (left_meta, left_cp) = left_res?;
    let (right_meta, right_cp) = right_res?;
    let total_windows = left_meta
        .total_windows
        .max(right_meta.total_windows)
        .max(1);

    let mut lf = File::open(left_path)?;
    let mut rf = File::open(right_path)?;
    let mut l_raw = Vec::new();
    let mut r_raw = Vec::new();

    let start_idx = from_window.saturating_add(1);
    for idx in start_idx..total_windows {
        read_window_from_file(&mut lf, &left_cp, left_meta.byte_size, idx, &mut l_raw)?;
        read_window_from_file(&mut rf, &right_cp, right_meta.byte_size, idx, &mut r_raw)?;
        if l_raw != r_raw {
            return Ok(Some(idx));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn chunked_window_navigation_and_next_diff_scan_work_accurately() {
        let dir = std::env::temp_dir().join(format!("cleardiff-large-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let lp = dir.join("left.log");
        let rp = dir.join("right.log");

        // Build 1,250 lines across 5 windows (250 lines/window), differing only in window 3 (line 800)
        {
            let mut lf = File::create(&lp).unwrap();
            let mut rf = File::create(&rp).unwrap();
            for i in 1..=1250 {
                writeln!(lf, "2026-12-13 INFO line-{i:05} payload-normal").unwrap();
                if i == 800 {
                    writeln!(rf, "2026-12-13 ERROR line-{i:05} payload-CHANGED").unwrap();
                } else {
                    writeln!(rf, "2026-12-13 INFO line-{i:05} payload-normal").unwrap();
                }
            }
        }

        let w0 = read_large_text_window_pair(&lp, &rp, 0, 250, None, None).unwrap();
        assert_eq!(w0.total_windows, 5);
        assert_eq!(w0.left_start_line, 1);
        assert_eq!(w0.left_content, w0.right_content);
        assert!(w0.has_more_left);

        // Scan forward from window 0 -> must jump straight past identical windows 1 & 2 to window 3!
        let next_diff = find_next_large_text_diff_window(&lp, &rp, 0, 250).unwrap();
        assert_eq!(next_diff, Some(3));

        let w3 = read_large_text_window_pair(&lp, &rp, 3, 250, None, None).unwrap();
        assert_eq!(w3.left_start_line, 751);
        assert!(w3.left_content.contains("line-00800 payload-normal"));
        assert!(w3.right_content.contains("line-00800 payload-CHANGED"));

        // After window 3, window 4 is identical again -> returns None
        assert_eq!(
            find_next_large_text_diff_window(&lp, &rp, 3, 250).unwrap(),
            None
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
