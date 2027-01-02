//! Streaming windowed / chunked reader, anchor-aligned comparator, streaming search,
//! atomic line-range editor, and unified patch exporter for huge text files (>64 MB up to multi-GB).
//!
//! Instead of loading the entire file into RAM, this module scans the file once with a
//! bounded `BufReader`, recording byte offsets every `lines_per_window` lines (~80 KB
//! RAM for a 2 GB file), per-window rolling hashes, and content-defined sparse 3-line
//! shingle anchors (<= 1 MB RAM). Subsequent windows re-synchronize automatically when
//! insertions or deletions occur earlier in either file.

use std::collections::{HashMap, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use crate::encoding::{
    decode_bytes, decode_bytes_probe, encode_text, is_probably_binary,
    trim_incomplete_trailing_utf8, LineEnding,
};
use crate::{
    clean_display_path, create_bak_backup_if_enabled, detect_language_from_path, resolve_user_path,
    validate_path, CoreError, CoreResult,
};

pub const DEFAULT_CHUNK_LINES: usize = 2_000;
pub const MIN_CHUNK_LINES: usize = 200;
pub const MAX_CHUNK_LINES: usize = 10_000;
/// Hard byte cap per single loaded window (8 MB) so pathological 1-line minified files never OOM.
pub const MAX_CHUNK_WINDOW_BYTES: usize = 8 * 1024 * 1024;

const INDEX_CACHE_CAPACITY: usize = 16;
const INITIAL_ANCHOR_MASK: u64 = 0x0F; // ~1 in 16 lines initially; downsamples dynamically on multi-GB files
const MAX_ANCHORS: usize = 65_536;
const MAX_ANCHOR_DUP: usize = 8;
const MAX_SEARCH_MATCHES_CAP: usize = 10_000;
const MAX_SEARCH_LINE_BYTES: usize = 1024 * 1024;
const MAX_LINE_PREVIEW_CHARS: usize = 240;
const MAX_REGEX_PATTERN_LEN: usize = 1_024;
const MAX_NFA_STATES: usize = 2_048;
const MAX_QUANTIFIER_REPEAT: usize = 256;
const MAX_WINDOW_MYERS_D: usize = 1_024;
const MAX_INLINE_DIFF_CHARS: usize = 2_048;
const MAX_INLINE_MYERS_D: usize = 256;

static STREAM_TMP_COUNTER: AtomicU64 = AtomicU64::new(1);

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
    #[serde(default)]
    pub resync_delta_lines: i64,
    pub left_content: String,
    pub right_content: String,
    pub has_more_left: bool,
    pub has_more_right: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LargeTextSearchMatch {
    /// 1-based line number in the file.
    pub line_number: usize,
    /// 0-based window index containing this line (under `DEFAULT_CHUNK_LINES`).
    pub window_index: usize,
    /// 0-based byte offset of the line start in the file.
    pub byte_offset: u64,
    /// 0-based character column of the match start within the line.
    pub column: usize,
    /// Character length of the matched substring.
    pub match_len: usize,
    /// Excerpt of the matching line (safely capped for minified files).
    pub line_preview: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LargeTextSearchResult {
    pub path: String,
    pub query: String,
    pub matches: Vec<LargeTextSearchMatch>,
    pub scanned_lines: usize,
    pub total_matches_found: usize,
    pub truncated: bool,
    pub next_start_line: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LargeTextLineEdit {
    /// 1-based inclusive start line in the original file.
    pub start_line: usize,
    /// 1-based exclusive end line in the original file (`start_line == end_line` inserts before `start_line`).
    pub end_line: usize,
    /// Replacement lines without trailing `\r`/`\n` (empty deletes the range `[start_line, end_line)`).
    pub new_lines: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LargeTextEditSummary {
    pub path: String,
    pub edits_applied: usize,
    pub lines_removed: usize,
    pub lines_inserted: usize,
    pub new_byte_size: u64,
    pub new_total_lines: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LargeTextPatchSummary {
    pub output_path: String,
    pub hunks_written: usize,
    pub lines_added: usize,
    pub lines_removed: usize,
    pub windows_compared: usize,
    pub differing_windows: usize,
    pub bytes_written: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LargeTextReplaceReport {
    pub path: String,
    pub query: String,
    pub replacement: String,
    pub replacements_made: usize,
    pub lines_modified: usize,
    pub lines_scanned: usize,
    pub truncated: bool,
    pub new_byte_size: u64,
    pub backup_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LargeInlineSpan {
    /// `"equal"`, `"delete"`, or `"insert"`.
    pub kind: String,
    pub text: String,
    pub start_char: usize,
    pub end_char: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LargeThreeWayRowStatus {
    Equal,
    LeftChanged,
    RightChanged,
    BothSame,
    Conflict,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LargeThreeWayRow {
    pub row_index: usize,
    pub base_line_no: Option<usize>,
    pub left_line_no: Option<usize>,
    pub right_line_no: Option<usize>,
    pub base_text: String,
    pub left_text: String,
    pub right_text: String,
    pub status: LargeThreeWayRowStatus,
    pub is_conflict: bool,
    pub left_inline_spans: Vec<LargeInlineSpan>,
    pub right_inline_spans: Vec<LargeInlineSpan>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LargeTextThreeWayWindow {
    pub base_meta: LargeTextFileMeta,
    pub left_meta: LargeTextFileMeta,
    pub right_meta: LargeTextFileMeta,
    pub window_index: usize,
    pub total_windows: usize,
    pub lines_per_window: usize,
    pub base_start_line: usize,
    pub left_start_line: usize,
    pub right_start_line: usize,
    pub left_resync_delta: i64,
    pub right_resync_delta: i64,
    pub base_lines: Vec<String>,
    pub left_lines: Vec<String>,
    pub right_lines: Vec<String>,
    pub rows: Vec<LargeThreeWayRow>,
    pub conflict_count: usize,
    pub left_change_count: usize,
    pub right_change_count: usize,
    pub both_same_count: usize,
    pub has_more_base: bool,
    pub has_more_left: bool,
    pub has_more_right: bool,
}

#[derive(Debug, Clone)]
struct LargeTextFileIndex {
    cache_key: (String, u64, i64, usize, String),
    meta: LargeTextFileMeta,
    /// Byte offset where each window `i` starts (`checkpoints[0] == 0`).
    checkpoints: Vec<u64>,
    /// 0-based line record index where each window `i` starts (`checkpoint_lines[0] == 0`).
    checkpoint_lines: Vec<usize>,
    /// Count of physical line records read via `read_until(b'\n')`.
    line_records: usize,
    /// Whether the original file ended with `\n`.
    ended_with_newline: bool,
    /// Per-window 64-bit content hash for fast window mismatch detection.
    window_hashes: Vec<u64>,
    /// Content-defined sparse anchor fingerprints `(line_index_0based, shingle_hash)`.
    anchors: Vec<(usize, u64)>,
}

#[derive(Debug, Clone, Copy)]
struct AlignedWindowSpan {
    left_start: usize,
    left_end: usize,
    right_start: usize,
    right_end: usize,
    resync_delta: i64,
}

fn index_cache() -> &'static Mutex<VecDeque<LargeTextFileIndex>> {
    static CACHE: OnceLock<Mutex<VecDeque<LargeTextFileIndex>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(VecDeque::with_capacity(INDEX_CACHE_CAPACITY)))
}

fn invalidate_index_cache_for(display_path: &str) {
    if let Ok(mut guard) = index_cache().lock() {
        guard.retain(|entry| entry.meta.path != display_path);
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn mix64(mut x: u64) -> u64 {
    x ^= x >> 30;
    x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

fn strip_raw_eol(line: &[u8]) -> &[u8] {
    let without_lf = line.strip_suffix(b"\n").unwrap_or(line);
    without_lf.strip_suffix(b"\r").unwrap_or(without_lf)
}

fn combine_shingle_hash(h2: u64, h1: u64, h0: u64) -> u64 {
    let folded = h2
        .rotate_left(17)
        .wrapping_mul(0x9e37_79b9_7f4a_7c15)
        ^ h1.rotate_left(31)
            .wrapping_mul(0xc2b2_ae3d_27d4_eb4f)
        ^ h0;
    mix64(folded)
}

fn is_utf8_encoding_label(enc: &str) -> bool {
    let upper = enc.trim().to_ascii_uppercase();
    matches!(upper.as_str(), "UTF-8" | "UTF8" | "UTF-8 BOM" | "UTF-8-BOM" | "UTF8-BOM")
}

fn is_utf16_encoding_label(enc: &str) -> bool {
    let upper = enc.trim().to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "UTF-16 LE" | "UTF-16LE" | "UTF-16 BE" | "UTF-16BE"
    )
}

fn bom_bytes_for(enc: &str, has_bom: bool) -> &'static [u8] {
    if !has_bom {
        return &[];
    }
    let upper = enc.trim().to_ascii_uppercase();
    match upper.as_str() {
        "UTF-16 LE" | "UTF-16LE" => &[0xFF, 0xFE],
        "UTF-16 BE" | "UTF-16BE" => &[0xFE, 0xFF],
        "UTF-8" | "UTF8" | "UTF-8 BOM" | "UTF-8-BOM" | "UTF8-BOM" => &[0xEF, 0xBB, 0xBF],
        _ => &[],
    }
}

fn read_probe_prefix(file: &mut File, byte_size: u64) -> io::Result<Vec<u8>> {
    let probe_cap = (byte_size as usize).min(64 * 1024);
    let mut probe = vec![0u8; probe_cap];
    let mut filled = 0usize;
    while filled < probe_cap {
        let n = file.read(&mut probe[filled..])?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    probe.truncate(filled);
    Ok(probe)
}

fn build_or_get_index(
    path: &Path,
    lines_per_window: usize,
    encoding_override: Option<&str>,
) -> CoreResult<LargeTextFileIndex> {
    validate_path(path)?;
    if !path.is_file() {
        return Err(CoreError::NotFound(path.display().to_string()));
    }
    let lines_per = lines_per_window.clamp(MIN_CHUNK_LINES, MAX_CHUNK_LINES);
    let meta_fs = fs::metadata(path)?;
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
            return Ok(hit.clone());
        }
    }

    let mut file = File::open(path)?;
    let probe = read_probe_prefix(&mut file, byte_size)?;
    let is_binary = is_probably_binary(&probe);
    let is_eof = probe.len() as u64 == byte_size;
    let (_, encoding, has_bom, line_ending) = decode_bytes_probe(&probe, is_eof, encoding_override);

    file.seek(SeekFrom::Start(0))?;
    let mut reader = BufReader::with_capacity(256 * 1024, file);
    let mut checkpoints = vec![0u64];
    let mut checkpoint_lines = vec![0usize];
    let mut window_hashes: Vec<u64> = Vec::new();
    let mut anchors: Vec<(usize, u64)> = Vec::new();
    let mut anchor_mask: u64 = INITIAL_ANCHOR_MASK;

    let mut line_records: usize = 0;
    let mut lines_in_window: usize = 0;
    let mut bytes_in_window: usize = 0;
    let mut offset: u64 = 0;
    let mut ended_with_newline = false;
    let mut current_win_hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h_prev2: u64 = 0;
    let mut h_prev1: u64 = 0;
    let mut buf = Vec::with_capacity(4096);

    loop {
        buf.clear();
        let n = reader.read_until(b'\n', &mut buf)?;
        if n == 0 {
            break;
        }
        let line_idx = line_records;
        ended_with_newline = buf.ends_with(b"\n");

        // Update per-window rolling hash on raw line bytes.
        let raw_line_hash = fnv1a_64(&buf);
        current_win_hash ^= raw_line_hash;
        current_win_hash = current_win_hash.wrapping_mul(0x0000_0100_0000_01b3);

        // Update content-defined sparse 3-line shingle anchor fingerprints.
        let norm_bytes = strip_raw_eol(&buf);
        let norm_hash = fnv1a_64(norm_bytes);
        if line_idx >= 2 && !norm_bytes.is_empty() {
            let shingle = combine_shingle_hash(h_prev2, h_prev1, norm_hash);
            if (shingle & anchor_mask) == 0 {
                anchors.push((line_idx, shingle));
                if anchors.len() >= MAX_ANCHORS {
                    anchor_mask = (anchor_mask << 1) | 1;
                    anchors.retain(|&(_, h)| (h & anchor_mask) == 0);
                }
            }
        }
        h_prev2 = h_prev1;
        h_prev1 = norm_hash;

        line_records += 1;
        lines_in_window += 1;
        bytes_in_window += n;
        offset += n as u64;

        if (lines_in_window >= lines_per || bytes_in_window >= MAX_CHUNK_WINDOW_BYTES)
            && offset < byte_size
        {
            window_hashes.push(current_win_hash);
            current_win_hash = 0xcbf2_9ce4_8422_2325;
            checkpoints.push(offset);
            checkpoint_lines.push(line_records);
            lines_in_window = 0;
            bytes_in_window = 0;
        }
    }
    window_hashes.push(current_win_hash);

    let total_lines = if ended_with_newline && byte_size > 0 {
        // Consistent with `read_text_file`: trailing `\n` implies a final empty line count.
        line_records + 1
    } else {
        line_records
    };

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

    let idx = LargeTextFileIndex {
        cache_key: key.clone(),
        meta,
        checkpoints,
        checkpoint_lines,
        line_records,
        ended_with_newline,
        window_hashes,
        anchors,
    };

    if let Ok(mut guard) = index_cache().lock() {
        if let Some(pos) = guard.iter().position(|e| e.cache_key == key) {
            guard.remove(pos);
        }
        if guard.len() >= INDEX_CACHE_CAPACITY {
            guard.pop_front();
        }
        guard.push_back(idx.clone());
    }

    Ok(idx)
}

#[derive(Default)]
struct RightAnchorBucket {
    positions: Vec<usize>,
    saturated: bool,
}

fn vote_window_delta(
    left_anchors: &[(usize, u64)],
    left_counts: &HashMap<u64, u8>,
    right_map: &HashMap<u64, RightAnchorBucket>,
    lo_line: usize,
    hi_line: usize,
    prev_delta: i64,
) -> Option<i64> {
    let start_pos = left_anchors.partition_point(|&(ln, _)| ln < lo_line);
    let end_pos = left_anchors.partition_point(|&(ln, _)| ln < hi_line);
    if start_pos >= end_pos {
        return None;
    }

    let mut votes: HashMap<i64, i64> = HashMap::new();
    for &(l_line, h) in &left_anchors[start_pos..end_pos] {
        let l_count = left_counts.get(&h).copied().unwrap_or(0);
        if l_count == 0 || usize::from(l_count) > MAX_ANCHOR_DUP {
            continue;
        }
        let Some(bucket) = right_map.get(&h) else {
            continue;
        };
        if bucket.saturated || bucket.positions.is_empty() {
            continue;
        }
        let weight: i64 = if l_count == 1 && bucket.positions.len() == 1 {
            4
        } else {
            1
        };
        for &r_line in &bucket.positions {
            let delta = r_line as i64 - l_line as i64;
            *votes.entry(delta).or_insert(0) += weight;
        }
    }

    let mut best: Option<(i64, i64)> = None;
    for (delta, score) in votes {
        if score < 2 {
            continue;
        }
        let better = match best {
            None => true,
            Some((b_delta, b_score)) => {
                score > b_score
                    || (score == b_score
                        && (delta - prev_delta).unsigned_abs()
                            < (b_delta - prev_delta).unsigned_abs())
                    || (score == b_score
                        && (delta - prev_delta).unsigned_abs()
                            == (b_delta - prev_delta).unsigned_abs()
                        && delta.unsigned_abs() < b_delta.unsigned_abs())
            }
        };
        if better {
            best = Some((delta, score));
        }
    }
    best.map(|(delta, _)| delta)
}

fn compute_aligned_windows(
    left_idx: &LargeTextFileIndex,
    right_idx: &LargeTextFileIndex,
    lines_per: usize,
    enable_anchor_resync: bool,
) -> Vec<AlignedWindowSpan> {
    if !enable_anchor_resync {
        let total = left_idx
            .checkpoints
            .len()
            .max(right_idx.checkpoints.len())
            .max(1);
        let mut spans = Vec::with_capacity(total);
        for w in 0..total {
            let l_start = left_idx
                .checkpoint_lines
                .get(w)
                .copied()
                .unwrap_or(left_idx.line_records);
            let l_end = left_idx
                .checkpoint_lines
                .get(w + 1)
                .copied()
                .unwrap_or(left_idx.line_records);
            let r_start = right_idx
                .checkpoint_lines
                .get(w)
                .copied()
                .unwrap_or(right_idx.line_records);
            let r_end = right_idx
                .checkpoint_lines
                .get(w + 1)
                .copied()
                .unwrap_or(right_idx.line_records);
            spans.push(AlignedWindowSpan {
                left_start: l_start,
                left_end: l_end,
                right_start: r_start,
                right_end: r_end,
                resync_delta: r_start as i64 - l_start as i64,
            });
        }
        return spans;
    }

    let mut left_counts: HashMap<u64, u8> = HashMap::with_capacity(left_idx.anchors.len());
    for &(_, h) in &left_idx.anchors {
        let c = left_counts.entry(h).or_insert(0);
        *c = c.saturating_add(1);
    }

    let mut right_map: HashMap<u64, RightAnchorBucket> =
        HashMap::with_capacity(right_idx.anchors.len());
    for &(r_line, h) in &right_idx.anchors {
        let bucket = right_map.entry(h).or_default();
        if bucket.saturated {
            continue;
        }
        if bucket.positions.len() >= MAX_ANCHOR_DUP {
            bucket.positions.clear();
            bucket.saturated = true;
        } else {
            bucket.positions.push(r_line);
        }
    }

    let left_wins = left_idx.checkpoints.len().max(1);
    let mut r_starts = vec![0usize; left_wins];
    let mut prev_delta: i64 = 0;

    for w in 1..left_wins {
        let l_start = left_idx.checkpoint_lines[w];
        let l_end = left_idx
            .checkpoint_lines
            .get(w + 1)
            .copied()
            .unwrap_or(left_idx.line_records);

        let voted = vote_window_delta(
            &left_idx.anchors,
            &left_counts,
            &right_map,
            l_start,
            l_end,
            prev_delta,
        )
        .or_else(|| {
            vote_window_delta(
                &left_idx.anchors,
                &left_counts,
                &right_map,
                l_start.saturating_sub(lines_per),
                l_end.saturating_add(lines_per).min(left_idx.line_records),
                prev_delta,
            )
        });

        let chosen_delta = voted.unwrap_or(prev_delta);
        prev_delta = chosen_delta;

        let raw_r = (l_start as i64 + chosen_delta).clamp(0, right_idx.line_records as i64) as usize;
        r_starts[w] = raw_r.max(r_starts[w - 1]);
    }

    let max_right_span = lines_per.saturating_mul(2).max(1);
    let mut spans = Vec::with_capacity(left_wins);
    for w in 0..left_wins {
        let l_start = left_idx
            .checkpoint_lines
            .get(w)
            .copied()
            .unwrap_or(left_idx.line_records);
        let l_end = left_idx
            .checkpoint_lines
            .get(w + 1)
            .copied()
            .unwrap_or(left_idx.line_records);
        let r_start = r_starts[w];
        let next_r = if w + 1 < left_wins {
            r_starts[w + 1]
        } else {
            right_idx.line_records
        };

        if next_r <= r_start.saturating_add(max_right_span) {
            spans.push(AlignedWindowSpan {
                left_start: l_start,
                left_end: l_end,
                right_start: r_start,
                right_end: next_r,
                resync_delta: r_start as i64 - l_start as i64,
            });
        } else {
            let first_r_end = r_start.saturating_add(lines_per).min(next_r);
            spans.push(AlignedWindowSpan {
                left_start: l_start,
                left_end: l_end,
                right_start: r_start,
                right_end: first_r_end,
                resync_delta: r_start as i64 - l_start as i64,
            });
            let mut cursor = first_r_end;
            while cursor < next_r {
                let chunk_end = cursor.saturating_add(lines_per).min(next_r);
                spans.push(AlignedWindowSpan {
                    left_start: l_end,
                    left_end: l_end,
                    right_start: cursor,
                    right_end: chunk_end,
                    resync_delta: cursor as i64 - l_end as i64,
                });
                cursor = chunk_end;
            }
        }
    }

    if spans.is_empty() {
        spans.push(AlignedWindowSpan {
            left_start: 0,
            left_end: 0,
            right_start: 0,
            right_end: 0,
            resync_delta: 0,
        });
    }
    spans
}

fn trim_capped_bytes_for_encoding(raw: &mut Vec<u8>, encoding: &str) {
    if is_utf8_encoding_label(encoding) {
        let safe_len = trim_incomplete_trailing_utf8(raw).len();
        raw.truncate(safe_len);
    } else if is_utf16_encoding_label(encoding) {
        raw.truncate(raw.len() & !1);
    }
}

/// Reads raw bytes covering 0-based line records `[start_line, end_line)` capped at
/// `MAX_CHUNK_WINDOW_BYTES`. Returns `true` when truncated at the byte cap.
fn read_line_range_from_file(
    file: &mut File,
    idx: &LargeTextFileIndex,
    start_line: usize,
    end_line: usize,
    out: &mut Vec<u8>,
) -> CoreResult<bool> {
    out.clear();
    if start_line >= end_line || start_line >= idx.line_records {
        return Ok(false);
    }
    let clamped_end = end_line.min(idx.line_records);

    // Fast path: exact checkpoint boundary match avoids line-by-line scan.
    let cp_idx = idx
        .checkpoint_lines
        .partition_point(|&ln| ln <= start_line)
        .saturating_sub(1);
    let cp_start_line = idx.checkpoint_lines[cp_idx];
    let cp_next_line = idx
        .checkpoint_lines
        .get(cp_idx + 1)
        .copied()
        .unwrap_or(idx.line_records);

    if start_line == cp_start_line && clamped_end == cp_next_line {
        let start_off = idx.checkpoints[cp_idx];
        let end_off = idx
            .checkpoints
            .get(cp_idx + 1)
            .copied()
            .unwrap_or(idx.meta.byte_size);
        let span_bytes = end_off.saturating_sub(start_off);
        let capped = span_bytes > MAX_CHUNK_WINDOW_BYTES as u64;
        let len = span_bytes.min(MAX_CHUNK_WINDOW_BYTES as u64);
        if len == 0 {
            return Ok(false);
        }
        file.seek(SeekFrom::Start(start_off))?;
        Read::by_ref(file).take(len).read_to_end(out)?;
        return Ok(capped);
    }

    // General path: seek to nearest preceding checkpoint and stream the target line slice.
    file.seek(SeekFrom::Start(idx.checkpoints[cp_idx]))?;
    let mut reader = BufReader::with_capacity(64 * 1024, Read::by_ref(file));
    let mut scratch = Vec::with_capacity(512);

    let skip_lines = start_line.saturating_sub(cp_start_line);
    for _ in 0..skip_lines {
        scratch.clear();
        let n = reader.read_until(b'\n', &mut scratch)?;
        if n == 0 {
            return Ok(false);
        }
    }

    let wanted_lines = clamped_end.saturating_sub(start_line);
    let mut capped = false;
    for _ in 0..wanted_lines {
        scratch.clear();
        let n = reader.read_until(b'\n', &mut scratch)?;
        if n == 0 {
            break;
        }
        if out.len().saturating_add(n) > MAX_CHUNK_WINDOW_BYTES {
            let remain = MAX_CHUNK_WINDOW_BYTES.saturating_sub(out.len());
            out.extend_from_slice(&scratch[..remain]);
            capped = true;
            break;
        }
        out.extend_from_slice(&scratch);
    }

    Ok(capped)
}

/// Reads a single anchor-aligned window from both left and right large text files in O(window_size) RAM.
///
/// Sparse content-defined 3-line anchors automatically re-synchronize `left_start_line` and
/// `right_start_line` so early insertions or deletions never shift all downstream windows out of sync.
pub fn read_large_text_window_pair(
    left_path: &Path,
    right_path: &Path,
    window_index: usize,
    lines_per_window: usize,
    left_encoding_override: Option<&str>,
    right_encoding_override: Option<&str>,
) -> CoreResult<LargeTextWindowPair> {
    read_large_text_window_pair_aligned(
        left_path,
        right_path,
        window_index,
        lines_per_window,
        left_encoding_override,
        right_encoding_override,
        true,
    )
}

/// Reads a single window pair from both large text files with explicit control over sparse-anchor
/// re-synchronization (`enable_anchor_resync`).
pub fn read_large_text_window_pair_aligned(
    left_path: &Path,
    right_path: &Path,
    window_index: usize,
    lines_per_window: usize,
    left_encoding_override: Option<&str>,
    right_encoding_override: Option<&str>,
    enable_anchor_resync: bool,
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
    let left_idx = left_res?;
    let right_idx = right_res?;

    let spans = compute_aligned_windows(&left_idx, &right_idx, lines_per, enable_anchor_resync);
    let total_windows = spans.len().max(1);
    let clamped_idx = window_index.min(total_windows - 1);
    let span = spans[clamped_idx];

    let left_enc = left_encoding_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&left_idx.meta.encoding);
    let right_enc = right_encoding_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&right_idx.meta.encoding);

    let mut lf = File::open(left_path)?;
    let mut rf = File::open(right_path)?;
    let mut left_raw = Vec::new();
    let mut right_raw = Vec::new();
    let left_capped =
        read_line_range_from_file(&mut lf, &left_idx, span.left_start, span.left_end, &mut left_raw)?;
    let right_capped = read_line_range_from_file(
        &mut rf,
        &right_idx,
        span.right_start,
        span.right_end,
        &mut right_raw,
    )?;

    if left_capped {
        trim_capped_bytes_for_encoding(&mut left_raw, left_enc);
    }
    if right_capped {
        trim_capped_bytes_for_encoding(&mut right_raw, right_enc);
    }

    let (mut left_content, _, _, _) = decode_bytes(&left_raw, Some(left_enc));
    let (mut right_content, _, _, _) = decode_bytes(&right_raw, Some(right_enc));

    // Trim the boundary trailing newline of non-final windows so each window represents exact lines
    // without injecting a phantom blank line at the end of every chunk.
    let has_more_left = span.left_end < left_idx.line_records;
    let has_more_right = span.right_end < right_idx.line_records;
    if has_more_left && left_content.ends_with('\n') {
        left_content.pop();
    }
    if has_more_right && right_content.ends_with('\n') {
        right_content.pop();
    }

    let left_start_line = span.left_start + 1;
    let right_start_line = span.right_start + 1;

    Ok(LargeTextWindowPair {
        left_meta: left_idx.meta,
        right_meta: right_idx.meta,
        window_index: clamped_idx,
        total_windows,
        lines_per_window: lines_per,
        left_start_line,
        right_start_line,
        resync_delta_lines: span.resync_delta,
        left_content,
        right_content,
        has_more_left,
        has_more_right,
    })
}

/// Streams anchor-aligned window byte buffers forward from `from_window + 1`, reusing open file
/// handles and skipping identical re-synchronized windows without loading either file into RAM.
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
    let left_idx = left_res?;
    let right_idx = right_res?;
    let spans = compute_aligned_windows(&left_idx, &right_idx, lines_per, true);

    let mut lf = File::open(left_path)?;
    let mut rf = File::open(right_path)?;
    let mut l_raw = Vec::new();
    let mut r_raw = Vec::new();

    let start_idx = from_window.saturating_add(1);
    for (idx, span) in spans.iter().enumerate().skip(start_idx) {
        // O(1) quick mismatch shortcut when window aligns with raw checkpoints on both sides.
        if span.resync_delta == 0
            && idx < left_idx.window_hashes.len()
            && idx < right_idx.window_hashes.len()
            && span.left_start == left_idx.checkpoint_lines[idx]
            && span.right_start == right_idx.checkpoint_lines[idx]
            && span.left_end
                == left_idx
                    .checkpoint_lines
                    .get(idx + 1)
                    .copied()
                    .unwrap_or(left_idx.line_records)
            && span.right_end
                == right_idx
                    .checkpoint_lines
                    .get(idx + 1)
                    .copied()
                    .unwrap_or(right_idx.line_records)
            && left_idx.window_hashes[idx] != right_idx.window_hashes[idx]
        {
            return Ok(Some(idx));
        }

        read_line_range_from_file(&mut lf, &left_idx, span.left_start, span.left_end, &mut l_raw)?;
        read_line_range_from_file(
            &mut rf,
            &right_idx,
            span.right_start,
            span.right_end,
            &mut r_raw,
        )?;
        if l_raw != r_raw {
            return Ok(Some(idx));
        }
    }
    Ok(None)
}

// ============================================================================
// Pure-Rust Linear-Time Thompson NFA Regex Engine (Zero Backtracking / ReDoS-Safe)
// ============================================================================

#[derive(Debug, Clone)]
enum CharClassItem {
    Single(char),
    Range(char, char),
    Digit,
    NotDigit,
    Word,
    NotWord,
    Space,
    NotSpace,
}

#[derive(Debug, Clone)]
struct CharClass {
    negated: bool,
    case_insensitive: bool,
    items: Vec<CharClassItem>,
}

fn fold_char(ch: char) -> char {
    if ch.is_ascii() {
        ch.to_ascii_lowercase()
    } else {
        ch.to_lowercase().next().unwrap_or(ch)
    }
}

fn is_word_char(ch: char) -> bool {
    ch == '_' || ch.is_alphanumeric()
}

impl CharClass {
    fn matches(&self, ch: char) -> bool {
        let probe = if self.case_insensitive {
            fold_char(ch)
        } else {
            ch
        };
        let mut matched = false;
        for item in &self.items {
            let hit = match *item {
                CharClassItem::Single(c) => {
                    if self.case_insensitive {
                        probe == fold_char(c)
                    } else {
                        ch == c
                    }
                }
                CharClassItem::Range(a, b) => {
                    if self.case_insensitive {
                        let fa = fold_char(a);
                        let fb = fold_char(b);
                        let (lo, hi) = if fa <= fb { (fa, fb) } else { (fb, fa) };
                        (lo..=hi).contains(&probe)
                    } else {
                        (a..=b).contains(&ch)
                    }
                }
                CharClassItem::Digit => ch.is_ascii_digit(),
                CharClassItem::NotDigit => !ch.is_ascii_digit(),
                CharClassItem::Word => is_word_char(ch),
                CharClassItem::NotWord => !is_word_char(ch),
                CharClassItem::Space => ch.is_whitespace(),
                CharClassItem::NotSpace => !ch.is_whitespace(),
            };
            if hit {
                matched = true;
                break;
            }
        }
        if self.negated { !matched } else { matched }
    }
}

#[derive(Debug, Clone)]
enum NfaState {
    Match,
    Char {
        expected: char,
        case_insensitive: bool,
        next: usize,
    },
    Any {
        next: usize,
    },
    Class {
        matcher: CharClass,
        next: usize,
    },
    Split {
        a: usize,
        b: usize,
    },
    Jump {
        next: usize,
    },
    AnchorStart {
        next: usize,
    },
    AnchorEnd {
        next: usize,
    },
    WordBoundary {
        negated: bool,
        next: usize,
    },
}

#[derive(Debug, Clone)]
enum RegexAst {
    Empty,
    Char(char, bool),
    Any,
    Class(CharClass),
    AnchorStart,
    AnchorEnd,
    WordBoundary(bool),
    Concat(Vec<RegexAst>),
    Alt(Vec<RegexAst>),
    Repeat {
        node: Box<RegexAst>,
        min: usize,
        max: Option<usize>,
        lazy: bool,
    },
}

struct RegexParser {
    chars: Vec<char>,
    pos: usize,
    case_insensitive: bool,
}

impl RegexParser {
    fn new(pattern: &str, case_sensitive: bool) -> Self {
        Self {
            chars: pattern.chars().collect(),
            pos: 0,
            case_insensitive: !case_sensitive,
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn next_ch(&mut self) -> Option<char> {
        let ch = self.chars.get(self.pos).copied()?;
        self.pos += 1;
        Some(ch)
    }

    fn parse_expr(&mut self) -> CoreResult<RegexAst> {
        let mut branches = vec![self.parse_concat()?];
        while self.peek() == Some('|') {
            self.pos += 1;
            branches.push(self.parse_concat()?);
        }
        if branches.len() == 1 {
            Ok(branches.pop().unwrap_or(RegexAst::Empty))
        } else {
            Ok(RegexAst::Alt(branches))
        }
    }

    fn parse_concat(&mut self) -> CoreResult<RegexAst> {
        let mut seq = Vec::new();
        while let Some(ch) = self.peek() {
            if ch == '|' || ch == ')' {
                break;
            }
            if let Some(node) = self.parse_term()? {
                seq.push(node);
            }
        }
        match seq.len() {
            0 => Ok(RegexAst::Empty),
            1 => Ok(seq.pop().unwrap_or(RegexAst::Empty)),
            _ => Ok(RegexAst::Concat(seq)),
        }
    }

    fn parse_term(&mut self) -> CoreResult<Option<RegexAst>> {
        let Some(mut atom) = self.parse_atom()? else {
            return Ok(None);
        };
        while let Some(q) = self.peek() {
            let (min, max) = match q {
                '*' => {
                    self.pos += 1;
                    (0, None)
                }
                '+' => {
                    self.pos += 1;
                    (1, None)
                }
                '?' => {
                    self.pos += 1;
                    (0, Some(1))
                }
                '{' => {
                    if let Some(bounds) = self.try_parse_brace_quantifier()? {
                        bounds
                    } else {
                        break;
                    }
                }
                _ => break,
            };
            let lazy = if self.peek() == Some('?') {
                self.pos += 1;
                true
            } else {
                false
            };
            atom = RegexAst::Repeat {
                node: Box::new(atom),
                min,
                max,
                lazy,
            };
        }
        Ok(Some(atom))
    }

    fn try_parse_brace_quantifier(&mut self) -> CoreResult<Option<(usize, Option<usize>)>> {
        let saved = self.pos;
        self.pos += 1; // consume '{'
        let mut min_s = String::new();
        while let Some(c) = self.peek() {
            if c.is_ascii_digit() {
                min_s.push(c);
                self.pos += 1;
            } else {
                break;
            }
        }
        if min_s.is_empty() {
            self.pos = saved;
            return Ok(None);
        }
        let min = min_s
            .parse::<usize>()
            .map_err(|_| CoreError::InvalidInput("正则表达式重复次数过大".into()))?;
        let max = if self.peek() == Some(',') {
            self.pos += 1;
            let mut max_s = String::new();
            while let Some(c) = self.peek() {
                if c.is_ascii_digit() {
                    max_s.push(c);
                    self.pos += 1;
                } else {
                    break;
                }
            }
            if max_s.is_empty() {
                None
            } else {
                Some(
                    max_s
                        .parse::<usize>()
                        .map_err(|_| CoreError::InvalidInput("正则表达式重复上限过大".into()))?,
                )
            }
        } else {
            Some(min)
        };
        if self.peek() != Some('}') {
            self.pos = saved;
            return Ok(None);
        }
        self.pos += 1; // consume '}'
        if let Some(mx) = max {
            if mx < min {
                return Err(CoreError::InvalidInput(
                    "正则表达式量词范围无效（上限小于下限）".into(),
                ));
            }
            if mx > MAX_QUANTIFIER_REPEAT {
                return Err(CoreError::InvalidInput(format!(
                    "正则表达式重复次数超过安全上限 ({MAX_QUANTIFIER_REPEAT})"
                )));
            }
        }
        if min > MAX_QUANTIFIER_REPEAT {
            return Err(CoreError::InvalidInput(format!(
                "正则表达式重复次数超过安全上限 ({MAX_QUANTIFIER_REPEAT})"
            )));
        }
        Ok(Some((min, max)))
    }

    fn parse_atom(&mut self) -> CoreResult<Option<RegexAst>> {
        let Some(ch) = self.next_ch() else {
            return Ok(None);
        };
        match ch {
            '.' => Ok(Some(RegexAst::Any)),
            '^' => Ok(Some(RegexAst::AnchorStart)),
            '$' => Ok(Some(RegexAst::AnchorEnd)),
            '*' | '+' | '?' => Err(CoreError::InvalidInput(format!(
                "正则表达式存在未绑定的量词 '{ch}'"
            ))),
            '(' => {
                let prev_ci = self.case_insensitive;
                if self.peek() == Some('?') {
                    self.pos += 1;
                    match self.peek() {
                        Some(':') => {
                            self.pos += 1;
                        }
                        Some('i') => {
                            self.pos += 1;
                            self.case_insensitive = true;
                            if self.peek() == Some(')') {
                                self.pos += 1;
                                return Ok(None);
                            }
                            if self.peek() == Some(':') {
                                self.pos += 1;
                            }
                        }
                        Some('-') => {
                            self.pos += 1;
                            if self.peek() == Some('i') {
                                self.pos += 1;
                                self.case_insensitive = false;
                                if self.peek() == Some(')') {
                                    self.pos += 1;
                                    return Ok(None);
                                }
                                if self.peek() == Some(':') {
                                    self.pos += 1;
                                }
                            } else {
                                return Err(CoreError::InvalidInput(
                                    "不支持的正则分组修饰符".into(),
                                ));
                            }
                        }
                        _ => {
                            return Err(CoreError::InvalidInput(
                                "不支持的正则分组语法（仅支持标准分组与 (?i)/(?:...)）".into(),
                            ));
                        }
                    }
                }
                let inner = self.parse_expr()?;
                if self.next_ch() != Some(')') {
                    return Err(CoreError::InvalidInput("正则表达式括号未闭合".into()));
                }
                self.case_insensitive = prev_ci;
                Ok(Some(inner))
            }
            '[' => self.parse_char_class().map(Some),
            '\\' => self.parse_escape().map(Some),
            other => Ok(Some(RegexAst::Char(other, self.case_insensitive))),
        }
    }

    fn parse_escape(&mut self) -> CoreResult<RegexAst> {
        let Some(esc) = self.next_ch() else {
            return Err(CoreError::InvalidInput(
                "正则表达式末尾存在孤立的反斜杠".into(),
            ));
        };
        let make_single = |item: CharClassItem| {
            RegexAst::Class(CharClass {
                negated: false,
                case_insensitive: self.case_insensitive,
                items: vec![item],
            })
        };
        Ok(match esc {
            'd' => make_single(CharClassItem::Digit),
            'D' => make_single(CharClassItem::NotDigit),
            'w' => make_single(CharClassItem::Word),
            'W' => make_single(CharClassItem::NotWord),
            's' => make_single(CharClassItem::Space),
            'S' => make_single(CharClassItem::NotSpace),
            'b' => RegexAst::WordBoundary(false),
            'B' => RegexAst::WordBoundary(true),
            't' => RegexAst::Char('\t', false),
            'n' => RegexAst::Char('\n', false),
            'r' => RegexAst::Char('\r', false),
            other => RegexAst::Char(other, self.case_insensitive),
        })
    }

    fn parse_class_atom(&mut self) -> CoreResult<CharClassItem> {
        let Some(ch) = self.next_ch() else {
            return Err(CoreError::InvalidInput("正则表达式字符类 '[' 未闭合".into()));
        };
        if ch == '\\' {
            let Some(esc) = self.next_ch() else {
                return Err(CoreError::InvalidInput("正则表达式字符类转义不完整".into()));
            };
            return Ok(match esc {
                'd' => CharClassItem::Digit,
                'D' => CharClassItem::NotDigit,
                'w' => CharClassItem::Word,
                'W' => CharClassItem::NotWord,
                's' => CharClassItem::Space,
                'S' => CharClassItem::NotSpace,
                't' => CharClassItem::Single('\t'),
                'n' => CharClassItem::Single('\n'),
                'r' => CharClassItem::Single('\r'),
                other => CharClassItem::Single(other),
            });
        }
        Ok(CharClassItem::Single(ch))
    }

    fn parse_char_class(&mut self) -> CoreResult<RegexAst> {
        let negated = if self.peek() == Some('^') {
            self.pos += 1;
            true
        } else {
            false
        };
        let mut items = Vec::new();
        let mut first = true;
        loop {
            match self.peek() {
                None => {
                    return Err(CoreError::InvalidInput("正则表达式字符类 '[' 未闭合".into()));
                }
                Some(']') if !first => {
                    self.pos += 1;
                    break;
                }
                _ => {
                    first = false;
                    let item = self.parse_class_atom()?;
                    if let CharClassItem::Single(start_ch) = item {
                        if self.peek() == Some('-')
                            && self.chars.get(self.pos + 1).copied() != Some(']')
                        {
                            self.pos += 1; // consume '-'
                            let end_item = self.parse_class_atom()?;
                            if let CharClassItem::Single(end_ch) = end_item {
                                if end_ch < start_ch {
                                    return Err(CoreError::InvalidInput(
                                        "正则表达式字符类范围无效".into(),
                                    ));
                                }
                                items.push(CharClassItem::Range(start_ch, end_ch));
                                continue;
                            }
                            items.push(CharClassItem::Single(start_ch));
                            items.push(CharClassItem::Single('-'));
                            items.push(end_item);
                            continue;
                        }
                    }
                    items.push(item);
                }
            }
        }
        Ok(RegexAst::Class(CharClass {
            negated,
            case_insensitive: self.case_insensitive,
            items,
        }))
    }
}

struct ThompsonRegex {
    states: Vec<NfaState>,
    start: usize,
}

impl ThompsonRegex {
    fn compile(pattern: &str, case_sensitive: bool) -> CoreResult<Self> {
        if pattern.len() > MAX_REGEX_PATTERN_LEN {
            return Err(CoreError::InvalidInput(format!(
                "正则表达式长度超过安全上限 ({MAX_REGEX_PATTERN_LEN} 字节)"
            )));
        }
        let mut parser = RegexParser::new(pattern, case_sensitive);
        let ast = parser.parse_expr()?;
        if parser.pos < parser.chars.len() {
            return Err(CoreError::InvalidInput(
                "正则表达式包含多余的未匹配右括号".into(),
            ));
        }
        let mut states = Vec::with_capacity(64);
        let match_state = 0usize;
        states.push(NfaState::Match);
        let start = Self::emit_ast(&mut states, &ast, match_state)?;
        Ok(Self { states, start })
    }

    fn push_state(states: &mut Vec<NfaState>, st: NfaState) -> CoreResult<usize> {
        if states.len() >= MAX_NFA_STATES {
            return Err(CoreError::InvalidInput(format!(
                "正则表达式编译后状态数超过安全上限 ({MAX_NFA_STATES})"
            )));
        }
        let id = states.len();
        states.push(st);
        Ok(id)
    }

    fn emit_ast(states: &mut Vec<NfaState>, ast: &RegexAst, next: usize) -> CoreResult<usize> {
        match ast {
            RegexAst::Empty => Ok(next),
            RegexAst::Char(ch, ci) => Self::push_state(
                states,
                NfaState::Char {
                    expected: *ch,
                    case_insensitive: *ci,
                    next,
                },
            ),
            RegexAst::Any => Self::push_state(states, NfaState::Any { next }),
            RegexAst::Class(cls) => Self::push_state(
                states,
                NfaState::Class {
                    matcher: cls.clone(),
                    next,
                },
            ),
            RegexAst::AnchorStart => Self::push_state(states, NfaState::AnchorStart { next }),
            RegexAst::AnchorEnd => Self::push_state(states, NfaState::AnchorEnd { next }),
            RegexAst::WordBoundary(negated) => Self::push_state(
                states,
                NfaState::WordBoundary {
                    negated: *negated,
                    next,
                },
            ),
            RegexAst::Concat(nodes) => {
                let mut target = next;
                for node in nodes.iter().rev() {
                    target = Self::emit_ast(states, node, target)?;
                }
                Ok(target)
            }
            RegexAst::Alt(branches) => {
                let mut iter = branches.iter().rev();
                let Some(last) = iter.next() else {
                    return Ok(next);
                };
                let mut cur = Self::emit_ast(states, last, next)?;
                for branch in iter {
                    let lhs = Self::emit_ast(states, branch, next)?;
                    cur = Self::push_state(states, NfaState::Split { a: lhs, b: cur })?;
                }
                Ok(cur)
            }
            RegexAst::Repeat {
                node,
                min,
                max,
                lazy,
            } => {
                let mut target = match max {
                    None => {
                        // Emit `node*` loop pointing back to `split_id`.
                        let split_id = Self::push_state(states, NfaState::Jump { next })?;
                        let body = Self::emit_ast(states, node, split_id)?;
                        states[split_id] = if *lazy {
                            NfaState::Split { a: next, b: body }
                        } else {
                            NfaState::Split { a: body, b: next }
                        };
                        split_id
                    }
                    Some(mx) => {
                        let optional = mx.saturating_sub(*min);
                        let mut opt_target = next;
                        for _ in 0..optional {
                            let body = Self::emit_ast(states, node, opt_target)?;
                            opt_target = Self::push_state(
                                states,
                                if *lazy {
                                    NfaState::Split {
                                        a: opt_target,
                                        b: body,
                                    }
                                } else {
                                    NfaState::Split {
                                        a: body,
                                        b: opt_target,
                                    }
                                },
                            )?;
                        }
                        opt_target
                    }
                };
                for _ in 0..*min {
                    target = Self::emit_ast(states, node, target)?;
                }
                Ok(target)
            }
        }
    }

    fn expand_epsilon(
        &self,
        seed_state: usize,
        seed_start: usize,
        chars: &[char],
        pos: usize,
        out: &mut [Option<usize>],
        stack: &mut Vec<(usize, usize)>,
    ) {
        stack.clear();
        stack.push((seed_state, seed_start));
        while let Some((st, start_pos)) = stack.pop() {
            if out[st].is_some_and(|prev| prev <= start_pos) {
                continue;
            }
            out[st] = Some(start_pos);
            match &self.states[st] {
                NfaState::Jump { next } => stack.push((*next, start_pos)),
                NfaState::Split { a, b } => {
                    stack.push((*b, start_pos));
                    stack.push((*a, start_pos));
                }
                NfaState::AnchorStart { next } => {
                    if pos == 0 {
                        stack.push((*next, start_pos));
                    }
                }
                NfaState::AnchorEnd { next } => {
                    if pos == chars.len() {
                        stack.push((*next, start_pos));
                    }
                }
                NfaState::WordBoundary { negated, next } => {
                    let left_w = pos > 0 && is_word_char(chars[pos - 1]);
                    let right_w = pos < chars.len() && is_word_char(chars[pos]);
                    let is_boundary = left_w != right_w;
                    if is_boundary != *negated {
                        stack.push((*next, start_pos));
                    }
                }
                _ => {}
            }
        }
    }

    /// Finds the leftmost match `(char_col, char_len)` in `line` in strictly `O(line.len() * states)` time.
    fn find_first_match(&self, line: &str) -> Option<(usize, usize)> {
        let chars: Vec<char> = line.chars().collect();
        self.find_first_match_from(&chars, 0)
    }

    /// Finds the leftmost match `(char_col, char_len)` starting at or after `from_pos` in `chars`
    /// while preserving true start-of-line (`^`) and end-of-line (`$`) anchor semantics.
    fn find_first_match_from(&self, chars: &[char], from_pos: usize) -> Option<(usize, usize)> {
        if from_pos > chars.len() {
            return None;
        }
        let n_states = self.states.len();
        let mut curr: Vec<Option<usize>> = vec![None; n_states];
        let mut next: Vec<Option<usize>> = vec![None; n_states];
        let mut stack: Vec<(usize, usize)> = Vec::with_capacity(32);
        let mut best: Option<(usize, usize)> = None;

        for pos in from_pos..=chars.len() {
            // Only seed new match starts if we haven't already found an earlier leftmost match.
            if best.is_none() {
                self.expand_epsilon(self.start, pos, chars, pos, &mut curr, &mut stack);
            }

            if let Some(start_pos) = curr[0] {
                let len = pos.saturating_sub(start_pos);
                let replace = match best {
                    None => true,
                    Some((b_start, b_len)) => {
                        start_pos < b_start || (start_pos == b_start && len > b_len)
                    }
                };
                if replace {
                    best = Some((start_pos, len));
                }
            }

            if pos == chars.len() {
                break;
            }

            let ch = chars[pos];
            next.fill(None);
            let mut any_active = false;
            for (st_id, start_opt) in curr.iter().enumerate() {
                let Some(start_pos) = *start_opt else {
                    continue;
                };
                if best.is_some_and(|(b_start, _)| start_pos > b_start) {
                    continue;
                }
                let target_opt = match &self.states[st_id] {
                    NfaState::Char {
                        expected,
                        case_insensitive,
                        next: nxt,
                    } => {
                        let matched = if *case_insensitive {
                            fold_char(ch) == fold_char(*expected)
                        } else {
                            ch == *expected
                        };
                        matched.then_some(*nxt)
                    }
                    NfaState::Any { next: nxt } => (ch != '\n').then_some(*nxt),
                    NfaState::Class { matcher, next: nxt } => matcher.matches(ch).then_some(*nxt),
                    _ => None,
                };
                if let Some(target) = target_opt {
                    self.expand_epsilon(target, start_pos, chars, pos + 1, &mut next, &mut stack);
                    any_active = true;
                }
            }

            std::mem::swap(&mut curr, &mut next);
            if best.is_some() && !any_active {
                break;
            }
        }

        best
    }
}

enum LineMatcher {
    LiteralExact {
        needle: String,
        needle_chars: usize,
    },
    LiteralCaseInsensitive {
        needle_lower: String,
        needle_folded: Vec<char>,
        needle_chars: usize,
    },
    Regex(ThompsonRegex),
}

impl LineMatcher {
    fn build(query: &str, case_sensitive: bool, is_regex: bool) -> CoreResult<Self> {
        if query.is_empty() {
            return Err(CoreError::InvalidInput(
                "搜索关键词不能为空 / Search query cannot be empty".into(),
            ));
        }
        if is_regex {
            Ok(Self::Regex(ThompsonRegex::compile(query, case_sensitive)?))
        } else if case_sensitive {
            Ok(Self::LiteralExact {
                needle: query.to_string(),
                needle_chars: query.chars().count(),
            })
        } else {
            let lowered = query.to_lowercase();
            let needle_folded: Vec<char> = query.chars().map(fold_char).collect();
            let needle_chars = needle_folded.len();
            Ok(Self::LiteralCaseInsensitive {
                needle_lower: lowered,
                needle_folded,
                needle_chars,
            })
        }
    }

    fn find_in_line(&self, line: &str) -> Option<(usize, usize)> {
        match self {
            Self::LiteralExact {
                needle,
                needle_chars,
            } => {
                let byte_pos = line.find(needle.as_str())?;
                let col = line[..byte_pos].chars().count();
                Some((col, *needle_chars))
            }
            Self::LiteralCaseInsensitive {
                needle_lower,
                needle_chars,
                ..
            } => {
                let lower_line = line.to_lowercase();
                let byte_pos = lower_line.find(needle_lower.as_str())?;
                let col = lower_line[..byte_pos].chars().count();
                Some((col, *needle_chars))
            }
            Self::Regex(re) => re.find_first_match(line),
        }
    }

    /// Replaces up to `remaining_budget` non-overlapping occurrences in `line`.
    /// Returns `(replaced_line, count_applied, has_more_matches_beyond_budget)`.
    fn replace_in_line(
        &self,
        line: &str,
        replacement: &str,
        remaining_budget: usize,
    ) -> (String, usize, bool) {
        match self {
            Self::LiteralExact { needle, .. } => {
                if !line.contains(needle.as_str()) {
                    return (String::new(), 0, false);
                }
                if remaining_budget == 0 {
                    return (String::new(), 0, true);
                }
                let mut out = String::with_capacity(line.len());
                let mut rest = line;
                let mut count = 0usize;
                let mut has_more = false;
                while let Some(pos) = rest.find(needle.as_str()) {
                    if count >= remaining_budget {
                        has_more = true;
                        break;
                    }
                    out.push_str(&rest[..pos]);
                    out.push_str(replacement);
                    rest = &rest[pos + needle.len()..];
                    count += 1;
                }
                out.push_str(rest);
                (out, count, has_more)
            }
            Self::LiteralCaseInsensitive { needle_folded, .. } => {
                let n_len = needle_folded.len();
                let indexed: Vec<(usize, char)> = line.char_indices().collect();
                if indexed.len() < n_len || n_len == 0 {
                    return (String::new(), 0, false);
                }
                let mut out = String::with_capacity(line.len());
                let mut copy_byte = 0usize;
                let mut i = 0usize;
                let mut count = 0usize;
                let mut has_more = false;
                while i + n_len <= indexed.len() {
                    let mut matched = true;
                    for k in 0..n_len {
                        if fold_char(indexed[i + k].1) != needle_folded[k] {
                            matched = false;
                            break;
                        }
                    }
                    if matched {
                        if count >= remaining_budget {
                            has_more = true;
                            break;
                        }
                        let start_byte = indexed[i].0;
                        let end_byte = if i + n_len < indexed.len() {
                            indexed[i + n_len].0
                        } else {
                            line.len()
                        };
                        out.push_str(&line[copy_byte..start_byte]);
                        out.push_str(replacement);
                        copy_byte = end_byte;
                        i += n_len;
                        count += 1;
                    } else {
                        i += 1;
                    }
                }
                if count == 0 {
                    return (String::new(), 0, has_more);
                }
                out.push_str(&line[copy_byte..]);
                (out, count, has_more)
            }
            Self::Regex(re) => {
                let chars: Vec<char> = line.chars().collect();
                let Some(first) = re.find_first_match_from(&chars, 0) else {
                    return (String::new(), 0, false);
                };
                if remaining_budget == 0 {
                    return (String::new(), 0, true);
                }
                let mut out = String::with_capacity(line.len());
                let mut copied_char = 0usize;
                let mut next_match = Some(first);
                let mut count = 0usize;
                let mut has_more = false;

                while let Some((m_start, m_len)) = next_match {
                    if count >= remaining_budget {
                        has_more = true;
                        break;
                    }
                    for &ch in &chars[copied_char..m_start] {
                        out.push(ch);
                    }
                    out.push_str(replacement);
                    copied_char = m_start + m_len;
                    count += 1;

                    let search_from = if m_len == 0 {
                        if copied_char >= chars.len() {
                            break;
                        }
                        out.push(chars[copied_char]);
                        copied_char += 1;
                        copied_char
                    } else {
                        copied_char
                    };
                    next_match = re.find_first_match_from(&chars, search_from);
                }

                for &ch in &chars[copied_char..] {
                    out.push(ch);
                }
                (out, count, has_more)
            }
        }
    }
}

fn read_bounded_line(
    reader: &mut BufReader<File>,
    out: &mut Vec<u8>,
    max_bytes: usize,
) -> io::Result<usize> {
    out.clear();
    let mut consumed = 0usize;
    loop {
        let avail = reader.fill_buf()?;
        if avail.is_empty() {
            break;
        }
        let nl_pos = avail.iter().position(|&b| b == b'\n');
        let take_len = nl_pos.map_or(avail.len(), |p| p + 1);
        if out.len() < max_bytes {
            let copy_len = take_len.min(max_bytes - out.len());
            out.extend_from_slice(&avail[..copy_len]);
        }
        reader.consume(take_len);
        consumed += take_len;
        if nl_pos.is_some() {
            break;
        }
    }
    Ok(consumed)
}

fn build_line_preview(line: &str, col: usize, match_len: usize) -> String {
    let total_chars = line.chars().count();
    if total_chars <= MAX_LINE_PREVIEW_CHARS {
        return line.to_string();
    }
    let half = MAX_LINE_PREVIEW_CHARS / 2;
    let focus = col.saturating_add(match_len / 2);
    let start_char = focus
        .saturating_sub(half)
        .min(total_chars.saturating_sub(MAX_LINE_PREVIEW_CHARS));
    let mut preview = String::with_capacity(MAX_LINE_PREVIEW_CHARS + 8);
    if start_char > 0 {
        preview.push('…');
    }
    for ch in line.chars().skip(start_char).take(MAX_LINE_PREVIEW_CHARS) {
        preview.push(ch);
    }
    if start_char + MAX_LINE_PREVIEW_CHARS < total_chars {
        preview.push('…');
    }
    preview
}

/// Streams a large text file chunk-by-chunk from `start_line` (1-based) to find literal or
/// ReDoS-safe regex matches without loading the file into RAM.
pub fn search_large_text_file(
    path: &Path,
    query: &str,
    case_sensitive: bool,
    is_regex: bool,
    start_line: usize,
    max_matches: usize,
    encoding_override: Option<&str>,
) -> CoreResult<LargeTextSearchResult> {
    validate_path(path)?;
    if !path.is_file() {
        return Err(CoreError::NotFound(path.display().to_string()));
    }
    let matcher = LineMatcher::build(query, case_sensitive, is_regex)?;
    let limit = max_matches.clamp(1, MAX_SEARCH_MATCHES_CAP);
    let effective_start = start_line.max(1);
    let display = clean_display_path(path);

    let meta_fs = fs::metadata(path)?;
    let byte_size = meta_fs.len();
    let mut file = File::open(path)?;
    let probe = read_probe_prefix(&mut file, byte_size)?;
    let is_eof = probe.len() as u64 == byte_size;
    let (_, detected_enc, _, _) = decode_bytes_probe(&probe, is_eof, encoding_override);
    let active_enc = encoding_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&detected_enc)
        .to_string();

    file.seek(SeekFrom::Start(0))?;
    let mut reader = BufReader::with_capacity(256 * 1024, file);
    let mut line_buf = Vec::with_capacity(4096);
    let mut matches = Vec::new();
    let mut current_line = 0usize;
    let mut scanned_lines = 0usize;
    let mut byte_offset = 0u64;
    let mut truncated = false;
    let mut next_start_line = None;

    loop {
        let consumed = read_bounded_line(&mut reader, &mut line_buf, MAX_SEARCH_LINE_BYTES)?;
        if consumed == 0 {
            break;
        }
        current_line += 1;
        let this_offset = byte_offset;
        byte_offset += consumed as u64;

        if current_line < effective_start {
            continue;
        }
        scanned_lines += 1;

        if consumed > MAX_SEARCH_LINE_BYTES {
            trim_capped_bytes_for_encoding(&mut line_buf, &active_enc);
        }
        let raw_trimmed = strip_raw_eol(&line_buf);
        let (decoded, _, _, _) = decode_bytes(raw_trimmed, Some(&active_enc));
        if let Some((col, match_len)) = matcher.find_in_line(&decoded) {
            if matches.len() >= limit {
                truncated = true;
                next_start_line = Some(current_line);
                break;
            }
            matches.push(LargeTextSearchMatch {
                line_number: current_line,
                window_index: (current_line - 1) / DEFAULT_CHUNK_LINES,
                byte_offset: this_offset,
                column: col,
                match_len,
                line_preview: build_line_preview(&decoded, col, match_len),
            });
        }
    }

    let total_matches_found = matches.len();
    Ok(LargeTextSearchResult {
        path: display,
        query: query.to_string(),
        matches,
        scanned_lines,
        total_matches_found,
        truncated,
        next_start_line,
    })
}

// ============================================================================
// Streaming Atomic Large-Text Line-Range Edits (O(1) RAM Prefix/Suffix Copy)
// ============================================================================

fn allocate_sibling_temp_file(target: &Path) -> io::Result<(PathBuf, File)> {
    let parent = match target.parent() {
        Some(p) if !p.as_os_str().is_empty() => {
            fs::create_dir_all(p)?;
            p
        }
        _ => Path::new("."),
    };
    let pid = std::process::id();
    for _ in 0..32 {
        let seq = STREAM_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".cleardiff-stream-{pid}-{seq}.tmp"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(f) => return Ok((candidate, f)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "failed to allocate unique temporary file for streaming write",
    ))
}

fn finalize_atomic_replace(tmp_path: &Path, target: &Path) -> io::Result<()> {
    #[cfg(any(unix, windows))]
    let existing_perms = fs::metadata(target).ok().map(|m| m.permissions());

    #[cfg(unix)]
    if let Some(perms) = existing_perms.as_ref() {
        if !perms.readonly() {
            let _ = fs::set_permissions(tmp_path, perms.clone());
        }
    }

    #[cfg(windows)]
    let cleared_readonly = if let Some(ref perms) = existing_perms {
        if perms.readonly() {
            let mut writable = perms.clone();
            #[allow(clippy::permissions_set_readonly_false)]
            writable.set_readonly(false);
            fs::set_permissions(target, writable).is_ok()
        } else {
            false
        }
    } else {
        false
    };

    if let Err(err) = fs::rename(tmp_path, target) {
        let _ = fs::remove_file(tmp_path);
        #[cfg(windows)]
        if cleared_readonly {
            if let Some(perms) = existing_perms {
                let _ = fs::set_permissions(target, perms);
            }
        }
        return Err(err);
    }
    Ok(())
}

fn raw_line_has_eol(bytes: &[u8]) -> bool {
    bytes.ends_with(b"\n") || bytes.ends_with(b"\r")
}

/// Applies one or more disjoint line-range edits to a large text file in O(1) RAM by streaming
/// untouched prefix/middle/suffix bytes directly to a sibling temporary file and atomically renaming.
pub fn apply_large_text_window_edits(
    path: &Path,
    edits: &[LargeTextLineEdit],
    encoding_override: Option<&str>,
) -> CoreResult<LargeTextEditSummary> {
    validate_path(path)?;
    if !path.is_file() {
        return Err(CoreError::NotFound(path.display().to_string()));
    }

    let mut sorted_edits: Vec<&LargeTextLineEdit> = edits.iter().collect();
    sorted_edits.sort_by_key(|e| (e.start_line, e.end_line));
    for (idx, edit) in sorted_edits.iter().enumerate() {
        if edit.start_line == 0 {
            return Err(CoreError::InvalidInput(
                "行号 start_line 必须 >= 1 / start_line must be >= 1".into(),
            ));
        }
        if edit.end_line < edit.start_line {
            return Err(CoreError::InvalidInput(
                "end_line 不能小于 start_line / end_line cannot be less than start_line".into(),
            ));
        }
        if idx > 0 && sorted_edits[idx - 1].end_line > edit.start_line {
            return Err(CoreError::InvalidInput(
                "编辑区间存在重叠 / Overlapping line edits are not allowed".into(),
            ));
        }
    }

    let display = clean_display_path(path);
    let meta_fs = fs::metadata(path)?;
    let byte_size = meta_fs.len();
    let mut src_file = File::open(path)?;
    let probe = read_probe_prefix(&mut src_file, byte_size)?;
    let is_eof = probe.len() as u64 == byte_size;
    let (_, detected_enc, has_bom, detected_eol) =
        decode_bytes_probe(&probe, is_eof, encoding_override);

    let active_enc = encoding_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&detected_enc)
        .to_string();
    let eol_label = match detected_eol {
        LineEnding::CrLf => "CRLF",
        LineEnding::Cr => "CR",
        LineEnding::Lf | LineEnding::Mixed => "LF",
    };
    let eol_bytes = encode_text("\n", &active_enc, eol_label, false);
    let bom = bom_bytes_for(&active_enc, has_bom);

    let (tmp_path, tmp_file) = allocate_sibling_temp_file(path)?;

    let stream_res = (|| -> CoreResult<(usize, usize, usize)> {
        src_file.seek(SeekFrom::Start(bom.len() as u64))?;
        let mut reader = BufReader::with_capacity(256 * 1024, src_file);
        let mut writer = BufWriter::with_capacity(256 * 1024, tmp_file);
        if !bom.is_empty() {
            writer.write_all(bom)?;
        }

        let mut buf = Vec::with_capacity(4096);
        let mut current_line = 1usize; // 1-based next line to be read from `reader`
        let mut lines_written = 0usize;
        let mut lines_removed = 0usize;
        let mut lines_inserted = 0usize;
        let mut last_written_had_eol = true;
        let mut any_written = false;

        for edit in &sorted_edits {
            // Stream untouched lines prior to `edit.start_line` verbatim.
            while current_line < edit.start_line {
                buf.clear();
                let n = reader.read_until(b'\n', &mut buf)?;
                if n == 0 {
                    return Err(CoreError::InvalidInput(format!(
                        "编辑起始行 {} 超出文件总行数 {}",
                        edit.start_line,
                        current_line.saturating_sub(1)
                    )));
                }
                writer.write_all(&buf)?;
                last_written_had_eol = raw_line_has_eol(&buf);
                any_written = true;
                lines_written += 1;
                current_line += 1;
            }

            // Skip replaced lines `[edit.start_line, edit.end_line)`.
            let mut removed_last_had_eol = true;
            let mut removed_any = false;
            while current_line < edit.end_line {
                buf.clear();
                let n = reader.read_until(b'\n', &mut buf)?;
                if n == 0 {
                    return Err(CoreError::InvalidInput(format!(
                        "编辑结束行 {} 超出文件总行数 {}",
                        edit.end_line,
                        current_line.saturating_sub(1)
                    )));
                }
                removed_last_had_eol = raw_line_has_eol(&buf);
                removed_any = true;
                lines_removed += 1;
                current_line += 1;
            }

            // Check whether source still has trailing lines after this edit.
            let more_source_lines = !reader.fill_buf()?.is_empty();

            if !edit.new_lines.is_empty() {
                if any_written && !last_written_had_eol {
                    writer.write_all(&eol_bytes)?;
                }
                for (i, line_text) in edit.new_lines.iter().enumerate() {
                    let is_last_new = i + 1 == edit.new_lines.len();
                    let encoded_line = encode_text(line_text, &active_enc, eol_label, false);
                    writer.write_all(&encoded_line)?;
                    let write_eol = if !is_last_new || more_source_lines {
                        true
                    } else if removed_any {
                        removed_last_had_eol
                    } else {
                        last_written_had_eol
                    };
                    if write_eol {
                        writer.write_all(&eol_bytes)?;
                    }
                    last_written_had_eol = write_eol;
                    any_written = true;
                    lines_written += 1;
                    lines_inserted += 1;
                }
            }
        }

        // Stream the entire remaining untouched suffix in O(1) RAM via fixed 256 KB buffered chunks.
        let mut suffix_bytes: u64 = 0;
        let mut suffix_newlines: usize = 0;
        let mut suffix_last_byte: u8 = 0;
        loop {
            let avail = reader.fill_buf()?;
            if avail.is_empty() {
                break;
            }
            let chunk_len = avail.len();
            suffix_bytes += chunk_len as u64;
            suffix_newlines += avail.iter().filter(|&&b| b == b'\n').count();
            suffix_last_byte = avail[chunk_len - 1];
            writer.write_all(avail)?;
            reader.consume(chunk_len);
        }
        if suffix_bytes > 0 {
            let suffix_ended_eol = suffix_last_byte == b'\n' || suffix_last_byte == b'\r';
            lines_written += if suffix_ended_eol {
                suffix_newlines
            } else {
                suffix_newlines + 1
            };
            last_written_had_eol = suffix_ended_eol;
            any_written = true;
        }

        writer.flush()?;
        let inner_file = writer
            .into_inner()
            .map_err(|e| CoreError::Io(e.into_error()))?;
        inner_file.sync_all()?;
        drop(inner_file);
        drop(reader);

        let final_total_lines = if !any_written {
            0
        } else if last_written_had_eol {
            lines_written + 1
        } else {
            lines_written
        };
        Ok((lines_removed, lines_inserted, final_total_lines))
    })();

    let (lines_removed, lines_inserted, new_total_lines) = match stream_res {
        Ok(stats) => stats,
        Err(err) => {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }
    };

    finalize_atomic_replace(&tmp_path, path)?;
    invalidate_index_cache_for(&display);
    let new_byte_size = fs::metadata(path)?.len();

    Ok(LargeTextEditSummary {
        path: display,
        edits_applied: sorted_edits.len(),
        lines_removed,
        lines_inserted,
        new_byte_size,
        new_total_lines,
    })
}

// ============================================================================
// Streaming Window-Aligned Unified Patch Export
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowEditOp {
    Equal(usize, usize),
    Delete(usize),
    Insert(usize),
}

/// Pure-Rust Myers O(ND) diff over line slices with common prefix/suffix trimming and bounded
/// edit-distance budget so single-window patch generation never stalls on rewritten windows.
fn diff_window_lines_myers(left: &[&str], right: &[&str]) -> Vec<WindowEditOp> {
    let mut prefix = 0usize;
    let min_len = left.len().min(right.len());
    while prefix < min_len && left[prefix] == right[prefix] {
        prefix += 1;
    }

    let mut suffix = 0usize;
    while prefix + suffix < min_len
        && left[left.len() - 1 - suffix] == right[right.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let mut ops = Vec::with_capacity(left.len() + right.len());
    for i in 0..prefix {
        ops.push(WindowEditOp::Equal(i, i));
    }

    let mid_l = &left[prefix..left.len() - suffix];
    let mid_r = &right[prefix..right.len() - suffix];
    let n = mid_l.len();
    let m = mid_r.len();

    if n == 0 {
        for j in 0..m {
            ops.push(WindowEditOp::Insert(prefix + j));
        }
    } else if m == 0 {
        for i in 0..n {
            ops.push(WindowEditOp::Delete(prefix + i));
        }
    } else {
        let max_d = (n + m).min(MAX_WINDOW_MYERS_D);
        let offset = max_d as isize;
        let width = 2 * max_d + 1;
        let mut v = vec![0isize; width];
        let mut trace: Vec<Vec<isize>> = Vec::new();
        let mut solved_d: Option<usize> = None;

        'search: for d in 0..=max_d {
            trace.push(v.clone());
            let d_i = d as isize;
            let mut k = -d_i;
            while k <= d_i {
                let idx = (k + offset) as usize;
                let mut x = if k == -d_i || (k != d_i && v[idx - 1] < v[idx + 1]) {
                    v[idx + 1]
                } else {
                    v[idx - 1] + 1
                };
                let mut y = x - k;
                while (x as usize) < n && (y as usize) < m && mid_l[x as usize] == mid_r[y as usize]
                {
                    x += 1;
                    y += 1;
                }
                v[idx] = x;
                if (x as usize) >= n && (y as usize) >= m {
                    solved_d = Some(d);
                    break 'search;
                }
                k += 2;
            }
        }

        if let Some(final_d) = solved_d {
            let mut mid_ops = Vec::with_capacity(n + m);
            let mut x = n as isize;
            let mut y = m as isize;
            for d in (1..=final_d).rev() {
                let prev_v = &trace[d];
                let d_i = d as isize;
                let k = x - y;
                let idx = (k + offset) as usize;
                let prev_k = if k == -d_i || (k != d_i && prev_v[idx - 1] < prev_v[idx + 1]) {
                    k + 1
                } else {
                    k - 1
                };
                let prev_x = prev_v[(prev_k + offset) as usize];
                let prev_y = prev_x - prev_k;

                while x > prev_x && y > prev_y {
                    x -= 1;
                    y -= 1;
                    mid_ops.push(WindowEditOp::Equal(
                        prefix + x as usize,
                        prefix + y as usize,
                    ));
                }
                if x == prev_x {
                    y -= 1;
                    mid_ops.push(WindowEditOp::Insert(prefix + y as usize));
                } else {
                    x -= 1;
                    mid_ops.push(WindowEditOp::Delete(prefix + x as usize));
                }
            }
            while x > 0 && y > 0 {
                x -= 1;
                y -= 1;
                mid_ops.push(WindowEditOp::Equal(
                    prefix + x as usize,
                    prefix + y as usize,
                ));
            }
            mid_ops.reverse();
            ops.extend(mid_ops);
        } else {
            // Bounded budget fallback for completely rewritten window: clean full replacement.
            for i in 0..n {
                ops.push(WindowEditOp::Delete(prefix + i));
            }
            for j in 0..m {
                ops.push(WindowEditOp::Insert(prefix + j));
            }
        }
    }

    let l_tail = left.len() - suffix;
    let r_tail = right.len() - suffix;
    for s in 0..suffix {
        ops.push(WindowEditOp::Equal(l_tail + s, r_tail + s));
    }

    ops
}

struct WindowPatchRenderCtx<'a> {
    left_lines: &'a [&'a str],
    right_lines: &'a [&'a str],
    left_base_line: usize,
    right_base_line: usize,
    left_missing_eof_nl: bool,
    right_missing_eof_nl: bool,
}

fn write_window_unified_hunks<W: Write>(
    writer: &mut W,
    ctx: &WindowPatchRenderCtx<'_>,
    ops: &[WindowEditOp],
    context_radius: usize,
) -> io::Result<(usize, usize, usize)> {
    let mut hunks_written = 0usize;
    let mut lines_added = 0usize;
    let mut lines_removed = 0usize;

    let mut idx = 0usize;
    while idx < ops.len() {
        while idx < ops.len() && matches!(ops[idx], WindowEditOp::Equal(_, _)) {
            idx += 1;
        }
        if idx >= ops.len() {
            break;
        }

        let hunk_start = idx.saturating_sub(context_radius);
        let mut hunk_end = idx;
        while hunk_end < ops.len() {
            while hunk_end < ops.len() && !matches!(ops[hunk_end], WindowEditOp::Equal(_, _)) {
                hunk_end += 1;
            }
            let eq_start = hunk_end;
            while hunk_end < ops.len() && matches!(ops[hunk_end], WindowEditOp::Equal(_, _)) {
                hunk_end += 1;
            }
            let eq_len = hunk_end - eq_start;
            if hunk_end < ops.len() && eq_len <= context_radius * 2 {
                continue;
            }
            hunk_end = eq_start + eq_len.min(context_radius);
            break;
        }

        let slice = &ops[hunk_start..hunk_end];
        let mut old_count = 0usize;
        let mut new_count = 0usize;
        let mut first_old: Option<usize> = None;
        let mut first_new: Option<usize> = None;

        for &op in slice {
            match op {
                WindowEditOp::Equal(li, ri) => {
                    first_old.get_or_insert(li);
                    first_new.get_or_insert(ri);
                    old_count += 1;
                    new_count += 1;
                }
                WindowEditOp::Delete(li) => {
                    first_old.get_or_insert(li);
                    old_count += 1;
                }
                WindowEditOp::Insert(ri) => {
                    first_new.get_or_insert(ri);
                    new_count += 1;
                }
            }
        }

        let preceding_left = ops[..hunk_start]
            .iter()
            .filter(|op| matches!(op, WindowEditOp::Equal(_, _) | WindowEditOp::Delete(_)))
            .count();
        let preceding_right = ops[..hunk_start]
            .iter()
            .filter(|op| matches!(op, WindowEditOp::Equal(_, _) | WindowEditOp::Insert(_)))
            .count();

        let old_start = if old_count == 0 {
            ctx.left_base_line + preceding_left
        } else {
            ctx.left_base_line + first_old.unwrap_or(preceding_left) + 1
        };
        let new_start = if new_count == 0 {
            ctx.right_base_line + preceding_right
        } else {
            ctx.right_base_line + first_new.unwrap_or(preceding_right) + 1
        };

        writeln!(
            writer,
            "@@ -{old_start},{old_count} +{new_start},{new_count} @@"
        )?;

        for &op in slice {
            match op {
                WindowEditOp::Equal(li, ri) => {
                    writeln!(writer, " {}", ctx.left_lines[li])?;
                    if (ctx.left_missing_eof_nl && li + 1 == ctx.left_lines.len())
                        || (ctx.right_missing_eof_nl && ri + 1 == ctx.right_lines.len())
                    {
                        writeln!(writer, "\\ No newline at end of file")?;
                    }
                }
                WindowEditOp::Delete(li) => {
                    writeln!(writer, "-{}", ctx.left_lines[li])?;
                    lines_removed += 1;
                    if ctx.left_missing_eof_nl && li + 1 == ctx.left_lines.len() {
                        writeln!(writer, "\\ No newline at end of file")?;
                    }
                }
                WindowEditOp::Insert(ri) => {
                    writeln!(writer, "+{}", ctx.right_lines[ri])?;
                    lines_added += 1;
                    if ctx.right_missing_eof_nl && ri + 1 == ctx.right_lines.len() {
                        writeln!(writer, "\\ No newline at end of file")?;
                    }
                }
            }
        }

        hunks_written += 1;
        idx = hunk_end;
    }

    Ok((hunks_written, lines_added, lines_removed))
}

/// Streams window-aligned unified diff hunks between two large text files directly into
/// `output_path` via an atomic temporary file without loading either file into RAM.
pub fn export_large_text_patch(
    left_path: &Path,
    right_path: &Path,
    output_path: &Path,
    encoding_override: Option<&str>,
) -> CoreResult<LargeTextPatchSummary> {
    export_large_text_patch_with_window_size(
        left_path,
        right_path,
        output_path,
        DEFAULT_CHUNK_LINES,
        encoding_override,
    )
}

fn export_large_text_patch_with_window_size(
    left_path: &Path,
    right_path: &Path,
    output_path: &Path,
    lines_per_window: usize,
    encoding_override: Option<&str>,
) -> CoreResult<LargeTextPatchSummary> {
    validate_path(left_path)?;
    validate_path(right_path)?;
    validate_path(output_path)?;

    let lines_per = lines_per_window.clamp(MIN_CHUNK_LINES, MAX_CHUNK_LINES);
    let (left_res, right_res) = std::thread::scope(|s| {
        let lh = s.spawn(|| build_or_get_index(left_path, lines_per, encoding_override));
        let r = build_or_get_index(right_path, lines_per, encoding_override);
        let l = lh
            .join()
            .unwrap_or_else(|_| Err(CoreError::Internal("大文本索引线程异常".into())));
        (l, r)
    });
    let left_idx = left_res?;
    let right_idx = right_res?;

    let left_enc = encoding_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&left_idx.meta.encoding);
    let right_enc = encoding_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&right_idx.meta.encoding);

    let spans = compute_aligned_windows(&left_idx, &right_idx, lines_per, true);
    let (tmp_path, tmp_file) = allocate_sibling_temp_file(output_path)?;

    let stream_res = (|| -> CoreResult<(usize, usize, usize, usize)> {
        let mut lf = File::open(left_path)?;
        let mut rf = File::open(right_path)?;
        let mut l_raw = Vec::new();
        let mut r_raw = Vec::new();
        let mut writer = BufWriter::with_capacity(256 * 1024, tmp_file);

        let left_name = &left_idx.meta.file_name;
        let right_name = &right_idx.meta.file_name;
        writeln!(writer, "--- a/{left_name}")?;
        writeln!(writer, "+++ b/{right_name}")?;

        let mut hunks_written = 0usize;
        let mut lines_added = 0usize;
        let mut lines_removed = 0usize;
        let mut differing_windows = 0usize;

        for span in &spans {
            let l_cap = read_line_range_from_file(
                &mut lf,
                &left_idx,
                span.left_start,
                span.left_end,
                &mut l_raw,
            )?;
            let r_cap = read_line_range_from_file(
                &mut rf,
                &right_idx,
                span.right_start,
                span.right_end,
                &mut r_raw,
            )?;
            if l_cap {
                trim_capped_bytes_for_encoding(&mut l_raw, left_enc);
            }
            if r_cap {
                trim_capped_bytes_for_encoding(&mut r_raw, right_enc);
            }

            if l_raw == r_raw {
                continue;
            }
            differing_windows += 1;

            let (mut l_text, _, _, _) = decode_bytes(&l_raw, Some(left_enc));
            let (mut r_text, _, _, _) = decode_bytes(&r_raw, Some(right_enc));
            let l_is_final = span.left_end >= left_idx.line_records;
            let r_is_final = span.right_end >= right_idx.line_records;

            let l_had_trailing_nl = l_text.ends_with('\n');
            let r_had_trailing_nl = r_text.ends_with('\n');
            if l_had_trailing_nl {
                l_text.pop();
            }
            if r_had_trailing_nl {
                r_text.pop();
            }

            let left_lines: Vec<&str> = if span.left_start == span.left_end {
                Vec::new()
            } else {
                l_text.split('\n').collect()
            };
            let right_lines: Vec<&str> = if span.right_start == span.right_end {
                Vec::new()
            } else {
                r_text.split('\n').collect()
            };

            let ops = diff_window_lines_myers(&left_lines, &right_lines);
            let ctx = WindowPatchRenderCtx {
                left_lines: &left_lines,
                right_lines: &right_lines,
                left_base_line: span.left_start,
                right_base_line: span.right_start,
                left_missing_eof_nl: l_is_final && !left_idx.ended_with_newline && !left_lines.is_empty(),
                right_missing_eof_nl: r_is_final && !right_idx.ended_with_newline && !right_lines.is_empty(),
            };
            let (hw, la, lr) = write_window_unified_hunks(&mut writer, &ctx, &ops, 3)?;
            hunks_written += hw;
            lines_added += la;
            lines_removed += lr;
        }

        writer.flush()?;
        let inner = writer
            .into_inner()
            .map_err(|e| CoreError::Io(e.into_error()))?;
        inner.sync_all()?;
        Ok((hunks_written, lines_added, lines_removed, differing_windows))
    })();

    let (hunks_written, lines_added, lines_removed, differing_windows) = match stream_res {
        Ok(stats) => stats,
        Err(err) => {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }
    };

    finalize_atomic_replace(&tmp_path, output_path)?;
    let bytes_written = fs::metadata(output_path)?.len();

    Ok(LargeTextPatchSummary {
        output_path: clean_display_path(output_path),
        hunks_written,
        lines_added,
        lines_removed,
        windows_compared: spans.len(),
        differing_windows,
        bytes_written,
    })
}

// ============================================================================
// Streaming Large-Text Search-and-Replace (Atomic Rewrite + Optional .bak)
// ============================================================================

fn split_raw_line_and_eol(raw: &[u8]) -> (&[u8], &[u8]) {
    if let Some(body) = raw.strip_suffix(b"\r\n") {
        (body, b"\r\n")
    } else if let Some(body) = raw.strip_suffix(b"\n") {
        (body, b"\n")
    } else if let Some(body) = raw.strip_suffix(b"\r") {
        (body, b"\r")
    } else {
        (raw, b"")
    }
}

/// Streams a large text file line-by-line into a sibling temporary file, applying literal or
/// ReDoS-safe regex search-and-replace up to `max_replacements` (`0` = unlimited), and atomically
/// swaps the result into place with an optional `<filename>.bak` backup.
pub fn replace_in_large_text_file(
    path: &str,
    query: &str,
    replacement: &str,
    case_sensitive: bool,
    is_regex: bool,
    max_replacements: usize,
    create_bak: bool,
) -> CoreResult<LargeTextReplaceReport> {
    let target = resolve_user_path(path)?;
    if !target.is_file() {
        return Err(CoreError::NotFound(clean_display_path(&target)));
    }
    let matcher = LineMatcher::build(query, case_sensitive, is_regex)?;
    let budget = if max_replacements == 0 {
        usize::MAX
    } else {
        max_replacements
    };

    let display = clean_display_path(&target);
    let meta_fs = fs::metadata(&target)?;
    let byte_size = meta_fs.len();
    let mut src_file = File::open(&target)?;
    let probe = read_probe_prefix(&mut src_file, byte_size)?;
    let is_eof = probe.len() as u64 == byte_size;
    let (_, detected_enc, has_bom, detected_eol) = decode_bytes_probe(&probe, is_eof, None);
    let eol_label = match detected_eol {
        LineEnding::CrLf => "CRLF",
        LineEnding::Cr => "CR",
        LineEnding::Lf | LineEnding::Mixed => "LF",
    };
    let bom = bom_bytes_for(&detected_enc, has_bom);

    let (tmp_path, tmp_file) = allocate_sibling_temp_file(&target)?;
    let stream_res = (|| -> CoreResult<(usize, usize, usize, bool)> {
        src_file.seek(SeekFrom::Start(bom.len() as u64))?;
        let mut reader = BufReader::with_capacity(256 * 1024, src_file);
        let mut writer = BufWriter::with_capacity(256 * 1024, tmp_file);
        if !bom.is_empty() {
            writer.write_all(bom)?;
        }

        let mut line_buf = Vec::with_capacity(4096);
        let mut replacements_made = 0usize;
        let mut lines_modified = 0usize;
        let mut lines_scanned = 0usize;
        let mut truncated = false;

        loop {
            line_buf.clear();
            let mut total_line_bytes = 0usize;
            let mut exceeded_line_cap = false;
            loop {
                let avail = reader.fill_buf()?;
                if avail.is_empty() {
                    break;
                }
                let nl_pos = avail.iter().position(|&b| b == b'\n');
                let take_len = nl_pos.map_or(avail.len(), |p| p + 1);
                if !exceeded_line_cap && line_buf.len() + take_len <= MAX_SEARCH_LINE_BYTES {
                    line_buf.extend_from_slice(&avail[..take_len]);
                } else {
                    if !exceeded_line_cap {
                        // Flush already-buffered prefix of oversized line verbatim to avoid OOM or truncation.
                        writer.write_all(&line_buf)?;
                        line_buf.clear();
                        exceeded_line_cap = true;
                    }
                    writer.write_all(&avail[..take_len])?;
                }
                reader.consume(take_len);
                total_line_bytes += take_len;
                if nl_pos.is_some() {
                    break;
                }
            }
            if total_line_bytes == 0 {
                break;
            }
            lines_scanned += 1;

            if exceeded_line_cap {
                continue;
            }

            let remaining = budget.saturating_sub(replacements_made);
            let (raw_body, raw_eol) = split_raw_line_and_eol(&line_buf);
            let (decoded, _, _, _) = decode_bytes(raw_body, Some(&detected_enc));
            let (replaced_text, count, has_more) =
                matcher.replace_in_line(&decoded, replacement, remaining);

            if has_more {
                truncated = true;
            }
            if count > 0 {
                replacements_made += count;
                lines_modified += 1;
                let encoded = encode_text(&replaced_text, &detected_enc, eol_label, false);
                writer.write_all(&encoded)?;
                writer.write_all(raw_eol)?;
            } else {
                writer.write_all(&line_buf)?;
            }

            // Fast-copy untouched suffix once cap is reached and truncation is already confirmed.
            if replacements_made >= budget && truncated {
                loop {
                    let avail = reader.fill_buf()?;
                    if avail.is_empty() {
                        break;
                    }
                    let chunk_len = avail.len();
                    writer.write_all(avail)?;
                    reader.consume(chunk_len);
                }
                break;
            }
        }

        writer.flush()?;
        let inner = writer
            .into_inner()
            .map_err(|e| CoreError::Io(e.into_error()))?;
        inner.sync_all()?;
        Ok((replacements_made, lines_modified, lines_scanned, truncated))
    })();

    let (replacements_made, lines_modified, lines_scanned, truncated) = match stream_res {
        Ok(stats) => stats,
        Err(err) => {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }
    };

    if replacements_made == 0 {
        let _ = fs::remove_file(&tmp_path);
        return Ok(LargeTextReplaceReport {
            path: display,
            query: query.to_string(),
            replacement: replacement.to_string(),
            replacements_made: 0,
            lines_modified: 0,
            lines_scanned,
            truncated,
            new_byte_size: byte_size,
            backup_path: None,
        });
    }

    let backup_path = match create_bak_backup_if_enabled(&target, create_bak) {
        Ok(opt) => opt.map(|p| clean_display_path(&p)),
        Err(err) => {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }
    };

    finalize_atomic_replace(&tmp_path, &target)?;
    invalidate_index_cache_for(&display);
    let new_byte_size = fs::metadata(&target)?.len();

    Ok(LargeTextReplaceReport {
        path: display,
        query: query.to_string(),
        replacement: replacement.to_string(),
        replacements_made,
        lines_modified,
        lines_scanned,
        truncated,
        new_byte_size,
        backup_path,
    })
}

// ============================================================================
// Bounded Per-Line Intra-Line Char Diff Helper for Large-Text Windows
// ============================================================================

fn push_inline_span(spans: &mut Vec<LargeInlineSpan>, kind: &str, text: &str, start_char: usize, end_char: usize) {
    if text.is_empty() || start_char >= end_char {
        return;
    }
    if let Some(last) = spans.last_mut() {
        if last.kind == kind && last.end_char == start_char {
            last.text.push_str(text);
            last.end_char = end_char;
            return;
        }
    }
    spans.push(LargeInlineSpan {
        kind: kind.to_string(),
        text: text.to_string(),
        start_char,
        end_char,
    });
}

/// Computes bounded character-level inline diff spans for a single pair of lines inside a
/// large-text window. Guarantees O(min(N+M, bound)) worst-case runtime with clean fallback on
/// minified or heavily rewritten lines while preserving exact 0-based char spans.
pub fn compute_window_inline_char_diffs(
    left: &str,
    right: &str,
) -> (Vec<LargeInlineSpan>, Vec<LargeInlineSpan>) {
    let l_chars: Vec<char> = left.chars().collect();
    let r_chars: Vec<char> = right.chars().collect();
    if l_chars.is_empty() && r_chars.is_empty() {
        return (Vec::new(), Vec::new());
    }
    if l_chars == r_chars {
        let len = l_chars.len();
        return (
            vec![LargeInlineSpan {
                kind: "equal".into(),
                text: left.to_string(),
                start_char: 0,
                end_char: len,
            }],
            vec![LargeInlineSpan {
                kind: "equal".into(),
                text: right.to_string(),
                start_char: 0,
                end_char: len,
            }],
        );
    }

    let min_len = l_chars.len().min(r_chars.len());
    let mut prefix = 0usize;
    while prefix < min_len && l_chars[prefix] == r_chars[prefix] {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while prefix + suffix < min_len
        && l_chars[l_chars.len() - 1 - suffix] == r_chars[r_chars.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let mut left_spans: Vec<LargeInlineSpan> = Vec::new();
    let mut right_spans: Vec<LargeInlineSpan> = Vec::new();

    if prefix > 0 {
        let p_str: String = l_chars[..prefix].iter().collect();
        push_inline_span(&mut left_spans, "equal", &p_str, 0, prefix);
        push_inline_span(&mut right_spans, "equal", &p_str, 0, prefix);
    }

    let mid_l = &l_chars[prefix..l_chars.len() - suffix];
    let mid_r = &r_chars[prefix..r_chars.len() - suffix];
    let n = mid_l.len();
    let m = mid_r.len();

    if n == 0 {
        let ins: String = mid_r.iter().collect();
        push_inline_span(&mut right_spans, "insert", &ins, prefix, prefix + m);
    } else if m == 0 {
        let del: String = mid_l.iter().collect();
        push_inline_span(&mut left_spans, "delete", &del, prefix, prefix + n);
    } else if n + m <= MAX_INLINE_DIFF_CHARS {
        let max_d = (n + m).min(MAX_INLINE_MYERS_D);
        let offset = max_d as isize;
        let width = 2 * max_d + 1;
        let mut v = vec![0isize; width];
        let mut trace: Vec<Vec<isize>> = Vec::new();
        let mut solved_d: Option<usize> = None;

        'search: for d in 0..=max_d {
            trace.push(v.clone());
            let d_i = d as isize;
            let mut k = -d_i;
            while k <= d_i {
                let idx = (k + offset) as usize;
                let mut x = if k == -d_i || (k != d_i && v[idx - 1] < v[idx + 1]) {
                    v[idx + 1]
                } else {
                    v[idx - 1] + 1
                };
                let mut y = x - k;
                while (x as usize) < n && (y as usize) < m && mid_l[x as usize] == mid_r[y as usize]
                {
                    x += 1;
                    y += 1;
                }
                v[idx] = x;
                if (x as usize) >= n && (y as usize) >= m {
                    solved_d = Some(d);
                    break 'search;
                }
                k += 2;
            }
        }

        if let Some(final_d) = solved_d {
            #[derive(Clone, Copy)]
            enum CharOp {
                Eq(usize, usize),
                Del(usize),
                Ins(usize),
            }
            let mut ops = Vec::with_capacity(n + m);
            let mut x = n as isize;
            let mut y = m as isize;
            for d in (1..=final_d).rev() {
                let prev_v = &trace[d];
                let d_i = d as isize;
                let k = x - y;
                let idx = (k + offset) as usize;
                let prev_k = if k == -d_i || (k != d_i && prev_v[idx - 1] < prev_v[idx + 1]) {
                    k + 1
                } else {
                    k - 1
                };
                let prev_x = prev_v[(prev_k + offset) as usize];
                let prev_y = prev_x - prev_k;

                while x > prev_x && y > prev_y {
                    x -= 1;
                    y -= 1;
                    ops.push(CharOp::Eq(x as usize, y as usize));
                }
                if x == prev_x {
                    y -= 1;
                    ops.push(CharOp::Ins(y as usize));
                } else {
                    x -= 1;
                    ops.push(CharOp::Del(x as usize));
                }
            }
            while x > 0 && y > 0 {
                x -= 1;
                y -= 1;
                ops.push(CharOp::Eq(x as usize, y as usize));
            }
            ops.reverse();

            let mut buf = [0u8; 4];
            for op in ops {
                match op {
                    CharOp::Eq(li, ri) => {
                        let s = mid_l[li].encode_utf8(&mut buf);
                        push_inline_span(&mut left_spans, "equal", s, prefix + li, prefix + li + 1);
                        push_inline_span(
                            &mut right_spans,
                            "equal",
                            s,
                            prefix + ri,
                            prefix + ri + 1,
                        );
                    }
                    CharOp::Del(li) => {
                        let s = mid_l[li].encode_utf8(&mut buf);
                        push_inline_span(
                            &mut left_spans,
                            "delete",
                            s,
                            prefix + li,
                            prefix + li + 1,
                        );
                    }
                    CharOp::Ins(ri) => {
                        let s = mid_r[ri].encode_utf8(&mut buf);
                        push_inline_span(
                            &mut right_spans,
                            "insert",
                            s,
                            prefix + ri,
                            prefix + ri + 1,
                        );
                    }
                }
            }
        } else {
            let del: String = mid_l.iter().collect();
            let ins: String = mid_r.iter().collect();
            push_inline_span(&mut left_spans, "delete", &del, prefix, prefix + n);
            push_inline_span(&mut right_spans, "insert", &ins, prefix, prefix + m);
        }
    } else {
        let del: String = mid_l.iter().collect();
        let ins: String = mid_r.iter().collect();
        push_inline_span(&mut left_spans, "delete", &del, prefix, prefix + n);
        push_inline_span(&mut right_spans, "insert", &ins, prefix, prefix + m);
    }

    if suffix > 0 {
        let l_tail = l_chars.len() - suffix;
        let r_tail = r_chars.len() - suffix;
        let s_str: String = l_chars[l_tail..].iter().collect();
        push_inline_span(&mut left_spans, "equal", &s_str, l_tail, l_chars.len());
        push_inline_span(&mut right_spans, "equal", &s_str, r_tail, r_chars.len());
    }

    (left_spans, right_spans)
}

// ============================================================================
// Streaming 3-Way Synchronized Window Inspection for >64 MB Files
// ============================================================================

#[derive(Debug, Clone, Copy)]
struct ThreeWayWindowSpan {
    base_start: usize,
    base_end: usize,
    left_start: usize,
    left_end: usize,
    right_start: usize,
    right_end: usize,
    left_delta: i64,
    right_delta: i64,
}

fn vote_side_starts(
    base_idx: &LargeTextFileIndex,
    side_idx: &LargeTextFileIndex,
    lines_per: usize,
) -> Vec<usize> {
    let mut base_counts: HashMap<u64, u8> = HashMap::with_capacity(base_idx.anchors.len());
    for &(_, h) in &base_idx.anchors {
        let c = base_counts.entry(h).or_insert(0);
        *c = c.saturating_add(1);
    }
    let mut side_map: HashMap<u64, RightAnchorBucket> =
        HashMap::with_capacity(side_idx.anchors.len());
    for &(s_line, h) in &side_idx.anchors {
        let bucket = side_map.entry(h).or_default();
        if bucket.saturated {
            continue;
        }
        if bucket.positions.len() >= MAX_ANCHOR_DUP {
            bucket.positions.clear();
            bucket.saturated = true;
        } else {
            bucket.positions.push(s_line);
        }
    }

    let base_wins = base_idx.checkpoints.len().max(1);
    let mut starts = vec![0usize; base_wins];
    let mut prev_delta = 0i64;
    for w in 1..base_wins {
        let b_start = base_idx.checkpoint_lines[w];
        let b_end = base_idx
            .checkpoint_lines
            .get(w + 1)
            .copied()
            .unwrap_or(base_idx.line_records);
        let voted = vote_window_delta(
            &base_idx.anchors,
            &base_counts,
            &side_map,
            b_start,
            b_end,
            prev_delta,
        )
        .or_else(|| {
            vote_window_delta(
                &base_idx.anchors,
                &base_counts,
                &side_map,
                b_start.saturating_sub(lines_per),
                b_end.saturating_add(lines_per).min(base_idx.line_records),
                prev_delta,
            )
        });
        let chosen = voted.unwrap_or(prev_delta);
        prev_delta = chosen;
        let raw_s = (b_start as i64 + chosen).clamp(0, side_idx.line_records as i64) as usize;
        starts[w] = raw_s.max(starts[w - 1]);
    }
    starts
}

fn compute_three_way_window_spans(
    base_idx: &LargeTextFileIndex,
    left_idx: &LargeTextFileIndex,
    right_idx: &LargeTextFileIndex,
    lines_per: usize,
) -> Vec<ThreeWayWindowSpan> {
    let base_wins = base_idx.checkpoints.len().max(1);
    let l_starts = vote_side_starts(base_idx, left_idx, lines_per);
    let r_starts = vote_side_starts(base_idx, right_idx, lines_per);
    let max_side_span = lines_per.saturating_mul(2).max(1);

    let mut spans = Vec::with_capacity(base_wins);
    for w in 0..base_wins {
        let b_start = base_idx
            .checkpoint_lines
            .get(w)
            .copied()
            .unwrap_or(base_idx.line_records);
        let b_end = base_idx
            .checkpoint_lines
            .get(w + 1)
            .copied()
            .unwrap_or(base_idx.line_records);
        let l_start = l_starts[w];
        let l_next = if w + 1 < base_wins {
            l_starts[w + 1]
        } else {
            left_idx.line_records
        };
        let r_start = r_starts[w];
        let r_next = if w + 1 < base_wins {
            r_starts[w + 1]
        } else {
            right_idx.line_records
        };

        let first_l_end = if l_next > l_start.saturating_add(max_side_span) {
            l_start.saturating_add(lines_per).min(l_next)
        } else {
            l_next
        };
        let first_r_end = if r_next > r_start.saturating_add(max_side_span) {
            r_start.saturating_add(lines_per).min(r_next)
        } else {
            r_next
        };

        spans.push(ThreeWayWindowSpan {
            base_start: b_start,
            base_end: b_end,
            left_start: l_start,
            left_end: first_l_end,
            right_start: r_start,
            right_end: first_r_end,
            left_delta: l_start as i64 - b_start as i64,
            right_delta: r_start as i64 - b_start as i64,
        });

        let mut l_cur = first_l_end;
        let mut r_cur = first_r_end;
        while l_cur < l_next || r_cur < r_next {
            let l_chunk_end = l_cur.saturating_add(lines_per).min(l_next);
            let r_chunk_end = r_cur.saturating_add(lines_per).min(r_next);
            spans.push(ThreeWayWindowSpan {
                base_start: b_end,
                base_end: b_end,
                left_start: l_cur,
                left_end: l_chunk_end,
                right_start: r_cur,
                right_end: r_chunk_end,
                left_delta: l_cur as i64 - b_end as i64,
                right_delta: r_cur as i64 - b_end as i64,
            });
            l_cur = l_chunk_end;
            r_cur = r_chunk_end;
        }
    }

    if spans.is_empty() {
        spans.push(ThreeWayWindowSpan {
            base_start: 0,
            base_end: 0,
            left_start: 0,
            left_end: 0,
            right_start: 0,
            right_end: 0,
            left_delta: 0,
            right_delta: 0,
        });
    }
    spans
}

fn decode_window_lines(
    file: &mut File,
    idx: &LargeTextFileIndex,
    start: usize,
    end: usize,
) -> CoreResult<Vec<String>> {
    if start >= end {
        return Ok(Vec::new());
    }
    let mut raw = Vec::new();
    let capped = read_line_range_from_file(file, idx, start, end, &mut raw)?;
    if capped {
        trim_capped_bytes_for_encoding(&mut raw, &idx.meta.encoding);
    }
    let (mut content, _, _, _) = decode_bytes(&raw, Some(&idx.meta.encoding));
    if content.ends_with('\n') {
        content.pop();
    }
    Ok(content.split('\n').map(str::to_string).collect())
}

fn align_three_way_window_rows(
    base_lines: &[String],
    left_lines: &[String],
    right_lines: &[String],
    base_start_1: usize,
    left_start_1: usize,
    right_start_1: usize,
) -> (Vec<LargeThreeWayRow>, usize, usize, usize, usize) {
    let b_refs: Vec<&str> = base_lines.iter().map(String::as_str).collect();
    let l_refs: Vec<&str> = left_lines.iter().map(String::as_str).collect();
    let r_refs: Vec<&str> = right_lines.iter().map(String::as_str).collect();

    let ops_bl = diff_window_lines_myers(&b_refs, &l_refs);
    let ops_br = diff_window_lines_myers(&b_refs, &r_refs);

    let b_len = base_lines.len();
    let mut left_match: Vec<Option<usize>> = vec![None; b_len];
    let mut right_match: Vec<Option<usize>> = vec![None; b_len];
    for &op in &ops_bl {
        if let WindowEditOp::Equal(bi, li) = op {
            left_match[bi] = Some(li);
        }
    }
    for &op in &ops_br {
        if let WindowEditOp::Equal(bi, ri) = op {
            right_match[bi] = Some(ri);
        }
    }

    let mut rows: Vec<LargeThreeWayRow> = Vec::with_capacity(b_len.max(left_lines.len()).max(right_lines.len()));
    let mut conflict_count = 0usize;
    let mut left_change_count = 0usize;
    let mut right_change_count = 0usize;
    let mut both_same_count = 0usize;

    let mut b_cur = 0usize;
    let mut l_cur = 0usize;
    let mut r_cur = 0usize;

    let emit_hunk = |rows: &mut Vec<LargeThreeWayRow>,
                     conflict_count: &mut usize,
                     left_change_count: &mut usize,
                     right_change_count: &mut usize,
                     both_same_count: &mut usize,
                     b_range: std::ops::Range<usize>,
                     l_range: std::ops::Range<usize>,
                     r_range: std::ops::Range<usize>| {
        let b_slice = &base_lines[b_range.clone()];
        let l_slice = &left_lines[l_range.clone()];
        let r_slice = &right_lines[r_range.clone()];
        let max_len = b_slice.len().max(l_slice.len()).max(r_slice.len());
        if max_len == 0 {
            return;
        }
        let l_changed = l_slice != b_slice;
        let r_changed = r_slice != b_slice;
        let status = match (l_changed, r_changed) {
            (false, false) => LargeThreeWayRowStatus::Equal,
            (true, false) => LargeThreeWayRowStatus::LeftChanged,
            (false, true) => LargeThreeWayRowStatus::RightChanged,
            (true, true) if l_slice == r_slice => LargeThreeWayRowStatus::BothSame,
            (true, true) => LargeThreeWayRowStatus::Conflict,
        };
        let is_conflict = status == LargeThreeWayRowStatus::Conflict;

        for k in 0..max_len {
            let base_line_no = (k < b_slice.len()).then_some(base_start_1 + b_range.start + k);
            let left_line_no = (k < l_slice.len()).then_some(left_start_1 + l_range.start + k);
            let right_line_no = (k < r_slice.len()).then_some(right_start_1 + r_range.start + k);
            let base_text = b_slice.get(k).cloned().unwrap_or_default();
            let left_text = l_slice.get(k).cloned().unwrap_or_default();
            let right_text = r_slice.get(k).cloned().unwrap_or_default();

            let (left_inline_spans, right_inline_spans) = match status {
                LargeThreeWayRowStatus::Equal => (Vec::new(), Vec::new()),
                LargeThreeWayRowStatus::Conflict => {
                    compute_window_inline_char_diffs(&left_text, &right_text)
                }
                LargeThreeWayRowStatus::LeftChanged => {
                    let (_, l_spans) = compute_window_inline_char_diffs(&base_text, &left_text);
                    (l_spans, Vec::new())
                }
                LargeThreeWayRowStatus::RightChanged => {
                    let (_, r_spans) = compute_window_inline_char_diffs(&base_text, &right_text);
                    (Vec::new(), r_spans)
                }
                LargeThreeWayRowStatus::BothSame => {
                    let (_, l_spans) = compute_window_inline_char_diffs(&base_text, &left_text);
                    let r_spans = l_spans.clone();
                    (l_spans, r_spans)
                }
            };

            match status {
                LargeThreeWayRowStatus::Equal => {}
                LargeThreeWayRowStatus::LeftChanged => *left_change_count += 1,
                LargeThreeWayRowStatus::RightChanged => *right_change_count += 1,
                LargeThreeWayRowStatus::BothSame => *both_same_count += 1,
                LargeThreeWayRowStatus::Conflict => *conflict_count += 1,
            }

            let row_index = rows.len();
            rows.push(LargeThreeWayRow {
                row_index,
                base_line_no,
                left_line_no,
                right_line_no,
                base_text,
                left_text,
                right_text,
                status,
                is_conflict,
                left_inline_spans,
                right_inline_spans,
            });
        }
    };

    // Walk synchronized 3-way anchor points where base[bi] matched both left[li] and right[ri].
    for bi in 0..b_len {
        if let (Some(li), Some(ri)) = (left_match[bi], right_match[bi]) {
            if li >= l_cur && ri >= r_cur {
                if bi > b_cur || li > l_cur || ri > r_cur {
                    emit_hunk(
                        &mut rows,
                        &mut conflict_count,
                        &mut left_change_count,
                        &mut right_change_count,
                        &mut both_same_count,
                        b_cur..bi,
                        l_cur..li,
                        r_cur..ri,
                    );
                }
                let row_index = rows.len();
                let text = base_lines[bi].clone();
                rows.push(LargeThreeWayRow {
                    row_index,
                    base_line_no: Some(base_start_1 + bi),
                    left_line_no: Some(left_start_1 + li),
                    right_line_no: Some(right_start_1 + ri),
                    base_text: text.clone(),
                    left_text: text.clone(),
                    right_text: text,
                    status: LargeThreeWayRowStatus::Equal,
                    is_conflict: false,
                    left_inline_spans: Vec::new(),
                    right_inline_spans: Vec::new(),
                });
                b_cur = bi + 1;
                l_cur = li + 1;
                r_cur = ri + 1;
            }
        }
    }

    if b_cur < b_len || l_cur < left_lines.len() || r_cur < right_lines.len() {
        emit_hunk(
            &mut rows,
            &mut conflict_count,
            &mut left_change_count,
            &mut right_change_count,
            &mut both_same_count,
            b_cur..b_len,
            l_cur..left_lines.len(),
            r_cur..right_lines.len(),
        );
    }

    (
        rows,
        conflict_count,
        left_change_count,
        right_change_count,
        both_same_count,
    )
}

/// Reads a single anchor-synchronized 3-way inspection window across `base`, `left`, and `right`
/// large text files (>64 MB up to multi-GB) in O(window_size) RAM, returning aligned rows,
/// per-row conflict markers, and bounded inline char diff spans.
pub fn read_large_text_three_way_window(
    base_path: &str,
    left_path: &str,
    right_path: &str,
    window_index: usize,
    window_lines: usize,
) -> CoreResult<LargeTextThreeWayWindow> {
    let base_pb = resolve_user_path(base_path)?;
    let left_pb = resolve_user_path(left_path)?;
    let right_pb = resolve_user_path(right_path)?;
    let lines_per = window_lines.clamp(MIN_CHUNK_LINES, MAX_CHUNK_LINES);

    let (base_res, left_res, right_res) = std::thread::scope(|s| {
        let bh = s.spawn(|| build_or_get_index(&base_pb, lines_per, None));
        let lh = s.spawn(|| build_or_get_index(&left_pb, lines_per, None));
        let r = build_or_get_index(&right_pb, lines_per, None);
        let b = bh
            .join()
            .unwrap_or_else(|_| Err(CoreError::Internal("大文本三向索引线程异常".into())));
        let l = lh
            .join()
            .unwrap_or_else(|_| Err(CoreError::Internal("大文本三向索引线程异常".into())));
        (b, l, r)
    });
    let base_idx = base_res?;
    let left_idx = left_res?;
    let right_idx = right_res?;

    let spans = compute_three_way_window_spans(&base_idx, &left_idx, &right_idx, lines_per);
    let total_windows = spans.len().max(1);
    let clamped_idx = window_index.min(total_windows - 1);
    let span = spans[clamped_idx];

    let mut bf = File::open(&base_pb)?;
    let mut lf = File::open(&left_pb)?;
    let mut rf = File::open(&right_pb)?;

    let base_lines = decode_window_lines(&mut bf, &base_idx, span.base_start, span.base_end)?;
    let left_lines = decode_window_lines(&mut lf, &left_idx, span.left_start, span.left_end)?;
    let right_lines = decode_window_lines(&mut rf, &right_idx, span.right_start, span.right_end)?;

    let base_start_line = span.base_start + 1;
    let left_start_line = span.left_start + 1;
    let right_start_line = span.right_start + 1;

    let (rows, conflict_count, left_change_count, right_change_count, both_same_count) =
        align_three_way_window_rows(
            &base_lines,
            &left_lines,
            &right_lines,
            base_start_line,
            left_start_line,
            right_start_line,
        );

    Ok(LargeTextThreeWayWindow {
        base_meta: base_idx.meta,
        left_meta: left_idx.meta,
        right_meta: right_idx.meta,
        window_index: clamped_idx,
        total_windows,
        lines_per_window: lines_per,
        base_start_line,
        left_start_line,
        right_start_line,
        left_resync_delta: span.left_delta,
        right_resync_delta: span.right_delta,
        base_lines,
        left_lines,
        right_lines,
        rows,
        conflict_count,
        left_change_count,
        right_change_count,
        both_same_count,
        has_more_base: span.base_end < base_idx.line_records,
        has_more_left: span.left_end < left_idx.line_records,
        has_more_right: span.right_end < right_idx.line_records,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunked_window_navigation_and_next_diff_scan_work_accurately() {
        let dir = std::env::temp_dir().join(format!("cleardiff-large-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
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
        assert_eq!(w0.right_start_line, 1);
        assert_eq!(w0.resync_delta_lines, 0);
        assert_eq!(w0.left_content, w0.right_content);
        assert!(w0.has_more_left);

        // Scan forward from window 0 -> must jump straight past identical windows 1 & 2 to window 3!
        let next_diff = find_next_large_text_diff_window(&lp, &rp, 0, 250).unwrap();
        assert_eq!(next_diff, Some(3));

        let w3 = read_large_text_window_pair(&lp, &rp, 3, 250, None, None).unwrap();
        assert_eq!(w3.left_start_line, 751);
        assert_eq!(w3.right_start_line, 751);
        assert!(w3.left_content.contains("line-00800 payload-normal"));
        assert!(w3.right_content.contains("line-00800 payload-CHANGED"));

        // After window 3, window 4 is identical again -> returns None
        assert_eq!(
            find_next_large_text_diff_window(&lp, &rp, 3, 250).unwrap(),
            None
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sparse_anchor_resync_aligns_windows_after_20_line_insertion() {
        let dir =
            std::env::temp_dir().join(format!("cleardiff-resync-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let lp = dir.join("left.log");
        let rp = dir.join("right.log");

        // Left has 1,250 lines; Right inserts 20 lines near line 5 AND modifies original line 800.
        {
            let mut lf = File::create(&lp).unwrap();
            let mut rf = File::create(&rp).unwrap();
            for i in 1..=1250 {
                let line = format!("2026-12-28 INFO seq-{i:05} worker-node-{} ok", i * 7);
                writeln!(lf, "{line}").unwrap();
                if i == 5 {
                    for ins in 1..=20 {
                        writeln!(rf, "2026-12-28 WARN inserted-header-{ins:02}").unwrap();
                    }
                }
                if i == 800 {
                    writeln!(rf, "2026-12-28 ERROR seq-{i:05} worker-node-{} FAIL", i * 7)
                        .unwrap();
                } else {
                    writeln!(rf, "{line}").unwrap();
                }
            }
        }

        // Window 1 must re-sync by +20 lines so left & right contents match identically!
        let w1 = read_large_text_window_pair(&lp, &rp, 1, 250, None, None).unwrap();
        assert_eq!(w1.left_start_line, 251);
        assert_eq!(w1.right_start_line, 271);
        assert_eq!(w1.resync_delta_lines, 20);
        assert_eq!(w1.left_content, w1.right_content);

        // Window 2 is also re-synced & identical.
        let w2 = read_large_text_window_pair(&lp, &rp, 2, 250, None, None).unwrap();
        assert_eq!(w2.left_start_line, 501);
        assert_eq!(w2.right_start_line, 521);
        assert_eq!(w2.resync_delta_lines, 20);
        assert_eq!(w2.left_content, w2.right_content);

        // find_next_large_text_diff_window skips re-synced identical windows 1 & 2 and lands directly on window 3!
        assert_eq!(
            find_next_large_text_diff_window(&lp, &rp, 0, 250).unwrap(),
            Some(3)
        );
        // Window 4 is identical again -> None!
        assert_eq!(
            find_next_large_text_diff_window(&lp, &rp, 3, 250).unwrap(),
            None
        );

        // Streaming patch export produces only 2 focused hunks (insertion at line 5 + edit at line 800).
        let patch_path = dir.join("out.patch");
        let summary =
            export_large_text_patch_with_window_size(&lp, &rp, &patch_path, 250, None).unwrap();
        assert_eq!(summary.differing_windows, 2);
        assert_eq!(summary.hunks_written, 2);
        assert_eq!(summary.lines_added, 21);
        assert_eq!(summary.lines_removed, 1);
        let patch_text = fs::read_to_string(&patch_path).unwrap();
        assert!(patch_text.contains("+2026-12-28 WARN inserted-header-01"));
        assert!(patch_text.contains("-2026-12-28 INFO seq-00800"));
        assert!(patch_text.contains("+2026-12-28 ERROR seq-00800"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn utf8_probe_at_65536_boundary_and_overlong_line_cap_never_corrupt_cjk() {
        let dir =
            std::env::temp_dir().join(format!("cleardiff-utf8cap-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let lp = dir.join("cjk_64k.txt");
        let rp = dir.join("cjk_64k_copy.txt");

        // Write > 64 KB of pure 3-byte CJK characters so the 65,536-byte probe slices mid-character.
        let line_payload = "明镜比对中文大文本编码边界测试".repeat(30);
        {
            let mut lf = File::create(&lp).unwrap();
            let mut rf = File::create(&rp).unwrap();
            for _ in 0..80 {
                writeln!(lf, "{line_payload}").unwrap();
                writeln!(rf, "{line_payload}").unwrap();
            }
        }
        assert!(fs::metadata(&lp).unwrap().len() > 65_536);
        let pair = read_large_text_window_pair(&lp, &rp, 0, 200, None, None).unwrap();
        assert_eq!(pair.left_meta.encoding, "UTF-8");
        assert!(!pair.left_content.contains('\u{FFFD}'));

        // Also test over-long single CJK line truncated at MAX_CHUNK_WINDOW_BYTES (8 MB % 3 == 2).
        let huge = dir.join("huge_one_line_cjk.txt");
        {
            let mut f = BufWriter::new(File::create(&huge).unwrap());
            let chunk = "中".repeat(10_000); // 30,000 bytes
            for _ in 0..285 {
                // 8,550,000 bytes > 8,388,608
                f.write_all(chunk.as_bytes()).unwrap();
            }
            f.flush().unwrap();
        }
        let overlong = read_large_text_window_pair(&huge, &huge, 0, 200, None, None).unwrap();
        assert_eq!(overlong.left_meta.encoding, "UTF-8");
        assert!(
            !overlong.left_content.contains('\u{FFFD}'),
            "truncated CJK window must not emit replacement char"
        );
        assert!(overlong.left_content.len() <= MAX_CHUNK_WINDOW_BYTES);
        assert!(overlong.left_content.len() >= MAX_CHUNK_WINDOW_BYTES - 3);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn streaming_search_and_atomic_window_edits_work_end_to_end() {
        let dir =
            std::env::temp_dir().join(format!("cleardiff-stream-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let file_path = dir.join("service.log");

        {
            let mut f = File::create(&file_path).unwrap();
            for i in 1..=500 {
                if i == 120 || i == 345 {
                    writeln!(f, "2026-12-28 ERROR code=E{i:04} msg=Timeout on shard-{i}").unwrap();
                } else {
                    writeln!(f, "2026-12-28 INFO code=OK{i:04} msg=Healthy").unwrap();
                }
            }
        }

        // Literal case-insensitive search with max_matches truncation & resume.
        let lit1 = search_large_text_file(&file_path, "timeout", false, false, 1, 1, None).unwrap();
        assert_eq!(lit1.matches.len(), 1);
        assert_eq!(lit1.matches[0].line_number, 120);
        assert!(lit1.truncated);
        assert_eq!(lit1.next_start_line, Some(345));

        let lit2 = search_large_text_file(&file_path, "timeout", false, false, 345, 10, None)
            .unwrap();
        assert_eq!(lit2.matches.len(), 1);
        assert_eq!(lit2.matches[0].line_number, 345);
        assert!(!lit2.truncated);

        // Regex search (including character class, quantifiers, alternation, and ReDoS-safe pattern).
        let rx = search_large_text_file(
            &file_path,
            r"ERROR\s+code=E\d{4}.*(shard|node)-\d+",
            true,
            true,
            1,
            10,
            None,
        )
        .unwrap();
        assert_eq!(rx.matches.len(), 2);
        assert_eq!(rx.matches[0].line_number, 120);
        assert_eq!(rx.matches[1].line_number, 345);

        // ReDoS-immunity check: classic catastrophic backtracking pattern finishes instantly in linear time.
        let redos_file = dir.join("redos.txt");
        fs::write(&redos_file, format!("{}!\n", "a".repeat(2_000))).unwrap();
        let redos_res =
            search_large_text_file(&redos_file, r"(a+)+b", true, true, 1, 10, None).unwrap();
        assert!(redos_res.matches.is_empty());

        // Streaming atomic edits: replace line 120, insert 2 lines before line 345, delete line 500.
        let edits = vec![
            LargeTextLineEdit {
                start_line: 345,
                end_line: 345,
                new_lines: vec!["# inserted-1".into(), "# inserted-2".into()],
            },
            LargeTextLineEdit {
                start_line: 120,
                end_line: 121,
                new_lines: vec!["2026-12-28 FIXED code=E0120".into()],
            },
            LargeTextLineEdit {
                start_line: 500,
                end_line: 501,
                new_lines: Vec::new(),
            },
        ];
        let summary = apply_large_text_window_edits(&file_path, &edits, None).unwrap();
        assert_eq!(summary.edits_applied, 3);
        assert_eq!(summary.lines_removed, 2);
        assert_eq!(summary.lines_inserted, 3);

        let updated = fs::read_to_string(&file_path).unwrap();
        let lines: Vec<&str> = updated.lines().collect();
        assert_eq!(lines.len(), 501);
        assert_eq!(lines[119], "2026-12-28 FIXED code=E0120");
        assert_eq!(lines[344], "# inserted-1");
        assert_eq!(lines[345], "# inserted-2");
        assert!(lines[346].contains("code=E0345"));
        assert!(lines[500].contains("OK0499"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn streaming_replace_handles_literal_regex_caps_bom_crlf_and_bak() {
        let dir =
            std::env::temp_dir().join(format!("cleardiff-replace-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.log");

        // Write UTF-8 BOM + CRLF file with multiple hits per line.
        let mut raw = vec![0xEF, 0xBB, 0xBF];
        raw.extend_from_slice(b"host=alpha.old backup=alpha.old\r\n");
        raw.extend_from_slice(b"host=BETA.OLD\r\n");
        raw.extend_from_slice(b"host=gamma.old\r\n");
        fs::write(&path, &raw).unwrap();

        // Case-insensitive literal replace capped at 3 replacements with `.bak` enabled.
        let rep = replace_in_large_text_file(
            path.to_str().unwrap(),
            ".old",
            ".new",
            false,
            false,
            3,
            true,
        )
        .unwrap();
        assert_eq!(rep.replacements_made, 3);
        assert_eq!(rep.lines_modified, 2);
        assert!(rep.truncated);
        let bak_path = rep.backup_path.expect("expected .bak path");
        assert_eq!(fs::read(&bak_path).unwrap(), raw);

        let after = fs::read(&path).unwrap();
        assert!(after.starts_with(&[0xEF, 0xBB, 0xBF]), "BOM must be preserved");
        let after_str = std::str::from_utf8(&after[3..]).unwrap();
        assert_eq!(
            after_str,
            "host=alpha.new backup=alpha.new\r\nhost=BETA.new\r\nhost=gamma.old\r\n"
        );

        // Regex replace on remaining `.old` and `host=` without `.bak`.
        let rx_rep = replace_in_large_text_file(
            path.to_str().unwrap(),
            r"[a-z]+\.old",
            "delta.v2",
            true,
            true,
            0,
            false,
        )
        .unwrap();
        assert_eq!(rx_rep.replacements_made, 1);
        assert!(!rx_rep.truncated);
        assert!(rx_rep.backup_path.is_none());
        let after2 = fs::read_to_string(&path).unwrap();
        assert!(after2.contains("host=delta.v2\r\n"));

        // Zero-match replace leaves file untouched and skips backup.
        let noop = replace_in_large_text_file(
            path.to_str().unwrap(),
            "DOES_NOT_EXIST",
            "X",
            true,
            false,
            10,
            true,
        )
        .unwrap();
        assert_eq!(noop.replacements_made, 0);
        assert!(noop.backup_path.is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn inline_char_diffs_produce_exact_lossless_spans_and_bound_huge_lines() {
        let (l_same, r_same) = compute_window_inline_char_diffs("hello", "hello");
        assert_eq!(l_same.len(), 1);
        assert_eq!(l_same[0].kind, "equal");
        assert_eq!(l_same, r_same);

        let (ls, rs) = compute_window_inline_char_diffs("付款期限：30工作日", "付款期限：15自然日");
        let recon_l: String = ls.iter().map(|s| s.text.as_str()).collect();
        let recon_r: String = rs.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(recon_l, "付款期限：30工作日");
        assert_eq!(recon_r, "付款期限：15自然日");
        assert!(ls.iter().any(|s| s.kind == "delete" && s.text.contains("30")));
        assert!(rs.iter().any(|s| s.kind == "insert" && s.text.contains("15")));
        assert_eq!(ls.last().unwrap().end_char, "付款期限：30工作日".chars().count());
        assert_eq!(rs.last().unwrap().end_char, "付款期限：15自然日".chars().count());

        // Oversized line falls back cleanly in linear time without OOM or panic.
        let big_l = format!("PREFIX_{}_SUFFIX", "A".repeat(4_000));
        let big_r = format!("PREFIX_{}_SUFFIX", "B".repeat(4_000));
        let (bl, br) = compute_window_inline_char_diffs(&big_l, &big_r);
        assert_eq!(bl.len(), 3);
        assert_eq!(br.len(), 3);
        assert_eq!(bl[0].text, "PREFIX_");
        assert_eq!(bl[1].kind, "delete");
        assert_eq!(br[1].kind, "insert");
        assert_eq!(bl[2].text, "_SUFFIX");
    }

    #[test]
    fn three_way_large_window_synchronizes_anchors_and_marks_conflicts() {
        let dir = std::env::temp_dir().join(format!("cleardiff-3way-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let bp = dir.join("base.log");
        let lp = dir.join("left.log");
        let rp = dir.join("right.log");

        // Build 600 lines across 3 windows (200 lines/window):
        // - Window 0:
        //   - line 5: Left inserts 10 extra lines (tests sparse-anchor resync in Window 1 & 2!)
        //   - line 20: Left-only change
        //   - line 30: Right-only change
        //   - line 40: Both make identical change (BothSame)
        //   - line 50: Left & Right make conflicting changes (Conflict!)
        // - Window 2 (line 520): Conflicting change in later re-synced window
        {
            let mut bf = File::create(&bp).unwrap();
            let mut lf = File::create(&lp).unwrap();
            let mut rf = File::create(&rp).unwrap();
            for i in 1..=600 {
                let base_line = format!("2027-01-02 REC-{i:04} shard-{} ok", i * 13);
                writeln!(bf, "{base_line}").unwrap();

                if i == 5 {
                    for ins in 1..=10 {
                        writeln!(lf, "2027-01-02 LEFT-INSERT-{ins:02}").unwrap();
                    }
                }

                match i {
                    20 => {
                        writeln!(lf, "2027-01-02 REC-0020 shard-260 LEFT-ONLY").unwrap();
                        writeln!(rf, "{base_line}").unwrap();
                    }
                    30 => {
                        writeln!(lf, "{base_line}").unwrap();
                        writeln!(rf, "2027-01-02 REC-0030 shard-390 RIGHT-ONLY").unwrap();
                    }
                    40 => {
                        writeln!(lf, "2027-01-02 REC-0040 shard-520 SAME-FIX").unwrap();
                        writeln!(rf, "2027-01-02 REC-0040 shard-520 SAME-FIX").unwrap();
                    }
                    50 => {
                        writeln!(lf, "2027-01-02 REC-0050 shard-650 LEFT-CONFLICT").unwrap();
                        writeln!(rf, "2027-01-02 REC-0050 shard-650 RIGHT-CONFLICT").unwrap();
                    }
                    520 => {
                        writeln!(lf, "2027-01-02 REC-0520 shard-6760 LEFT-WIN2").unwrap();
                        writeln!(rf, "2027-01-02 REC-0520 shard-6760 RIGHT-WIN2").unwrap();
                    }
                    _ => {
                        writeln!(lf, "{base_line}").unwrap();
                        writeln!(rf, "{base_line}").unwrap();
                    }
                }
            }
        }

        let w0 = read_large_text_three_way_window(
            bp.to_str().unwrap(),
            lp.to_str().unwrap(),
            rp.to_str().unwrap(),
            0,
            200,
        )
        .unwrap();
        assert_eq!(w0.total_windows, 3);
        assert_eq!(w0.conflict_count, 1);
        assert!(w0.left_change_count >= 11);
        assert_eq!(w0.right_change_count, 1);
        assert_eq!(w0.both_same_count, 1);
        let c_row = w0.rows.iter().find(|r| r.is_conflict).expect("expected conflict row");
        assert_eq!(c_row.base_line_no, Some(50));
        assert_eq!(c_row.status, LargeThreeWayRowStatus::Conflict);
        assert!(c_row.left_text.contains("LEFT-CONFLICT"));
        assert!(c_row.right_text.contains("RIGHT-CONFLICT"));
        assert!(!c_row.left_inline_spans.is_empty());
        assert!(!c_row.right_inline_spans.is_empty());

        // Window 1 must resync Left by +10 lines and have ZERO conflicts / changes!
        let w1 = read_large_text_three_way_window(
            bp.to_str().unwrap(),
            lp.to_str().unwrap(),
            rp.to_str().unwrap(),
            1,
            200,
        )
        .unwrap();
        assert_eq!(w1.left_resync_delta, 10);
        assert_eq!(w1.right_resync_delta, 0);
        assert_eq!(w1.conflict_count, 0);
        assert_eq!(w1.left_change_count, 0);
        assert_eq!(w1.right_change_count, 0);

        // Window 2 must stay resynced and detect the exact single conflict on base line 520!
        let w2 = read_large_text_three_way_window(
            bp.to_str().unwrap(),
            lp.to_str().unwrap(),
            rp.to_str().unwrap(),
            2,
            200,
        )
        .unwrap();
        assert_eq!(w2.left_resync_delta, 10);
        assert_eq!(w2.conflict_count, 1);
        let c2 = w2.rows.iter().find(|r| r.is_conflict).unwrap();
        assert_eq!(c2.base_line_no, Some(520));

        let _ = fs::remove_dir_all(&dir);
    }
}
