use std::time::{Duration, Instant};

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use similar::{DiffOp, TextDiff};

use crate::text::{diff_texts, DiffRowKind, TextDiffOptions};

/// Upper bounds for intra-line word-level 3-way auto-merge so huge minified lines stay bounded.
const MAX_WORD_MERGE_LINE_BYTES: usize = 16_384;
const MAX_WORD_MERGE_TOKENS: usize = 4_096;
const WORD_MERGE_TIMEOUT: Duration = Duration::from_millis(50);

/// Bounds for user-supplied regex auto-resolve rules to prevent ReDoS and unbounded work.
const MAX_MERGE_REGEX_RULES: usize = 32;
const MAX_MERGE_REGEX_LEN: usize = 1_024;
const MERGE_REGEX_SIZE_LIMIT: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MergeHunkKind {
    Equal,
    LeftChanged,
    RightChanged,
    BothSame,
    Conflict,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MergeResolution {
    AutoMerged,
    Unresolved,
    TakeLeft,
    TakeRight,
    TakeBase,
    TakeLeftRight,
    TakeRightLeft,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeHunk {
    pub id: usize,
    pub kind: MergeHunkKind,
    pub resolution: MergeResolution,
    pub base_start: usize,
    pub left_start: usize,
    pub right_start: usize,
    pub base_lines: Vec<String>,
    pub left_lines: Vec<String>,
    pub right_lines: Vec<String>,
    pub merged_lines: Vec<String>,
    #[serde(default)]
    pub word_auto_merged: bool,
    #[serde(default)]
    pub regex_auto_resolved: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreeWayMergeResult {
    pub hunks: Vec<MergeHunk>,
    pub merged_text: String,
    pub conflict_count: usize,
    pub auto_merged_count: usize,
}

/// A user-pinned 1-based line alignment anchor across Base, Left, and Right panes.
/// Supply at least two panes; any omitted (`None`) pane is resolved automatically from
/// the base-to-side diff so all segments before and after the anchor merge independently.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ThreeWayAlignmentAnchor {
    pub base_line: Option<usize>,
    pub left_line: Option<usize>,
    pub right_line: Option<usize>,
}

/// A regex-based auto-resolution rule tested against remaining 3-way merge conflict hunks.
///
/// `prefer` specifies which side to select when `pattern` matches (`"left"`, `"right"`, or `"base"`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeRegexRule {
    pub pattern: String,
    pub prefer: String,
    #[serde(default)]
    pub case_insensitive: bool,
}

/// Comparison options controlling how 3-way merge matches lines against the base ancestor.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MergeOptions {
    pub ignore_case: bool,
    pub ignore_whitespace: bool,
    pub manual_anchors: Vec<ThreeWayAlignmentAnchor>,
    #[serde(default)]
    pub auto_resolve_word_level: bool,
    #[serde(default)]
    pub regex_auto_resolve_rules: Vec<MergeRegexRule>,
}

/// Alias for `MergeOptions` matching 3-way merge configuration naming.
pub type ThreeWayMergeOptions = MergeOptions;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TwoWayMergeHunkKind {
    Equal,
    LeftOnly,
    RightOnly,
    Modified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TwoWayMergeChoice {
    AutoEqual,
    Unresolved,
    Left,
    Right,
    BothLeftFirst,
    BothRightFirst,
    Neither,
    Custom,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TwoWayMergeHunk {
    pub id: usize,
    pub kind: TwoWayMergeHunkKind,
    pub choice: TwoWayMergeChoice,
    pub left_start: usize,
    pub right_start: usize,
    pub left_lines: Vec<String>,
    pub right_lines: Vec<String>,
    pub merged_lines: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TwoWayMergeResult {
    pub hunks: Vec<TwoWayMergeHunk>,
    pub merged_text: String,
    pub equal_hunk_count: usize,
    pub diff_hunk_count: usize,
    pub unresolved_count: usize,
}

#[derive(Debug, Clone)]
struct EditRange {
    base_start: usize,
    base_end: usize,
    side_end: usize,
}

#[derive(Debug, Clone, Copy)]
struct TokenEdit {
    base_start: usize,
    base_end: usize,
    side_start: usize,
    side_end: usize,
}

fn is_cjk_ideograph_or_kana(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3040..=0x30FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0x20000..=0x2A6DF
    )
}

/// Tokenizes a single line into lossless slices of words/identifiers, numbers, whitespace runs,
/// and individual punctuation/symbol/CJK tokens such that `tokens.concat() == line`.
fn tokenize_merge_line(line: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        let Some(ch) = line[i..].chars().next() else {
            break;
        };
        let start = i;
        if ch.is_whitespace() {
            i += ch.len_utf8();
            while i < len {
                let Some(next) = line[i..].chars().next() else {
                    break;
                };
                if next.is_whitespace() {
                    i += next.len_utf8();
                } else {
                    break;
                }
            }
        } else if ch.is_ascii_digit() {
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
        } else if ch == '_' || (ch.is_alphabetic() && !is_cjk_ideograph_or_kana(ch)) {
            i += ch.len_utf8();
            while i < len {
                let Some(next) = line[i..].chars().next() else {
                    break;
                };
                if next == '_' || (next.is_alphanumeric() && !is_cjk_ideograph_or_kana(next)) {
                    i += next.len_utf8();
                } else {
                    break;
                }
            }
        } else {
            i += ch.len_utf8();
        }
        tokens.push(&line[start..i]);
    }
    tokens
}

fn diff_ops_to_token_edits(ops: &[DiffOp]) -> Vec<TokenEdit> {
    let mut edits = Vec::new();
    for op in ops {
        match *op {
            DiffOp::Equal { .. } => {}
            DiffOp::Delete {
                old_index,
                old_len,
                new_index,
            } => edits.push(TokenEdit {
                base_start: old_index,
                base_end: old_index + old_len,
                side_start: new_index,
                side_end: new_index,
            }),
            DiffOp::Insert {
                old_index,
                new_index,
                new_len,
            } => edits.push(TokenEdit {
                base_start: old_index,
                base_end: old_index,
                side_start: new_index,
                side_end: new_index + new_len,
            }),
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => edits.push(TokenEdit {
                base_start: old_index,
                base_end: old_index + old_len,
                side_start: new_index,
                side_end: new_index + new_len,
            }),
        }
    }
    edits
}

/// Attempts a lossless token-level 3-way merge of a single line `(base, left, right)`.
///
/// Tokenizes each line into words/identifiers, numeric literals, whitespace runs, and
/// punctuation/symbol tokens, computes `(base -> left)` and `(base -> right)` token diffs,
/// and combines both sides when no edited spans overlap or touch (or when identical edits
/// apply to the exact same base token span). Returns `None` if edits conflict or exceed
/// bounded complexity limits.
pub fn try_merge_line_word_level(base: &str, left: &str, right: &str) -> Option<String> {
    if left == right {
        return Some(left.to_string());
    }
    if left == base {
        return Some(right.to_string());
    }
    if right == base {
        return Some(left.to_string());
    }
    if base.len() > MAX_WORD_MERGE_LINE_BYTES
        || left.len() > MAX_WORD_MERGE_LINE_BYTES
        || right.len() > MAX_WORD_MERGE_LINE_BYTES
    {
        return None;
    }

    let base_toks = tokenize_merge_line(base);
    let left_toks = tokenize_merge_line(left);
    let right_toks = tokenize_merge_line(right);
    if base_toks.len() > MAX_WORD_MERGE_TOKENS
        || left_toks.len() > MAX_WORD_MERGE_TOKENS
        || right_toks.len() > MAX_WORD_MERGE_TOKENS
    {
        return None;
    }

    let started = Instant::now();
    let left_diff = TextDiff::configure()
        .timeout(WORD_MERGE_TIMEOUT)
        .diff_slices(&base_toks, &left_toks);
    if started.elapsed() >= WORD_MERGE_TIMEOUT {
        return None;
    }
    let right_started = Instant::now();
    let right_diff = TextDiff::configure()
        .timeout(WORD_MERGE_TIMEOUT)
        .diff_slices(&base_toks, &right_toks);
    if right_started.elapsed() >= WORD_MERGE_TIMEOUT {
        return None;
    }

    let left_edits = diff_ops_to_token_edits(left_diff.ops());
    let right_edits = diff_ops_to_token_edits(right_diff.ops());

    let mut out = String::with_capacity(left.len().max(right.len()) + 16);
    let mut base_pos = 0usize;
    let mut li = 0usize;
    let mut ri = 0usize;

    while li < left_edits.len() || ri < right_edits.len() {
        match (left_edits.get(li), right_edits.get(ri)) {
            (Some(l), None) => {
                for tok in &base_toks[base_pos..l.base_start] {
                    out.push_str(tok);
                }
                for tok in &left_toks[l.side_start..l.side_end] {
                    out.push_str(tok);
                }
                base_pos = l.base_end;
                li += 1;
            }
            (None, Some(r)) => {
                for tok in &base_toks[base_pos..r.base_start] {
                    out.push_str(tok);
                }
                for tok in &right_toks[r.side_start..r.side_end] {
                    out.push_str(tok);
                }
                base_pos = r.base_end;
                ri += 1;
            }
            (Some(l), Some(r)) => {
                if l.base_end < r.base_start {
                    for tok in &base_toks[base_pos..l.base_start] {
                        out.push_str(tok);
                    }
                    for tok in &left_toks[l.side_start..l.side_end] {
                        out.push_str(tok);
                    }
                    base_pos = l.base_end;
                    li += 1;
                } else if r.base_end < l.base_start {
                    for tok in &base_toks[base_pos..r.base_start] {
                        out.push_str(tok);
                    }
                    for tok in &right_toks[r.side_start..r.side_end] {
                        out.push_str(tok);
                    }
                    base_pos = r.base_end;
                    ri += 1;
                } else if l.base_start == r.base_start
                    && l.base_end == r.base_end
                    && left_toks[l.side_start..l.side_end] == right_toks[r.side_start..r.side_end]
                {
                    // Identical edit on the exact same base token span.
                    for tok in &base_toks[base_pos..l.base_start] {
                        out.push_str(tok);
                    }
                    for tok in &left_toks[l.side_start..l.side_end] {
                        out.push_str(tok);
                    }
                    base_pos = l.base_end;
                    li += 1;
                    ri += 1;
                } else {
                    // Overlapping or directly touching conflicting edits.
                    return None;
                }
            }
            (None, None) => break,
        }
    }

    for tok in &base_toks[base_pos..] {
        out.push_str(tok);
    }

    Some(out)
}

fn try_merge_hunk_lines_word_level(
    base_lines: &[String],
    left_lines: &[String],
    right_lines: &[String],
    opts: &MergeOptions,
) -> Option<Vec<String>> {
    if base_lines.is_empty()
        || base_lines.len() != left_lines.len()
        || left_lines.len() != right_lines.len()
    {
        return None;
    }

    let use_norm = opts.ignore_case || opts.ignore_whitespace;
    let mut merged = Vec::with_capacity(base_lines.len());
    for i in 0..base_lines.len() {
        let b = &base_lines[i];
        let l = &left_lines[i];
        let r = &right_lines[i];
        if use_norm {
            let bn = normalize_merge_line(b, opts);
            let ln = normalize_merge_line(l, opts);
            let rn = normalize_merge_line(r, opts);
            if ln == rn {
                merged.push(l.clone());
                continue;
            }
            if ln == bn {
                merged.push(r.clone());
                continue;
            }
            if rn == bn {
                merged.push(l.clone());
                continue;
            }
        }
        let line_merged = try_merge_line_word_level(b, l, r)?;
        merged.push(line_merged);
    }
    Some(merged)
}

fn normalize_merge_line(line: &str, opts: &MergeOptions) -> String {
    let mut s = if opts.ignore_whitespace {
        line.split_whitespace().collect::<Vec<_>>().join(" ")
    } else {
        line.to_string()
    };
    if opts.ignore_case {
        s = s.to_lowercase();
    }
    s
}

fn collect_diff_ops(base: &[String], side: &[String]) -> Vec<DiffOp> {
    let base_refs: Vec<&str> = base.iter().map(String::as_str).collect();
    let side_refs: Vec<&str> = side.iter().map(String::as_str).collect();
    TextDiff::configure()
        .timeout(Duration::from_secs(3))
        .diff_slices(&base_refs, &side_refs)
        .ops()
        .to_vec()
}

fn ops_to_edit_ranges(ops: &[DiffOp]) -> Vec<EditRange> {
    let mut edits = Vec::new();
    for op in ops {
        match *op {
            DiffOp::Equal { .. } => {}
            DiffOp::Delete {
                old_index,
                old_len,
                new_index,
            } => edits.push(EditRange {
                base_start: old_index,
                base_end: old_index + old_len,
                side_end: new_index,
            }),
            DiffOp::Insert {
                old_index,
                new_index,
                new_len,
            } => edits.push(EditRange {
                base_start: old_index,
                base_end: old_index,
                side_end: new_index + new_len,
            }),
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => edits.push(EditRange {
                base_start: old_index,
                base_end: old_index + old_len,
                side_end: new_index + new_len,
            }),
        }
    }
    edits
}

fn collect_edits(base: &[String], side: &[String]) -> Vec<EditRange> {
    let ops = collect_diff_ops(base, side);
    ops_to_edit_ranges(&ops)
}

fn map_base_to_side(ops: &[DiffOp], b0: usize, side_len: usize) -> (usize, usize) {
    for op in ops {
        match *op {
            DiffOp::Equal {
                old_index,
                new_index,
                len,
            } if b0 >= old_index && b0 < old_index + len => {
                let pos = new_index + (b0 - old_index);
                return (pos, (pos + 1).min(side_len));
            }
            DiffOp::Delete {
                old_index,
                old_len,
                new_index,
            } if b0 >= old_index && b0 < old_index + old_len => {
                return (new_index, new_index);
            }
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } if b0 >= old_index && b0 < old_index + old_len => {
                if new_len == 0 {
                    return (new_index, new_index);
                }
                let rel = ((b0 - old_index) * new_len) / old_len.max(1);
                let pos = (new_index + rel).min(side_len.saturating_sub(1));
                return (pos, (pos + 1).min(side_len));
            }
            _ => {}
        }
    }
    (side_len, side_len)
}

fn map_side_to_base(ops: &[DiffOp], s0: usize, base_len: usize) -> (usize, usize) {
    for op in ops {
        match *op {
            DiffOp::Equal {
                old_index,
                new_index,
                len,
            } if s0 >= new_index && s0 < new_index + len => {
                let pos = old_index + (s0 - new_index);
                return (pos, (pos + 1).min(base_len));
            }
            DiffOp::Insert {
                old_index,
                new_index,
                new_len,
            } if s0 >= new_index && s0 < new_index + new_len => {
                return (old_index, old_index);
            }
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } if s0 >= new_index && s0 < new_index + new_len => {
                if old_len == 0 {
                    return (old_index, old_index);
                }
                let rel = ((s0 - new_index) * old_len) / new_len.max(1);
                let pos = (old_index + rel).min(base_len.saturating_sub(1));
                return (pos, (pos + 1).min(base_len));
            }
            _ => {}
        }
    }
    (base_len, base_len)
}

#[derive(Debug, Clone, Copy)]
struct ResolvedAnchor {
    base_start: usize,
    base_end: usize,
    left_start: usize,
    left_end: usize,
    right_start: usize,
    right_end: usize,
}

fn format_conflict_markers(l_seg: &[String], r_seg: &[String]) -> Vec<String> {
    let mut markers = Vec::with_capacity(l_seg.len() + r_seg.len() + 3);
    markers.push("<<<<<<< LEFT".to_string());
    markers.extend(l_seg.iter().cloned());
    markers.push("=======".to_string());
    markers.extend(r_seg.iter().cloned());
    markers.push(">>>>>>> RIGHT".to_string());
    markers
}

struct SegmentSlices<'a> {
    base: &'a [String],
    left: &'a [String],
    right: &'a [String],
    base_offset: usize,
    left_offset: usize,
    right_offset: usize,
}

fn merge_three_way_segment(seg: &SegmentSlices<'_>, opts: &MergeOptions) -> Vec<MergeHunk> {
    let base_lines = seg.base;
    let left_lines = seg.left;
    let right_lines = seg.right;

    if base_lines.is_empty() && left_lines.is_empty() && right_lines.is_empty() {
        return Vec::new();
    }

    let use_norm = opts.ignore_case || opts.ignore_whitespace;
    let (norm_vecs, (left_edits, right_edits)) = if use_norm {
        let base_norm: Vec<String> = base_lines
            .iter()
            .map(|l| normalize_merge_line(l, opts))
            .collect();
        let left_norm: Vec<String> = left_lines
            .iter()
            .map(|l| normalize_merge_line(l, opts))
            .collect();
        let right_norm: Vec<String> = right_lines
            .iter()
            .map(|l| normalize_merge_line(l, opts))
            .collect();
        let edits = if base_norm.len() >= 1000 {
            std::thread::scope(|s| {
                let lh = s.spawn(|| collect_edits(&base_norm, &left_norm));
                let r = collect_edits(&base_norm, &right_norm);
                let l = lh
                    .join()
                    .unwrap_or_else(|_| collect_edits(&base_norm, &left_norm));
                (l, r)
            })
        } else {
            (
                collect_edits(&base_norm, &left_norm),
                collect_edits(&base_norm, &right_norm),
            )
        };
        (Some((left_norm, right_norm)), edits)
    } else {
        let edits = if base_lines.len() >= 1000 {
            std::thread::scope(|s| {
                let lh = s.spawn(|| collect_edits(base_lines, left_lines));
                let r = collect_edits(base_lines, right_lines);
                let l = lh
                    .join()
                    .unwrap_or_else(|_| collect_edits(base_lines, left_lines));
                (l, r)
            })
        } else {
            (
                collect_edits(base_lines, left_lines),
                collect_edits(base_lines, right_lines),
            )
        };
        (None, edits)
    };

    let mut hunks: Vec<MergeHunk> = Vec::new();

    let mut li = 0usize;
    let mut ri = 0usize;
    let mut base_pos = 0usize;
    let mut left_pos = 0usize;
    let mut right_pos = 0usize;

    while li < left_edits.len() || ri < right_edits.len() {
        let next_l = left_edits
            .get(li)
            .map(|e| e.base_start)
            .unwrap_or(usize::MAX);
        let next_r = right_edits
            .get(ri)
            .map(|e| e.base_start)
            .unwrap_or(usize::MAX);
        let next_start = next_l.min(next_r);

        // Emit unchanged region before next edit
        if next_start > base_pos {
            let count = next_start - base_pos;
            let b_slice = base_lines[base_pos..next_start].to_vec();
            let l_end = (left_pos + count).min(left_lines.len());
            let r_end = (right_pos + count).min(right_lines.len());
            hunks.push(MergeHunk {
                id: hunks.len(),
                kind: MergeHunkKind::Equal,
                resolution: MergeResolution::AutoMerged,
                base_start: seg.base_offset + base_pos + 1,
                left_start: seg.left_offset + left_pos + 1,
                right_start: seg.right_offset + right_pos + 1,
                base_lines: b_slice.clone(),
                left_lines: left_lines[left_pos..l_end].to_vec(),
                right_lines: right_lines[right_pos..r_end].to_vec(),
                merged_lines: b_slice,
                word_auto_merged: false,
                regex_auto_resolved: false,
            });
            base_pos = next_start;
            left_pos = l_end;
            right_pos = r_end;
        }

        // Gather all overlapping edits from left and right
        let mut span_base_end = next_start;
        let mut has_left = false;
        let mut has_right = false;
        let mut span_left_end = left_pos;
        let mut span_right_end = right_pos;

        if next_l == next_start {
            span_base_end = span_base_end.max(left_edits[li].base_end);
        }
        if next_r == next_start {
            span_base_end = span_base_end.max(right_edits[ri].base_end);
        }

        loop {
            let mut extended = false;
            while li < left_edits.len() {
                let e = &left_edits[li];
                let overlaps = e.base_start < span_base_end
                    || (e.base_start == span_base_end
                        && (e.base_start == next_start || !has_left && e.base_start == e.base_end));
                if overlaps {
                    has_left = true;
                    if e.base_end > span_base_end {
                        span_base_end = e.base_end;
                        extended = true;
                    }
                    span_left_end = e.side_end;
                    li += 1;
                } else {
                    break;
                }
            }
            while ri < right_edits.len() {
                let e = &right_edits[ri];
                let overlaps = e.base_start < span_base_end
                    || (e.base_start == span_base_end
                        && (e.base_start == next_start
                            || !has_right && e.base_start == e.base_end));
                if overlaps {
                    has_right = true;
                    if e.base_end > span_base_end {
                        span_base_end = e.base_end;
                        extended = true;
                    }
                    span_right_end = e.side_end;
                    ri += 1;
                } else {
                    break;
                }
            }
            if !extended {
                break;
            }
        }

        // Advance unmodified side cursor proportionally to base span
        let base_delta = span_base_end - base_pos;
        if !has_left {
            span_left_end = (left_pos + base_delta).min(left_lines.len());
        } else if let Some(prev_l) = li.checked_sub(1).and_then(|idx| left_edits.get(idx)) {
            if span_base_end > prev_l.base_end {
                span_left_end =
                    (prev_l.side_end + (span_base_end - prev_l.base_end)).min(left_lines.len());
            }
        }

        if !has_right {
            span_right_end = (right_pos + base_delta).min(right_lines.len());
        } else if let Some(prev_r) = ri.checked_sub(1).and_then(|idx| right_edits.get(idx)) {
            if span_base_end > prev_r.base_end {
                span_right_end =
                    (prev_r.side_end + (span_base_end - prev_r.base_end)).min(right_lines.len());
            }
        }

        let b_seg = base_lines[base_pos..span_base_end].to_vec();
        let l_seg = left_lines[left_pos..span_left_end].to_vec();
        let r_seg = right_lines[right_pos..span_right_end].to_vec();

        let sides_equivalent = if let Some((ref ln, ref rn)) = norm_vecs {
            ln[left_pos..span_left_end] == rn[right_pos..span_right_end]
        } else {
            l_seg == r_seg
        };

        let mut word_auto_merged = false;
        let (kind, resolution, merged_seg) = if has_left && !has_right {
            (
                MergeHunkKind::LeftChanged,
                MergeResolution::AutoMerged,
                l_seg.clone(),
            )
        } else if !has_left && has_right {
            (
                MergeHunkKind::RightChanged,
                MergeResolution::AutoMerged,
                r_seg.clone(),
            )
        } else if sides_equivalent {
            (
                MergeHunkKind::BothSame,
                MergeResolution::AutoMerged,
                l_seg.clone(),
            )
        } else if opts.auto_resolve_word_level {
            if let Some(word_merged) =
                try_merge_hunk_lines_word_level(&b_seg, &l_seg, &r_seg, opts)
            {
                word_auto_merged = true;
                (
                    MergeHunkKind::BothSame,
                    MergeResolution::AutoMerged,
                    word_merged,
                )
            } else {
                (
                    MergeHunkKind::Conflict,
                    MergeResolution::Unresolved,
                    format_conflict_markers(&l_seg, &r_seg),
                )
            }
        } else {
            (
                MergeHunkKind::Conflict,
                MergeResolution::Unresolved,
                format_conflict_markers(&l_seg, &r_seg),
            )
        };

        hunks.push(MergeHunk {
            id: hunks.len(),
            kind,
            resolution,
            base_start: seg.base_offset + base_pos + 1,
            left_start: seg.left_offset + left_pos + 1,
            right_start: seg.right_offset + right_pos + 1,
            base_lines: b_seg,
            left_lines: l_seg,
            right_lines: r_seg,
            merged_lines: merged_seg,
            word_auto_merged,
            regex_auto_resolved: false,
        });

        base_pos = span_base_end;
        left_pos = span_left_end;
        right_pos = span_right_end;
    }

    // Trailing equal lines
    if base_pos < base_lines.len() {
        let b_slice = base_lines[base_pos..].to_vec();
        let l_slice = if left_pos <= left_lines.len() {
            left_lines[left_pos..].to_vec()
        } else {
            Vec::new()
        };
        let r_slice = if right_pos <= right_lines.len() {
            right_lines[right_pos..].to_vec()
        } else {
            Vec::new()
        };
        hunks.push(MergeHunk {
            id: hunks.len(),
            kind: MergeHunkKind::Equal,
            resolution: MergeResolution::AutoMerged,
            base_start: seg.base_offset + base_pos + 1,
            left_start: seg.left_offset + left_pos + 1,
            right_start: seg.right_offset + right_pos + 1,
            base_lines: b_slice.clone(),
            left_lines: l_slice,
            right_lines: r_slice,
            merged_lines: b_slice,
            word_auto_merged: false,
            regex_auto_resolved: false,
        });
    }

    hunks
}

fn build_anchored_line_hunk(
    base_lines: &[String],
    left_lines: &[String],
    right_lines: &[String],
    anchor: ResolvedAnchor,
    opts: &MergeOptions,
) -> Option<MergeHunk> {
    let b_seg = base_lines[anchor.base_start..anchor.base_end].to_vec();
    let l_seg = left_lines[anchor.left_start..anchor.left_end].to_vec();
    let r_seg = right_lines[anchor.right_start..anchor.right_end].to_vec();
    if b_seg.is_empty() && l_seg.is_empty() && r_seg.is_empty() {
        return None;
    }

    let norm = |slice: &[String]| -> Vec<String> {
        if opts.ignore_case || opts.ignore_whitespace {
            slice
                .iter()
                .map(|line| normalize_merge_line(line, opts))
                .collect()
        } else {
            slice.to_vec()
        }
    };
    let b_norm = norm(&b_seg);
    let l_norm = norm(&l_seg);
    let r_norm = norm(&r_seg);

    let l_eq_b = l_norm == b_norm;
    let r_eq_b = r_norm == b_norm;
    let l_eq_r = l_norm == r_norm;

    let mut word_auto_merged = false;
    let (kind, resolution, merged_lines) = if l_eq_b && r_eq_b {
        (
            MergeHunkKind::Equal,
            MergeResolution::AutoMerged,
            b_seg.clone(),
        )
    } else if !l_eq_b && r_eq_b {
        (
            MergeHunkKind::LeftChanged,
            MergeResolution::AutoMerged,
            l_seg.clone(),
        )
    } else if l_eq_b && !r_eq_b {
        (
            MergeHunkKind::RightChanged,
            MergeResolution::AutoMerged,
            r_seg.clone(),
        )
    } else if l_eq_r {
        (
            MergeHunkKind::BothSame,
            MergeResolution::AutoMerged,
            l_seg.clone(),
        )
    } else if opts.auto_resolve_word_level {
        if let Some(word_merged) = try_merge_hunk_lines_word_level(&b_seg, &l_seg, &r_seg, opts) {
            word_auto_merged = true;
            (
                MergeHunkKind::BothSame,
                MergeResolution::AutoMerged,
                word_merged,
            )
        } else {
            (
                MergeHunkKind::Conflict,
                MergeResolution::Unresolved,
                format_conflict_markers(&l_seg, &r_seg),
            )
        }
    } else {
        (
            MergeHunkKind::Conflict,
            MergeResolution::Unresolved,
            format_conflict_markers(&l_seg, &r_seg),
        )
    };

    Some(MergeHunk {
        id: 0,
        kind,
        resolution,
        base_start: anchor.base_start + 1,
        left_start: anchor.left_start + 1,
        right_start: anchor.right_start + 1,
        base_lines: b_seg,
        left_lines: l_seg,
        right_lines: r_seg,
        merged_lines,
        word_auto_merged,
        regex_auto_resolved: false,
    })
}

fn resolve_anchors(
    base_lines: &[String],
    left_lines: &[String],
    right_lines: &[String],
    opts: &MergeOptions,
) -> Vec<ResolvedAnchor> {
    let mut needs_global_diff = false;
    for a in &opts.manual_anchors {
        let count = usize::from(a.base_line.is_some())
            + usize::from(a.left_line.is_some())
            + usize::from(a.right_line.is_some());
        if count == 2 {
            needs_global_diff = true;
            break;
        }
    }

    let global_ops = if needs_global_diff {
        let use_norm = opts.ignore_case || opts.ignore_whitespace;
        if use_norm {
            let bn: Vec<String> = base_lines
                .iter()
                .map(|l| normalize_merge_line(l, opts))
                .collect();
            let ln: Vec<String> = left_lines
                .iter()
                .map(|l| normalize_merge_line(l, opts))
                .collect();
            let rn: Vec<String> = right_lines
                .iter()
                .map(|l| normalize_merge_line(l, opts))
                .collect();
            Some((collect_diff_ops(&bn, &ln), collect_diff_ops(&bn, &rn)))
        } else {
            Some((
                collect_diff_ops(base_lines, left_lines),
                collect_diff_ops(base_lines, right_lines),
            ))
        }
    } else {
        None
    };

    let valid_1based = |opt: Option<usize>, len: usize| -> Result<Option<usize>, ()> {
        match opt {
            None => Ok(None),
            Some(0) => Err(()),
            Some(n) if n > len => Err(()),
            Some(n) => Ok(Some(n - 1)),
        }
    };

    let mut resolved: Vec<ResolvedAnchor> = Vec::with_capacity(opts.manual_anchors.len());
    for a in &opts.manual_anchors {
        let Ok(b_opt) = valid_1based(a.base_line, base_lines.len()) else {
            continue;
        };
        let Ok(l_opt) = valid_1based(a.left_line, left_lines.len()) else {
            continue;
        };
        let Ok(r_opt) = valid_1based(a.right_line, right_lines.len()) else {
            continue;
        };

        let anchor = match (b_opt, l_opt, r_opt) {
            (Some(b), Some(l), Some(r)) => ResolvedAnchor {
                base_start: b,
                base_end: b + 1,
                left_start: l,
                left_end: l + 1,
                right_start: r,
                right_end: r + 1,
            },
            (Some(b), Some(l), None) => {
                let (_, r_ops) = global_ops
                    .as_ref()
                    .expect("global ops computed for 2-pane anchor");
                let (rs, re) = map_base_to_side(r_ops, b, right_lines.len());
                ResolvedAnchor {
                    base_start: b,
                    base_end: b + 1,
                    left_start: l,
                    left_end: l + 1,
                    right_start: rs,
                    right_end: re,
                }
            }
            (Some(b), None, Some(r)) => {
                let (l_ops, _) = global_ops
                    .as_ref()
                    .expect("global ops computed for 2-pane anchor");
                let (ls, le) = map_base_to_side(l_ops, b, left_lines.len());
                ResolvedAnchor {
                    base_start: b,
                    base_end: b + 1,
                    left_start: ls,
                    left_end: le,
                    right_start: r,
                    right_end: r + 1,
                }
            }
            (None, Some(l), Some(r)) => {
                let (l_ops, r_ops) = global_ops
                    .as_ref()
                    .expect("global ops computed for 2-pane anchor");
                let (lb_s, lb_e) = map_side_to_base(l_ops, l, base_lines.len());
                let (rb_s, rb_e) = map_side_to_base(r_ops, r, base_lines.len());
                let (bs, be) = if lb_e > lb_s {
                    (lb_s, lb_e)
                } else if rb_e > rb_s {
                    (rb_s, rb_e)
                } else {
                    (lb_s.min(rb_s), lb_s.min(rb_s))
                };
                ResolvedAnchor {
                    base_start: bs,
                    base_end: be,
                    left_start: l,
                    left_end: l + 1,
                    right_start: r,
                    right_end: r + 1,
                }
            }
            _ => continue,
        };
        resolved.push(anchor);
    }

    resolved.sort_by_key(|a| (a.base_start, a.left_start, a.right_start));

    let mut accepted: Vec<ResolvedAnchor> = Vec::with_capacity(resolved.len());
    let mut min_b = 0usize;
    let mut min_l = 0usize;
    let mut min_r = 0usize;
    for a in resolved {
        if a.base_start < min_b || a.left_start < min_l || a.right_start < min_r {
            continue;
        }
        // Skip exact duplicate anchor
        if let Some(prev) = accepted.last() {
            if prev.base_start == a.base_start
                && prev.base_end == a.base_end
                && prev.left_start == a.left_start
                && prev.left_end == a.left_end
                && prev.right_start == a.right_start
                && prev.right_end == a.right_end
            {
                continue;
            }
        }
        min_b = a.base_end;
        min_l = a.left_end;
        min_r = a.right_end;
        accepted.push(a);
    }
    accepted
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RegexPreferSide {
    Left,
    Right,
    Base,
}

struct CompiledMergeRegexRule {
    regex: Regex,
    prefer: RegexPreferSide,
}

fn compile_merge_regex_rules(rules: &[MergeRegexRule]) -> Vec<CompiledMergeRegexRule> {
    rules
        .iter()
        .take(MAX_MERGE_REGEX_RULES)
        .filter_map(|rule| {
            if rule.pattern.is_empty() || rule.pattern.len() > MAX_MERGE_REGEX_LEN {
                return None;
            }
            let prefer = match rule.prefer.trim().to_ascii_lowercase().as_str() {
                "left" => RegexPreferSide::Left,
                "right" => RegexPreferSide::Right,
                "base" => RegexPreferSide::Base,
                _ => return None,
            };
            let regex = RegexBuilder::new(&rule.pattern)
                .case_insensitive(rule.case_insensitive)
                .multi_line(true)
                .size_limit(MERGE_REGEX_SIZE_LIMIT)
                .dfa_size_limit(MERGE_REGEX_SIZE_LIMIT)
                .nest_limit(64)
                .build()
                .ok()?;
            Some(CompiledMergeRegexRule { regex, prefer })
        })
        .collect()
}

fn apply_regex_auto_resolve(hunk: &mut MergeHunk, compiled_rules: &[CompiledMergeRegexRule]) {
    if compiled_rules.is_empty()
        || hunk.kind != MergeHunkKind::Conflict
        || hunk.resolution != MergeResolution::Unresolved
    {
        return;
    }

    let mut parts: Vec<&str> = Vec::with_capacity(
        hunk.left_lines.len() + hunk.right_lines.len() + hunk.base_lines.len(),
    );
    parts.extend(hunk.left_lines.iter().map(String::as_str));
    parts.extend(hunk.right_lines.iter().map(String::as_str));
    parts.extend(hunk.base_lines.iter().map(String::as_str));
    let joined_conflict = parts.join("\n");

    for rule in compiled_rules {
        if rule.regex.is_match(&joined_conflict) {
            match rule.prefer {
                RegexPreferSide::Left => {
                    hunk.resolution = MergeResolution::TakeLeft;
                    hunk.merged_lines = hunk.left_lines.clone();
                }
                RegexPreferSide::Right => {
                    hunk.resolution = MergeResolution::TakeRight;
                    hunk.merged_lines = hunk.right_lines.clone();
                }
                RegexPreferSide::Base => {
                    hunk.resolution = MergeResolution::TakeBase;
                    hunk.merged_lines = hunk.base_lines.clone();
                }
            }
            hunk.regex_auto_resolved = true;
            break;
        }
    }
}

fn finalize_three_way_result(
    raw_hunks: Vec<MergeHunk>,
    compiled_rules: &[CompiledMergeRegexRule],
) -> ThreeWayMergeResult {
    // Coalesce contiguous `Equal` hunks (e.g. across an equal manual anchor line)
    let mut hunks: Vec<MergeHunk> = Vec::with_capacity(raw_hunks.len());
    for h in raw_hunks {
        if let Some(last) = hunks.last_mut() {
            if last.kind == MergeHunkKind::Equal
                && h.kind == MergeHunkKind::Equal
                && last.base_start + last.base_lines.len() == h.base_start
                && last.left_start + last.left_lines.len() == h.left_start
                && last.right_start + last.right_lines.len() == h.right_start
            {
                last.base_lines.extend(h.base_lines);
                last.left_lines.extend(h.left_lines);
                last.right_lines.extend(h.right_lines);
                last.merged_lines.extend(h.merged_lines);
                continue;
            }
        }
        hunks.push(h);
    }

    let mut conflict_count = 0usize;
    let mut auto_merged_count = 0usize;
    for (idx, h) in hunks.iter_mut().enumerate() {
        h.id = idx;
        apply_regex_auto_resolve(h, compiled_rules);
        match h.kind {
            MergeHunkKind::Equal => {}
            MergeHunkKind::LeftChanged
            | MergeHunkKind::RightChanged
            | MergeHunkKind::BothSame => {
                auto_merged_count += 1;
            }
            MergeHunkKind::Conflict => {
                if h.resolution == MergeResolution::Unresolved {
                    conflict_count += 1;
                } else {
                    auto_merged_count += 1;
                }
            }
        }
    }

    let merged_text = hunks
        .iter()
        .flat_map(|h| h.merged_lines.iter().cloned())
        .collect::<Vec<_>>()
        .join("\n");

    ThreeWayMergeResult {
        hunks,
        merged_text,
        conflict_count,
        auto_merged_count,
    }
}

fn to_lines(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .split('\n')
        .map(String::from)
        .collect()
}

/// Performs classic 3-way merge (diff3) aligning Left (ours), Base (ancestor), and Right (theirs).
pub fn merge_three_way(left: &str, base: &str, right: &str) -> ThreeWayMergeResult {
    merge_three_way_with_options(left, base, right, &MergeOptions::default())
}

/// Performs 3-way merge (diff3) with optional case-insensitive, whitespace-insensitive matching,
/// and optional user-pinned manual alignment anchors (`opts.manual_anchors`).
pub fn merge_three_way_with_options(
    left: &str,
    base: &str,
    right: &str,
    opts: &MergeOptions,
) -> ThreeWayMergeResult {
    let left_lines = to_lines(left);
    let base_lines = to_lines(base);
    let right_lines = to_lines(right);
    let compiled_rules = compile_merge_regex_rules(&opts.regex_auto_resolve_rules);

    if opts.manual_anchors.is_empty() {
        let hunks = merge_three_way_segment(
            &SegmentSlices {
                base: &base_lines,
                left: &left_lines,
                right: &right_lines,
                base_offset: 0,
                left_offset: 0,
                right_offset: 0,
            },
            opts,
        );
        return finalize_three_way_result(hunks, &compiled_rules);
    }

    let anchors = resolve_anchors(&base_lines, &left_lines, &right_lines, opts);
    if anchors.is_empty() {
        let hunks = merge_three_way_segment(
            &SegmentSlices {
                base: &base_lines,
                left: &left_lines,
                right: &right_lines,
                base_offset: 0,
                left_offset: 0,
                right_offset: 0,
            },
            opts,
        );
        return finalize_three_way_result(hunks, &compiled_rules);
    }

    let mut all_hunks: Vec<MergeHunk> = Vec::new();
    let mut prev_b = 0usize;
    let mut prev_l = 0usize;
    let mut prev_r = 0usize;

    for anchor in anchors {
        // 1. Independently 3-way merge the segment strictly before this anchor.
        let before = merge_three_way_segment(
            &SegmentSlices {
                base: &base_lines[prev_b..anchor.base_start],
                left: &left_lines[prev_l..anchor.left_start],
                right: &right_lines[prev_r..anchor.right_start],
                base_offset: prev_b,
                left_offset: prev_l,
                right_offset: prev_r,
            },
            opts,
        );
        all_hunks.extend(before);

        // 2. Emit the user-pinned anchor line itself as a forced-aligned hunk.
        if let Some(ah) =
            build_anchored_line_hunk(&base_lines, &left_lines, &right_lines, anchor, opts)
        {
            all_hunks.push(ah);
        }

        prev_b = anchor.base_end;
        prev_l = anchor.left_end;
        prev_r = anchor.right_end;
    }

    // 3. Independently 3-way merge the trailing segment after the last anchor.
    let tail = merge_three_way_segment(
        &SegmentSlices {
            base: &base_lines[prev_b..],
            left: &left_lines[prev_l..],
            right: &right_lines[prev_r..],
            base_offset: prev_b,
            left_offset: prev_l,
            right_offset: prev_r,
        },
        opts,
    );
    all_hunks.extend(tail);

    finalize_three_way_result(all_hunks, &compiled_rules)
}

/// Performs 3-way merge splitting on explicit user-pinned alignment anchors while keeping
/// `opts` (`ignore_case`, `ignore_whitespace`, plus any anchors already in `opts.manual_anchors`).
pub fn merge_three_way_with_anchors(
    left: &str,
    base: &str,
    right: &str,
    opts: &MergeOptions,
    anchors: &[ThreeWayAlignmentAnchor],
) -> ThreeWayMergeResult {
    let mut combined = opts.clone();
    combined.manual_anchors.extend_from_slice(anchors);
    merge_three_way_with_options(left, base, right, &combined)
}

/// Applies a user merge resolution (`Left`, `Right`, `BothLeftFirst`, `BothRightFirst`,
/// `Neither`, `Custom`, or `AutoEqual`) to a single 2-way merge hunk.
pub fn apply_two_way_merge_choice(
    hunk: &mut TwoWayMergeHunk,
    choice: TwoWayMergeChoice,
    custom_lines: Option<Vec<String>>,
) {
    hunk.choice = choice;
    hunk.merged_lines = match choice {
        TwoWayMergeChoice::AutoEqual | TwoWayMergeChoice::Left => hunk.left_lines.clone(),
        TwoWayMergeChoice::Right => hunk.right_lines.clone(),
        TwoWayMergeChoice::BothLeftFirst => {
            let mut out = Vec::with_capacity(hunk.left_lines.len() + hunk.right_lines.len());
            out.extend(hunk.left_lines.iter().cloned());
            out.extend(hunk.right_lines.iter().cloned());
            out
        }
        TwoWayMergeChoice::BothRightFirst => {
            let mut out = Vec::with_capacity(hunk.left_lines.len() + hunk.right_lines.len());
            out.extend(hunk.right_lines.iter().cloned());
            out.extend(hunk.left_lines.iter().cloned());
            out
        }
        TwoWayMergeChoice::Neither | TwoWayMergeChoice::Unresolved => Vec::new(),
        TwoWayMergeChoice::Custom => custom_lines.unwrap_or_default(),
    };
}

/// Joins all `merged_lines` across a 2-way merge hunk list into the final bottom-pane output text.
pub fn render_two_way_merged_text(hunks: &[TwoWayMergeHunk]) -> String {
    hunks
        .iter()
        .flat_map(|h| h.merged_lines.iter().cloned())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Builds 2-way aligned merge hunks (`Equal`, `LeftOnly`, `RightOnly`, `Modified`) for the
/// 2-Way Merge editor with bottom output panel. Equal/unimportant sections are auto-included
/// into `merged_lines`, while difference hunks start `Unresolved` so users can choose
/// Left, Right, Both, Neither, or Custom output lines.
pub fn merge_two_way_lines(
    left: &str,
    right: &str,
    options: &TextDiffOptions,
) -> TwoWayMergeResult {
    let diff_res = diff_texts(left, right, options);
    let mut hunks: Vec<TwoWayMergeHunk> = Vec::new();
    let mut equal_hunk_count = 0usize;
    let mut diff_hunk_count = 0usize;
    let mut unresolved_count = 0usize;

    let mut left_cursor = 1usize;
    let mut right_cursor = 1usize;
    let mut i = 0usize;
    let rows = &diff_res.rows;

    while i < rows.len() {
        let is_equal_like = matches!(rows[i].kind, DiffRowKind::Equal | DiffRowKind::Unimportant);
        if is_equal_like {
            let mut left_start: Option<usize> = None;
            let mut right_start: Option<usize> = None;
            let mut left_lines: Vec<String> = Vec::new();
            let mut right_lines: Vec<String> = Vec::new();
            let mut merged_lines: Vec<String> = Vec::new();

            while i < rows.len()
                && matches!(rows[i].kind, DiffRowKind::Equal | DiffRowKind::Unimportant)
            {
                let row = &rows[i];
                if let Some(ln) = row.left_line_no {
                    if left_start.is_none() {
                        left_start = Some(ln);
                    }
                }
                if let Some(rn) = row.right_line_no {
                    if right_start.is_none() {
                        right_start = Some(rn);
                    }
                }
                if let Some(ref lt) = row.left_text {
                    left_lines.push(lt.clone());
                    merged_lines.push(lt.clone());
                }
                if let Some(ref rt) = row.right_text {
                    right_lines.push(rt.clone());
                }
                i += 1;
            }

            let ls = left_start.unwrap_or(left_cursor);
            let rs = right_start.unwrap_or(right_cursor);
            left_cursor = ls + left_lines.len();
            right_cursor = rs + right_lines.len();
            equal_hunk_count += 1;
            hunks.push(TwoWayMergeHunk {
                id: hunks.len(),
                kind: TwoWayMergeHunkKind::Equal,
                choice: TwoWayMergeChoice::AutoEqual,
                left_start: ls,
                right_start: rs,
                left_lines,
                right_lines,
                merged_lines,
            });
        } else {
            let hunk_id = rows[i].hunk_id;
            let mut left_start: Option<usize> = None;
            let mut right_start: Option<usize> = None;
            let mut left_lines: Vec<String> = Vec::new();
            let mut right_lines: Vec<String> = Vec::new();

            while i < rows.len()
                && !matches!(rows[i].kind, DiffRowKind::Equal | DiffRowKind::Unimportant)
                && rows[i].hunk_id == hunk_id
            {
                let row = &rows[i];
                if let Some(ln) = row.left_line_no {
                    if left_start.is_none() {
                        left_start = Some(ln);
                    }
                }
                if let Some(rn) = row.right_line_no {
                    if right_start.is_none() {
                        right_start = Some(rn);
                    }
                }
                if let Some(ref lt) = row.left_text {
                    left_lines.push(lt.clone());
                }
                if let Some(ref rt) = row.right_text {
                    right_lines.push(rt.clone());
                }
                i += 1;
            }

            let kind = match (!left_lines.is_empty(), !right_lines.is_empty()) {
                (true, true) => TwoWayMergeHunkKind::Modified,
                (true, false) => TwoWayMergeHunkKind::LeftOnly,
                (false, true) => TwoWayMergeHunkKind::RightOnly,
                (false, false) => TwoWayMergeHunkKind::Equal,
            };
            let ls = left_start.unwrap_or(left_cursor);
            let rs = right_start.unwrap_or(right_cursor);
            left_cursor = ls + left_lines.len();
            right_cursor = rs + right_lines.len();
            diff_hunk_count += 1;
            unresolved_count += 1;
            hunks.push(TwoWayMergeHunk {
                id: hunks.len(),
                kind,
                choice: TwoWayMergeChoice::Unresolved,
                left_start: ls,
                right_start: rs,
                left_lines,
                right_lines,
                merged_lines: Vec::new(),
            });
        }
    }

    let merged_text = render_two_way_merged_text(&hunks);
    TwoWayMergeResult {
        hunks,
        merged_text,
        equal_hunk_count,
        diff_hunk_count,
        unresolved_count,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_merges_non_overlapping_and_flags_conflicts() {
        let base = "line1\nline2\nline3\nline4\nline5";
        let left = "line1_left\nline2\nline3_conflict_L\nline4\nline5";
        let right = "line1\nline2\nline3_conflict_R\nline4\nline5_right";

        let res = merge_three_way(left, base, right);
        assert_eq!(res.conflict_count, 1);
        assert_eq!(res.auto_merged_count, 2);
        assert!(res.merged_text.contains("line1_left"));
        assert!(res.merged_text.contains("line5_right"));
        assert!(res.merged_text.contains("<<<<<<< LEFT"));
    }

    #[test]
    fn handles_bare_cr_line_endings() {
        let base = "a\rb\rc";
        let left = "a_l\rb\rc";
        let right = "a\rb\rc_r";
        let res = merge_three_way(left, base, right);
        assert_eq!(res.conflict_count, 0);
        assert_eq!(res.merged_text, "a_l\nb\nc_r");
    }

    #[test]
    fn merge_options_ignore_whitespace_and_case_prevent_false_conflicts() {
        let base = "let x = 1;\nlet y = 2;\n";
        let left = "  let   x  =  1;\nlet y = 20;\n";
        let right = "LET X = 1;\nlet y = 2;\n";
        let strict = merge_three_way(left, base, right);
        assert_eq!(strict.conflict_count, 1);

        let relaxed = merge_three_way_with_options(
            left,
            base,
            right,
            &MergeOptions {
                ignore_case: true,
                ignore_whitespace: true,
                ..Default::default()
            },
        );
        assert_eq!(relaxed.conflict_count, 0);
        assert!(relaxed.merged_text.contains("let y = 20;"));
    }

    #[test]
    fn two_way_merge_builds_hunks_and_applies_left_right_both_custom_choices() {
        let left = "header\nleft_only_a\nshared1\nold_val\nshared2\nfooter";
        let right = "header\nshared1\nnew_val\nshared2\nright_only_b\nfooter";

        let mut res = merge_two_way_lines(left, right, &TextDiffOptions::default());
        assert_eq!(res.equal_hunk_count, 4);
        assert_eq!(res.diff_hunk_count, 3);
        assert_eq!(res.unresolved_count, 3);
        // Equal lines are auto-included by default
        assert_eq!(res.merged_text, "header\nshared1\nshared2\nfooter");

        let kinds: Vec<TwoWayMergeHunkKind> = res.hunks.iter().map(|h| h.kind).collect();
        assert_eq!(
            kinds,
            vec![
                TwoWayMergeHunkKind::Equal,
                TwoWayMergeHunkKind::LeftOnly,
                TwoWayMergeHunkKind::Equal,
                TwoWayMergeHunkKind::Modified,
                TwoWayMergeHunkKind::Equal,
                TwoWayMergeHunkKind::RightOnly,
                TwoWayMergeHunkKind::Equal,
            ]
        );
        assert_eq!(res.hunks[1].left_lines, vec!["left_only_a"]);
        assert_eq!(res.hunks[3].left_lines, vec!["old_val"]);
        assert_eq!(res.hunks[3].right_lines, vec!["new_val"]);
        assert_eq!(res.hunks[5].right_lines, vec!["right_only_b"]);

        // Select Left, BothLeftFirst, and Custom across the 3 diff hunks
        apply_two_way_merge_choice(&mut res.hunks[1], TwoWayMergeChoice::Left, None);
        apply_two_way_merge_choice(&mut res.hunks[3], TwoWayMergeChoice::BothLeftFirst, None);
        apply_two_way_merge_choice(
            &mut res.hunks[5],
            TwoWayMergeChoice::Custom,
            Some(vec!["custom_b".into()]),
        );
        assert_eq!(
            render_two_way_merged_text(&res.hunks),
            "header\nleft_only_a\nshared1\nold_val\nnew_val\nshared2\ncustom_b\nfooter"
        );

        // Verify Right, BothRightFirst, and Neither choices
        apply_two_way_merge_choice(&mut res.hunks[1], TwoWayMergeChoice::Neither, None);
        apply_two_way_merge_choice(&mut res.hunks[3], TwoWayMergeChoice::BothRightFirst, None);
        apply_two_way_merge_choice(&mut res.hunks[5], TwoWayMergeChoice::Right, None);
        assert_eq!(
            render_two_way_merged_text(&res.hunks),
            "header\nshared1\nnew_val\nold_val\nshared2\nright_only_b\nfooter"
        );

        // Respects TextDiffOptions (e.g., ignore_columns treats timestamp-only diffs as Equal)
        let log_merge = merge_two_way_lines(
            "00:01 ok",
            "99:59 ok",
            &TextDiffOptions {
                ignore_columns: vec![(1, 5)],
                ..Default::default()
            },
        );
        assert_eq!(log_merge.diff_hunk_count, 0);
        assert_eq!(log_merge.equal_hunk_count, 1);
        assert_eq!(log_merge.merged_text, "00:01 ok");

        // Identical inputs yield 1 equal hunk and 0 unresolved diffs
        let eq = merge_two_way_lines("x\ny", "x\ny", &TextDiffOptions::default());
        assert_eq!(eq.equal_hunk_count, 1);
        assert_eq!(eq.diff_hunk_count, 0);
        assert_eq!(eq.unresolved_count, 0);
        assert_eq!(eq.merged_text, "x\ny");
    }

    #[test]
    fn three_way_merge_manual_anchors_split_and_isolate_segments_independently() {
        let base = "a\nblock1_old\nSEP\nblock2_old\nz";
        let left = "a\nextra_L\nblock1_L\nSEP_L\nblock2_old\nz";
        let right = "a\nblock1_old\nSEP_R\nextra_R\nblock2_R\nz";

        // Without anchors, adjacent Left/Right edits around modified SEP merge into one big conflict.
        let unanchored = merge_three_way(left, base, right);
        assert_eq!(unanchored.conflict_count, 1);
        assert_eq!(unanchored.auto_merged_count, 0);

        // Pinning base=3, left=4, right=3 splits before/after SEP cleanly:
        // Segment 1 auto-merges Left, Segment 2 auto-merges Right, only SEP line is a 1-line conflict!
        let anchored = merge_three_way_with_anchors(
            left,
            base,
            right,
            &MergeOptions::default(),
            &[ThreeWayAlignmentAnchor {
                base_line: Some(3),
                left_line: Some(4),
                right_line: Some(3),
            }],
        );
        assert_eq!(anchored.conflict_count, 1);
        assert_eq!(anchored.auto_merged_count, 2);
        let conflict = anchored
            .hunks
            .iter()
            .find(|h| h.kind == MergeHunkKind::Conflict)
            .expect("isolated SEP conflict");
        assert_eq!(conflict.base_start, 3);
        assert_eq!(conflict.left_start, 4);
        assert_eq!(conflict.right_start, 3);
        assert_eq!(conflict.base_lines, vec!["SEP"]);
        assert_eq!(conflict.left_lines, vec!["SEP_L"]);
        assert_eq!(conflict.right_lines, vec!["SEP_R"]);
        assert!(anchored.merged_text.contains("extra_L\nblock1_L"));
        assert!(anchored.merged_text.contains("extra_R\nblock2_R"));

        // 2-pane anchor (right_line: None) resolves Right automatically via base->right diff
        let right_same_sep = "a\nblock1_old\nSEP\nextra_R\nblock2_R\nz";
        let partial = merge_three_way_with_options(
            left,
            base,
            right_same_sep,
            &MergeOptions {
                manual_anchors: vec![ThreeWayAlignmentAnchor {
                    base_line: Some(3),
                    left_line: Some(4),
                    right_line: None,
                }],
                ..Default::default()
            },
        );
        assert_eq!(partial.conflict_count, 0);
        assert_eq!(
            partial.merged_text,
            "a\nextra_L\nblock1_L\nSEP_L\nextra_R\nblock2_R\nz"
        );

        // Out-of-bounds / crossing anchors are ignored safely without panicking
        let safe = merge_three_way_with_anchors(
            left,
            base,
            right,
            &MergeOptions::default(),
            &[
                ThreeWayAlignmentAnchor {
                    base_line: Some(0),
                    left_line: Some(1),
                    right_line: Some(1),
                },
                ThreeWayAlignmentAnchor {
                    base_line: Some(999),
                    left_line: Some(1),
                    right_line: Some(1),
                },
            ],
        );
        assert_eq!(safe.conflict_count, 1);

        // Serde backwards compatibility for MergeOptions without manualAnchors / autoResolveWordLevel
        let legacy: MergeOptions =
            serde_json::from_str(r#"{"ignoreCase":true}"#).expect("legacy MergeOptions JSON");
        assert!(legacy.ignore_case);
        assert!(legacy.manual_anchors.is_empty());
        assert!(!legacy.auto_resolve_word_level);
    }

    #[test]
    fn word_level_line_merge_combines_non_overlapping_edits_and_rejects_overlaps() {
        // Non-overlapping identifier + number edits on the same line
        assert_eq!(
            try_merge_line_word_level(
                "let timeout = 30; // default",
                "let max_timeout = 30; // default",
                "let timeout = 60; // default",
            ),
            Some("let max_timeout = 60; // default".to_string())
        );

        // Non-overlapping function signature parameter edits
        assert_eq!(
            try_merge_line_word_level(
                "fn connect(host: &str, port: u16) -> Result<()>",
                "fn connect(endpoint: &str, port: u16) -> Result<()>",
                "fn connect(host: &str, port: u32) -> Result<()>",
            ),
            Some("fn connect(endpoint: &str, port: u32) -> Result<()>".to_string())
        );

        // Non-overlapping URL query/path segments separated by punctuation
        assert_eq!(
            try_merge_line_word_level(
                r#"const url = "https://api.v1.example.com/users?limit=10";"#,
                r#"const url = "https://api.v2.example.com/users?limit=10";"#,
                r#"const url = "https://api.v1.example.com/users?limit=50";"#,
            ),
            Some(r#"const url = "https://api.v2.example.com/users?limit=50";"#.to_string())
        );

        // Identical edit on one token + independent edit on another token resolves cleanly
        assert_eq!(
            try_merge_line_word_level(
                "let a = 1; let b = 2;",
                "let a = 10; let b = 20;",
                "let a = 10; let b = 2;",
            ),
            Some("let a = 10; let b = 20;".to_string())
        );

        // Pure non-overlapping insertions at separated positions
        assert_eq!(
            try_merge_line_word_level("hello world", "hello brave world", "hello world!"),
            Some("hello brave world!".to_string())
        );

        // CJK non-overlapping character edits on the same line
        assert_eq!(
            try_merge_line_word_level("甲合同金额一百元", "乙合同金额一百元", "甲合同金额二百元"),
            Some("乙合同金额二百元".to_string())
        );

        // Overlapping edits to the SAME word/identifier must remain a conflict (`None`)
        assert_eq!(
            try_merge_line_word_level(
                "let timeout = 30;",
                "let timeout = 60;",
                "let timeout = 90;",
            ),
            None
        );

        // Overlapping edits inside the same identifier (`v1` -> `x1` vs `v2`) must remain `None`
        assert_eq!(
            try_merge_line_word_level("const v1 = 1;", "const x1 = 1;", "const v2 = 1;"),
            None
        );

        // Conflicting insertions at the exact same position must remain `None`
        assert_eq!(
            try_merge_line_word_level("a b", "a X b", "a Y b"),
            None
        );

        // Directly touching edit + deletion without anchor token must remain `None`
        assert_eq!(
            try_merge_line_word_level("foo bar", "baz bar", "foobar"),
            None
        );
    }

    #[test]
    fn three_way_merge_auto_resolve_word_level_single_and_multiline_hunks() {
        let base = "header\nfn serve(host: &str, port: u16) {\n    log(\"ok\");\n}\nfooter";
        let left = "header\nfn serve(bind_addr: &str, port: u16) {\n    log(\"ok\");\n}\nfooter";
        let right = "header\nfn serve(host: &str, port: u32) {\n    log(\"ok\");\n}\nfooter";

        // Disabled by default -> classic line-level conflict
        let classic = merge_three_way(left, base, right);
        assert_eq!(classic.conflict_count, 1);
        assert_eq!(classic.auto_merged_count, 0);
        assert!(classic.hunks.iter().all(|h| !h.word_auto_merged));

        // Enabled -> resolves intra-line non-overlapping edits cleanly!
        let opts = MergeOptions {
            auto_resolve_word_level: true,
            ..Default::default()
        };
        let resolved = merge_three_way_with_options(left, base, right, &opts);
        assert_eq!(resolved.conflict_count, 0);
        assert_eq!(resolved.auto_merged_count, 1);
        assert_eq!(
            resolved.merged_text,
            "header\nfn serve(bind_addr: &str, port: u32) {\n    log(\"ok\");\n}\nfooter"
        );
        let merged_hunk = resolved
            .hunks
            .iter()
            .find(|h| h.word_auto_merged)
            .expect("expected word_auto_merged hunk");
        assert_eq!(merged_hunk.kind, MergeHunkKind::BothSame);
        assert_eq!(merged_hunk.resolution, MergeResolution::AutoMerged);
        assert!(merged_hunk.word_auto_merged);

        // Multi-line conflict hunk where every aligned line has non-overlapping word edits
        let ml_base = "start\nalpha = 1, beta = 2\ngamma = 3, delta = 4\nend";
        let ml_left = "start\nalpha = 10, beta = 2\ngamma = 30, delta = 4\nend";
        let ml_right = "start\nalpha = 1, beta = 20\ngamma = 3, delta = 40\nend";
        let ml_classic = merge_three_way(ml_left, ml_base, ml_right);
        assert_eq!(ml_classic.conflict_count, 1);

        let ml_resolved = merge_three_way_with_options(ml_left, ml_base, ml_right, &opts);
        assert_eq!(ml_resolved.conflict_count, 0);
        assert_eq!(ml_resolved.auto_merged_count, 1);
        assert_eq!(
            ml_resolved.merged_text,
            "start\nalpha = 10, beta = 20\ngamma = 30, delta = 40\nend"
        );
        assert!(ml_resolved.hunks.iter().any(|h| h.word_auto_merged));

        // Multi-line conflict where one line has an overlapping word conflict stays Conflict
        let ml_overlap_right = "start\nalpha = 99, beta = 20\ngamma = 3, delta = 40\nend";
        let ml_conflict = merge_three_way_with_options(ml_left, ml_base, ml_overlap_right, &opts);
        assert_eq!(ml_conflict.conflict_count, 1);
        assert_eq!(ml_conflict.auto_merged_count, 0);
        assert!(ml_conflict.hunks.iter().all(|h| !h.word_auto_merged));

        // Unequal line count conflict hunk stays Conflict
        let unequal_right = "start\nalpha = 1, beta = 20\nextra_line\ngamma = 3, delta = 40\nend";
        let unequal = merge_three_way_with_options(ml_left, ml_base, unequal_right, &opts);
        assert_eq!(unequal.conflict_count, 1);
        assert!(unequal.hunks.iter().all(|h| !h.word_auto_merged));

        // Anchored 3-way merge also applies auto_resolve_word_level on the pinned line
        let anc_base = "a\nkey = 1, val = 2\nz";
        let anc_left = "a\nkey = 10, val = 2\nz";
        let anc_right = "a\nkey = 1, val = 20\nz";
        let anchored = merge_three_way_with_anchors(
            anc_left,
            anc_base,
            anc_right,
            &opts,
            &[ThreeWayAlignmentAnchor {
                base_line: Some(2),
                left_line: Some(2),
                right_line: Some(2),
            }],
        );
        assert_eq!(anchored.conflict_count, 0);
        assert_eq!(anchored.auto_merged_count, 1);
        assert_eq!(anchored.merged_text, "a\nkey = 10, val = 20\nz");
        assert!(anchored.hunks.iter().any(|h| h.word_auto_merged));

        // Serde compatibility for legacy MergeHunk JSON missing `wordAutoMerged` / `regexAutoResolved`
        let legacy_hunk: MergeHunk = serde_json::from_str(
            r#"{"id":0,"kind":"equal","resolution":"autoMerged","baseStart":1,"leftStart":1,"rightStart":1,"baseLines":["a"],"leftLines":["a"],"rightLines":["a"],"mergedLines":["a"]}"#,
        )
        .expect("legacy MergeHunk JSON");
        assert!(!legacy_hunk.word_auto_merged);
        assert!(!legacy_hunk.regex_auto_resolved);
    }

    #[test]
    fn three_way_merge_regex_auto_resolve_supports_left_right_base_and_ignores_invalid_rules() {
        let base = concat!(
            "// Generated-At: 2026-01-01\n",
            "const keep = 1;\n",
            "version = \"1.0.0\"\n",
            "const mid = 2;\n",
            "LOCK_HASH = \"base_hash\"\n",
            "const tail = 3;\n",
            "manual_conflict = 0"
        );
        let left = concat!(
            "// Generated-At: 2026-04-10\n",
            "const keep = 1;\n",
            "version = \"1.2.0-left\"\n",
            "const mid = 2;\n",
            "LOCK_HASH = \"left_hash\"\n",
            "const tail = 3;\n",
            "manual_conflict = 111"
        );
        let right = concat!(
            "// Generated-At: 2026-04-12\n",
            "const keep = 1;\n",
            "version = \"1.1.0-right\"\n",
            "const mid = 2;\n",
            "LOCK_HASH = \"right_hash\"\n",
            "const tail = 3;\n",
            "manual_conflict = 222"
        );

        // Baseline without rules has 4 unresolved conflicts
        let baseline = merge_three_way(left, base, right);
        assert_eq!(baseline.conflict_count, 4);
        assert_eq!(baseline.auto_merged_count, 0);

        // Configure regex rules including an invalid regex, an unknown prefer, and valid left/right/base rules
        let opts = MergeOptions {
            regex_auto_resolve_rules: vec![
                MergeRegexRule {
                    pattern: "[unclosed(".into(),
                    prefer: "left".into(),
                    case_insensitive: false,
                },
                MergeRegexRule {
                    pattern: "Generated-At".into(),
                    prefer: "invalid_side".into(),
                    case_insensitive: false,
                },
                MergeRegexRule {
                    pattern: "generated-at:\\s*\\d{4}".into(),
                    prefer: "right".into(),
                    case_insensitive: true,
                },
                MergeRegexRule {
                    pattern: "^version\\s*=".into(),
                    prefer: "left".into(),
                    case_insensitive: false,
                },
                MergeRegexRule {
                    pattern: "LOCK_HASH".into(),
                    prefer: "base".into(),
                    case_insensitive: false,
                },
            ],
            ..Default::default()
        };

        let resolved = merge_three_way_with_options(left, base, right, &opts);
        assert_eq!(resolved.conflict_count, 1);
        assert_eq!(resolved.auto_merged_count, 3);
        assert!(resolved.merged_text.contains("// Generated-At: 2026-04-12"));
        assert!(resolved.merged_text.contains("version = \"1.2.0-left\""));
        assert!(resolved.merged_text.contains("LOCK_HASH = \"base_hash\""));
        assert!(resolved.merged_text.contains("<<<<<<< LEFT"));

        let regex_hunks: Vec<&MergeHunk> = resolved
            .hunks
            .iter()
            .filter(|h| h.regex_auto_resolved)
            .collect();
        assert_eq!(regex_hunks.len(), 3);
        assert_eq!(regex_hunks[0].resolution, MergeResolution::TakeRight);
        assert_eq!(regex_hunks[1].resolution, MergeResolution::TakeLeft);
        assert_eq!(regex_hunks[2].resolution, MergeResolution::TakeBase);

        let unresolved: Vec<&MergeHunk> = resolved
            .hunks
            .iter()
            .filter(|h| h.kind == MergeHunkKind::Conflict && h.resolution == MergeResolution::Unresolved)
            .collect();
        assert_eq!(unresolved.len(), 1);
        assert!(!unresolved[0].regex_auto_resolved);

        // First matching rule wins when multiple rules match the same conflict
        let priority_opts = MergeOptions {
            regex_auto_resolve_rules: vec![
                MergeRegexRule {
                    pattern: "manual_conflict".into(),
                    prefer: "right".into(),
                    case_insensitive: false,
                },
                MergeRegexRule {
                    pattern: "manual_conflict".into(),
                    prefer: "left".into(),
                    case_insensitive: false,
                },
            ],
            ..Default::default()
        };
        let prio = merge_three_way_with_options(
            "manual_conflict = 1",
            "manual_conflict = 0",
            "manual_conflict = 2",
            &priority_opts,
        );
        assert_eq!(prio.conflict_count, 0);
        assert_eq!(prio.auto_merged_count, 1);
        assert_eq!(prio.merged_text, "manual_conflict = 2");
        assert!(prio.hunks[0].regex_auto_resolved);
        assert_eq!(prio.hunks[0].resolution, MergeResolution::TakeRight);

        // Case-sensitive rule does not match wrong case
        let cs_opts = MergeOptions {
            regex_auto_resolve_rules: vec![MergeRegexRule {
                pattern: "lock_hash".into(),
                prefer: "left".into(),
                case_insensitive: false,
            }],
            ..Default::default()
        };
        let cs_res = merge_three_way_with_options(
            "LOCK_HASH = 1",
            "LOCK_HASH = 0",
            "LOCK_HASH = 2",
            &cs_opts,
        );
        assert_eq!(cs_res.conflict_count, 1);
        assert!(!cs_res.hunks[0].regex_auto_resolved);

        // Max 32 rules bound: rule at index 32 (33rd rule) is ignored safely
        let mut many_rules: Vec<MergeRegexRule> = (0..32)
            .map(|i| MergeRegexRule {
                pattern: format!("NEVER_MATCHES_{i}"),
                prefer: "left".into(),
                case_insensitive: false,
            })
            .collect();
        many_rules.push(MergeRegexRule {
            pattern: "LOCK_HASH".into(),
            prefer: "left".into(),
            case_insensitive: false,
        });
        let capped = merge_three_way_with_options(
            "LOCK_HASH = 1",
            "LOCK_HASH = 0",
            "LOCK_HASH = 2",
            &MergeOptions {
                regex_auto_resolve_rules: many_rules,
                ..Default::default()
            },
        );
        assert_eq!(capped.conflict_count, 1);

        // Word-level merge resolves first; regex rule handles remaining conflicting hunk
        let combined = merge_three_way_with_options(
            "fn f(a: i32, b: i32)\nconst sep = 0;\nTAG = \"left\"",
            "fn f(x: i32, b: i32)\nconst sep = 0;\nTAG = \"base\"",
            "fn f(x: i32, y: i32)\nconst sep = 0;\nTAG = \"right\"",
            &MergeOptions {
                auto_resolve_word_level: true,
                regex_auto_resolve_rules: vec![MergeRegexRule {
                    pattern: "^TAG\\s*=".into(),
                    prefer: "left".into(),
                    case_insensitive: false,
                }],
                ..Default::default()
            },
        );
        assert_eq!(combined.conflict_count, 0);
        assert_eq!(combined.auto_merged_count, 2);
        assert_eq!(
            combined.merged_text,
            "fn f(a: i32, y: i32)\nconst sep = 0;\nTAG = \"left\""
        );
        assert!(combined.hunks.iter().any(|h| h.word_auto_merged));
        assert!(combined.hunks.iter().any(|h| h.regex_auto_resolved));
    }
}
