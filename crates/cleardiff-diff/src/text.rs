use std::borrow::Cow;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use similar::{Algorithm, ChangeTag, TextDiff};

const MAX_USER_REGEXES: usize = 32;
const MAX_USER_REGEX_LEN: usize = 1_024;
const USER_REGEX_SIZE_LIMIT: usize = 256 * 1024;

/// Wall-clock deadline for line-level diffing so pathological inputs never hang the UI.
const LINE_DIFF_TIMEOUT: Duration = Duration::from_secs(3);
/// Wall-clock deadline for a single intra-line character/word diff.
const SINGLE_INLINE_TIMEOUT: Duration = Duration::from_millis(15);
/// Aggregate caps on intra-line diffing inside a single `diff_texts` call.
const MAX_INLINE_DIFF_LINES: usize = 4_000;
const MAX_INLINE_TOTAL_BYTES: usize = 1_000_000;
const MAX_INLINE_HUNK_PAIR_LEN: usize = 2_000;
const INLINE_BUDGET_TIMEOUT: Duration = Duration::from_millis(800);
/// Caps for moved-block detection to keep O(N) latency on huge/repetitive files.
const MOVED_MAX_BUCKET: usize = 32;
const MOVED_TIMEOUT: Duration = Duration::from_millis(600);
/// Caps for Git-style Histogram diff anchor selection before falling back to Myers.
const HISTOGRAM_MAX_CHAIN: usize = 64;
const HISTOGRAM_MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum WhitespaceRule {
    #[default]
    Exact,
    IgnoreLeading,
    IgnoreTrailing,
    IgnoreChanges,
    IgnoreAll,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum DiffAlgorithmKind {
    #[default]
    Myers,
    Patience,
    Histogram,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplacementRule {
    pub left_pattern: String,
    pub right_pattern: String,
    #[serde(default)]
    pub is_regex: bool,
    #[serde(default)]
    pub case_sensitive: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextDiffOptions {
    #[serde(default)]
    pub ignore_case: bool,
    #[serde(default)]
    pub whitespace: WhitespaceRule,
    #[serde(default)]
    pub ignore_blank_lines: bool,
    #[serde(default = "default_true")]
    pub ignore_line_endings: bool,
    #[serde(default)]
    pub ignore_comments: bool,
    #[serde(default)]
    pub unimportant_regexes: Vec<String>,
    #[serde(default)]
    pub replacements: Vec<ReplacementRule>,
    #[serde(default)]
    pub algorithm: DiffAlgorithmKind,
    #[serde(default = "default_true")]
    pub compute_inline: bool,
    #[serde(default)]
    pub word_level_inline: bool,
    #[serde(default)]
    pub ignore_numbers: bool,
    #[serde(default)]
    pub detect_moved: bool,
    #[serde(default = "default_moved_min_lines")]
    pub moved_min_lines: usize,
}

fn default_true() -> bool {
    true
}

fn default_moved_min_lines() -> usize {
    3
}

impl Default for TextDiffOptions {
    fn default() -> Self {
        Self {
            ignore_case: false,
            whitespace: WhitespaceRule::Exact,
            ignore_blank_lines: false,
            ignore_line_endings: true,
            ignore_comments: false,
            unimportant_regexes: Vec::new(),
            replacements: Vec::new(),
            algorithm: DiffAlgorithmKind::Myers,
            compute_inline: true,
            word_level_inline: false,
            ignore_numbers: false,
            detect_moved: false,
            moved_min_lines: default_moved_min_lines(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiffRowKind {
    Equal,
    Unimportant,
    Changed,
    LeftOnly,
    RightOnly,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InlineSpan {
    pub text: String,
    pub changed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlignedDiffRow {
    pub row_index: usize,
    pub kind: DiffRowKind,
    pub hunk_id: Option<usize>,
    pub left_line_no: Option<usize>,
    pub right_line_no: Option<usize>,
    pub left_text: Option<String>,
    pub right_text: Option<String>,
    pub left_spans: Option<Vec<InlineSpan>>,
    pub right_spans: Option<Vec<InlineSpan>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_moved_id: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right_moved_id: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffHunkSummary {
    pub id: usize,
    pub start_row: usize,
    pub end_row: usize,
    pub left_start_line: usize,
    pub left_line_count: usize,
    pub right_start_line: usize,
    pub right_line_count: usize,
    pub kind: DiffRowKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved_id: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MovedBlock {
    pub id: usize,
    pub left_start_line: usize,
    pub right_start_line: usize,
    pub line_count: usize,
    pub left_start_row: usize,
    pub left_end_row: usize,
    pub right_start_row: usize,
    pub right_end_row: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextDiffStats {
    pub total_rows: usize,
    pub same_lines: usize,
    pub unimportant_lines: usize,
    pub changed_lines: usize,
    pub left_only_lines: usize,
    pub right_only_lines: usize,
    pub total_hunks: usize,
    #[serde(default)]
    pub moved_lines: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextDiffResult {
    pub rows: Vec<AlignedDiffRow>,
    pub hunks: Vec<DiffHunkSummary>,
    pub stats: TextDiffStats,
    #[serde(default)]
    pub moved_blocks: Vec<MovedBlock>,
    #[serde(default)]
    pub approximate: bool,
}

fn split_lines_preserving_empty(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    text.split('\n').collect()
}

fn has_closing_quote(bytes: &[u8], start: usize, quote: u8) -> bool {
    let mut j = start;
    while j < bytes.len() {
        let b = bytes[j];
        if b == b'\\' && j + 1 < bytes.len() {
            j += 2;
            continue;
        }
        if b == quote {
            return true;
        }
        j += 1;
    }
    false
}

fn strip_simple_comments_stateful(line: &str, in_block_comment: &mut bool) -> String {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;

    if *in_block_comment {
        if let Some(rel_end) = line.find("*/") {
            i = rel_end + 2;
            *in_block_comment = false;
        } else {
            return String::new();
        }
    }

    let trimmed = line[i..].trim_start();
    if trimmed.starts_with("//") || trimmed.starts_with('#') || trimmed.starts_with("--") {
        return String::new();
    }

    let mut chunk_start = i;
    let mut quote: Option<u8> = None;
    let mut stripped_any = i > 0;
    let mut no_more_dquote = false;
    let mut no_more_squote = false;

    while i < len {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && i + 1 < len {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }

        match b {
            b'"' => {
                if !no_more_dquote {
                    if has_closing_quote(bytes, i + 1, b'"') {
                        quote = Some(b'"');
                    } else {
                        no_more_dquote = true;
                    }
                }
                i += 1;
            }
            b'\'' => {
                // Only enter single-quoted literal if closed on the same line (avoids Rust lifetimes like `'a`).
                if !no_more_squote {
                    if has_closing_quote(bytes, i + 1, b'\'') {
                        quote = Some(b'\'');
                    } else {
                        no_more_squote = true;
                    }
                }
                i += 1;
            }
            b'/' if i + 1 < len && bytes[i + 1] == b'/' => {
                out.push_str(&line[chunk_start..i]);
                stripped_any = true;
                chunk_start = len;
                break;
            }
            b'/' if i + 1 < len && bytes[i + 1] == b'*' => {
                out.push_str(&line[chunk_start..i]);
                stripped_any = true;
                if let Some(rel_end) = line[i + 2..].find("*/") {
                    i = i + 2 + rel_end + 2;
                    chunk_start = i;
                } else {
                    *in_block_comment = true;
                    chunk_start = len;
                    break;
                }
            }
            b'#' if i == 0 || bytes[i - 1].is_ascii_whitespace() => {
                out.push_str(&line[chunk_start..i]);
                stripped_any = true;
                chunk_start = len;
                break;
            }
            b'-' if i + 1 < len
                && bytes[i + 1] == b'-'
                && (i == 0 || bytes[i - 1].is_ascii_whitespace())
                && (i + 2 == len || bytes[i + 2].is_ascii_whitespace()) =>
            {
                out.push_str(&line[chunk_start..i]);
                stripped_any = true;
                chunk_start = len;
                break;
            }
            _ => {
                i += 1;
            }
        }
    }

    if chunk_start < len {
        out.push_str(&line[chunk_start..]);
    }
    if stripped_any {
        out.trim_end().to_string()
    } else {
        out
    }
}

fn normalize_numbers(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut in_digits = false;
    for ch in line.chars() {
        if ch.is_ascii_digit() {
            if !in_digits {
                out.push('#');
                in_digits = true;
            }
        } else {
            out.push(ch);
            in_digits = false;
        }
    }
    out
}

fn normalize_line_for_compare<'a>(
    line: &'a str,
    opts: &TextDiffOptions,
    regexes: &[Regex],
    in_block_comment: &mut bool,
) -> Cow<'a, str> {
    let base: &'a str = if opts.ignore_line_endings {
        line.trim_end_matches('\r')
    } else {
        line
    };

    // Zero-allocation fast path when no text normalization rules are active (the default).
    if !opts.ignore_comments
        && !opts.ignore_numbers
        && regexes.is_empty()
        && !opts.ignore_blank_lines
        && opts.whitespace == WhitespaceRule::Exact
        && !opts.ignore_case
    {
        return Cow::Borrowed(base);
    }

    let mut s = base.to_string();

    if opts.ignore_comments {
        s = strip_simple_comments_stateful(&s, in_block_comment);
    }

    if opts.ignore_numbers {
        s = normalize_numbers(&s);
    }

    for re in regexes {
        s = re.replace_all(&s, "").into_owned();
    }

    if opts.ignore_blank_lines && s.trim().is_empty() {
        return Cow::Borrowed("");
    }

    s = match opts.whitespace {
        WhitespaceRule::Exact => s,
        WhitespaceRule::IgnoreLeading => s.trim_start().to_string(),
        WhitespaceRule::IgnoreTrailing => s.trim_end().to_string(),
        WhitespaceRule::IgnoreChanges => {
            let mut collapsed = String::with_capacity(s.len());
            let mut in_ws = false;
            for ch in s.chars() {
                if ch.is_whitespace() {
                    if !in_ws {
                        collapsed.push(' ');
                        in_ws = true;
                    }
                } else {
                    collapsed.push(ch);
                    in_ws = false;
                }
            }
            collapsed.trim().to_string()
        }
        WhitespaceRule::IgnoreAll => s.chars().filter(|c| !c.is_whitespace()).collect(),
    };

    if opts.ignore_case {
        s = s.to_lowercase();
    }

    Cow::Owned(s)
}

/// Computes intra-line character-level highlight spans for a modified pair of lines.
pub fn compute_inline_spans(left: &str, right: &str) -> (Vec<InlineSpan>, Vec<InlineSpan>) {
    compute_inline_spans_impl(left, right, false)
}

/// Computes intra-line word-level highlight spans for a modified pair of lines.
pub fn compute_word_inline_spans(left: &str, right: &str) -> (Vec<InlineSpan>, Vec<InlineSpan>) {
    compute_inline_spans_impl(left, right, true)
}

fn compute_inline_spans_impl(
    left: &str,
    right: &str,
    word_level: bool,
) -> (Vec<InlineSpan>, Vec<InlineSpan>) {
    // Avoid pathological CPU time on giant minified single lines (> 4096 bytes)
    if left.len() > 4096 || right.len() > 4096 {
        return (
            vec![InlineSpan {
                text: left.to_string(),
                changed: true,
            }],
            vec![InlineSpan {
                text: right.to_string(),
                changed: true,
            }],
        );
    }

    let mut cfg = TextDiff::configure();
    cfg.timeout(SINGLE_INLINE_TIMEOUT);
    let diff = if word_level {
        cfg.diff_unicode_words(left, right)
    } else {
        cfg.diff_chars(left, right)
    };
    let mut left_spans: Vec<InlineSpan> = Vec::new();
    let mut right_spans: Vec<InlineSpan> = Vec::new();

    for change in diff.iter_all_changes() {
        let val = change.value();
        match change.tag() {
            ChangeTag::Equal => {
                push_span(&mut left_spans, val, false);
                push_span(&mut right_spans, val, false);
            }
            ChangeTag::Delete => {
                push_span(&mut left_spans, val, true);
            }
            ChangeTag::Insert => {
                push_span(&mut right_spans, val, true);
            }
        }
    }

    (left_spans, right_spans)
}

fn push_span(spans: &mut Vec<InlineSpan>, text: &str, changed: bool) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = spans.last_mut() {
        if last.changed == changed {
            last.text.push_str(text);
            return;
        }
    }
    spans.push(InlineSpan {
        text: text.to_string(),
        changed,
    });
}

fn clean_cr(line: &str) -> String {
    line.trim_end_matches('\r').to_string()
}

struct CandidateLine<'a> {
    row_index: usize,
    line_no: usize,
    key: &'a str,
    line_hash: u64,
}

fn hash_line_fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in s.as_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn hash_window(seg: &[CandidateLine<'_>], start: usize, len: usize) -> u64 {
    // Combine pre-computed per-line hashes (avoids re-scanning line bytes min_len times)
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for item in &seg[start..start + len] {
        h ^= item.line_hash;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn collect_side_segments<'a>(
    rows: &[AlignedDiffRow],
    keys: &'a [&'a str],
    is_left: bool,
) -> Vec<Vec<CandidateLine<'a>>> {
    let mut segments: Vec<Vec<CandidateLine<'a>>> = Vec::new();
    let mut current: Vec<CandidateLine<'a>> = Vec::new();

    for row in rows {
        let eligible = matches!(
            row.kind,
            DiffRowKind::Changed | DiffRowKind::LeftOnly | DiffRowKind::RightOnly
        );
        let line_no_opt = if is_left {
            row.left_line_no
        } else {
            row.right_line_no
        };
        if eligible {
            if let Some(line_no) = line_no_opt {
                if let Some(&key) = keys.get(line_no.saturating_sub(1)) {
                    current.push(CandidateLine {
                        row_index: row.row_index,
                        line_no,
                        key,
                        line_hash: hash_line_fnv(key),
                    });
                    continue;
                }
            }
        }
        if !current.is_empty() {
            segments.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        segments.push(current);
    }
    segments
}

struct RawMovedMatch {
    ls: usize,
    lo: usize,
    rs: usize,
    ro: usize,
    len: usize,
    left_start_row: usize,
    right_start_row: usize,
}

fn detect_moved_blocks(
    rows: &mut [AlignedDiffRow],
    hunks: &mut [DiffHunkSummary],
    left_keys: &[&str],
    right_keys: &[&str],
    min_lines: usize,
) -> Vec<MovedBlock> {
    let min_len = min_lines.max(1);
    let left_segs = collect_side_segments(rows, left_keys, true);
    let right_segs = collect_side_segments(rows, right_keys, false);

    if left_segs.is_empty() || right_segs.is_empty() {
        return Vec::new();
    }

    let deadline = Instant::now() + MOVED_TIMEOUT;
    // Hash a bounded prefix seed (<=32 lines) so large `moved_min_lines` stays O(N) during indexing,
    // and check `deadline` periodically inside the right-side indexing loop too.
    let seed_len = min_len.min(32);

    let mut right_index: HashMap<u64, Option<Vec<(usize, usize)>>> = HashMap::new();
    for (rs, rseg) in right_segs.iter().enumerate() {
        if rseg.len() < min_len {
            continue;
        }
        if Instant::now() > deadline {
            break;
        }
        for ro in 0..=rseg.len() - min_len {
            if (ro & 1023) == 0 && Instant::now() > deadline {
                break;
            }
            let h = hash_window(rseg, ro, seed_len);
            let entry = right_index.entry(h).or_insert_with(|| Some(Vec::new()));
            if let Some(bucket) = entry {
                if bucket.len() >= MOVED_MAX_BUCKET {
                    *entry = None;
                } else {
                    bucket.push((rs, ro));
                }
            }
        }
    }

    let mut raw_matches: Vec<RawMovedMatch> = Vec::new();
    for (ls, lseg) in left_segs.iter().enumerate() {
        if lseg.len() < min_len {
            continue;
        }
        if Instant::now() > deadline {
            break;
        }
        for lo in 0..=lseg.len() - min_len {
            if (lo & 1023) == 0 && Instant::now() > deadline {
                break;
            }
            let h = hash_window(lseg, lo, seed_len);
            let Some(Some(bucket)) = right_index.get(&h) else {
                continue;
            };
            for &(rs, ro) in bucket {
                let rseg = &right_segs[rs];
                // Only start a maximal diagonal match once (skip continuations of an earlier match).
                if lo > 0 && ro > 0 && lseg[lo - 1].key == rseg[ro - 1].key {
                    continue;
                }
                // Verify initial `min_len` window equality.
                let mut ok = true;
                for k in 0..min_len {
                    if lseg[lo + k].key != rseg[ro + k].key {
                        ok = false;
                        break;
                    }
                }
                if !ok {
                    continue;
                }
                // Extend greedily as far as lines stay equal.
                let mut len = min_len;
                while lo + len < lseg.len()
                    && ro + len < rseg.len()
                    && lseg[lo + len].key == rseg[ro + len].key
                {
                    len += 1;
                }
                // Require at least one non-empty normalized line so blank-line runs aren't marked moved.
                let has_content = (0..len).any(|k| !lseg[lo + k].key.trim().is_empty());
                if !has_content {
                    continue;
                }
                let left_start_row = lseg[lo].row_index;
                let right_start_row = rseg[ro].row_index;
                if left_start_row == right_start_row {
                    continue;
                }
                raw_matches.push(RawMovedMatch {
                    ls,
                    lo,
                    rs,
                    ro,
                    len,
                    left_start_row,
                    right_start_row,
                });
            }
        }
    }

    if raw_matches.is_empty() {
        return Vec::new();
    }

    // Longest blocks first; deterministic tie-break on row coordinates.
    raw_matches.sort_by(|a, b| {
        b.len
            .cmp(&a.len)
            .then_with(|| a.left_start_row.cmp(&b.left_start_row))
            .then_with(|| a.right_start_row.cmp(&b.right_start_row))
    });

    let mut left_used: Vec<Vec<bool>> = left_segs.iter().map(|s| vec![false; s.len()]).collect();
    let mut right_used: Vec<Vec<bool>> = right_segs.iter().map(|s| vec![false; s.len()]).collect();

    struct AcceptedBlock {
        ls: usize,
        lo: usize,
        rs: usize,
        ro: usize,
        len: usize,
        block: MovedBlock,
    }

    let mut accepted: Vec<AcceptedBlock> = Vec::new();

    for m in raw_matches {
        // Claim any maximal unclaimed sub-run of length >= min_len within this match.
        let mut k = 0usize;
        while k < m.len {
            if left_used[m.ls][m.lo + k] || right_used[m.rs][m.ro + k] {
                k += 1;
                continue;
            }
            let sub_start = k;
            while k < m.len && !left_used[m.ls][m.lo + k] && !right_used[m.rs][m.ro + k] {
                k += 1;
            }
            let sub_len = k - sub_start;
            if sub_len < min_len {
                continue;
            }
            let l_off = m.lo + sub_start;
            let r_off = m.ro + sub_start;
            let lseg = &left_segs[m.ls];
            let rseg = &right_segs[m.rs];
            let has_content = (0..sub_len).any(|d| !lseg[l_off + d].key.trim().is_empty());
            if !has_content {
                continue;
            }
            for d in 0..sub_len {
                left_used[m.ls][l_off + d] = true;
                right_used[m.rs][r_off + d] = true;
            }
            accepted.push(AcceptedBlock {
                ls: m.ls,
                lo: l_off,
                rs: m.rs,
                ro: r_off,
                len: sub_len,
                block: MovedBlock {
                    id: 0,
                    left_start_line: lseg[l_off].line_no,
                    right_start_line: rseg[r_off].line_no,
                    line_count: sub_len,
                    left_start_row: lseg[l_off].row_index,
                    left_end_row: lseg[l_off + sub_len - 1].row_index,
                    right_start_row: rseg[r_off].row_index,
                    right_end_row: rseg[r_off + sub_len - 1].row_index,
                },
            });
        }
    }

    accepted.sort_by_key(|a| (a.block.left_start_row, a.block.right_start_row));

    let mut blocks: Vec<MovedBlock> = Vec::with_capacity(accepted.len());
    for (id, mut item) in accepted.into_iter().enumerate() {
        item.block.id = id;
        let lseg = &left_segs[item.ls];
        let rseg = &right_segs[item.rs];
        for d in 0..item.len {
            let l_row = lseg[item.lo + d].row_index;
            let r_row = rseg[item.ro + d].row_index;
            rows[l_row].left_moved_id = Some(id);
            rows[r_row].right_moved_id = Some(id);
        }
        blocks.push(item.block);
    }

    // Annotate pure LeftOnly / RightOnly hunks whose rows all belong to a single moved block.
    for hunk in hunks.iter_mut() {
        if hunk.start_row > hunk.end_row || hunk.end_row >= rows.len() {
            continue;
        }
        let slice = &rows[hunk.start_row..=hunk.end_row];
        match hunk.kind {
            DiffRowKind::LeftOnly => {
                if let Some(first_id) = slice.first().and_then(|r| r.left_moved_id) {
                    if slice.iter().all(|r| r.left_moved_id == Some(first_id)) {
                        hunk.moved_id = Some(first_id);
                    }
                }
            }
            DiffRowKind::RightOnly => {
                if let Some(first_id) = slice.first().and_then(|r| r.right_moved_id) {
                    if slice.iter().all(|r| r.right_moved_id == Some(first_id)) {
                        hunk.moved_id = Some(first_id);
                    }
                }
            }
            _ => {}
        }
    }

    blocks
}

struct CompiledReplacement {
    regex: Regex,
    replacement: String,
    is_regex: bool,
}

impl CompiledReplacement {
    fn apply<'a>(&self, input: &'a str) -> Cow<'a, str> {
        if self.is_regex {
            self.regex.replace_all(input, self.replacement.as_str())
        } else {
            self.regex
                .replace_all(input, regex::NoExpand(self.replacement.as_str()))
        }
    }
}

fn compile_replacement_rules(rules: &[ReplacementRule]) -> Vec<CompiledReplacement> {
    rules
        .iter()
        .filter(|r| {
            !r.left_pattern.is_empty()
                && r.left_pattern.len() <= MAX_USER_REGEX_LEN
                && r.right_pattern.len() <= MAX_USER_REGEX_LEN
        })
        .take(MAX_USER_REGEXES)
        .filter_map(|r| {
            let pat = if r.is_regex {
                Cow::Borrowed(r.left_pattern.as_str())
            } else {
                Cow::Owned(regex::escape(&r.left_pattern))
            };
            let regex = RegexBuilder::new(&pat)
                .case_insensitive(!r.case_sensitive)
                .size_limit(USER_REGEX_SIZE_LIMIT)
                .dfa_size_limit(USER_REGEX_SIZE_LIMIT)
                .nest_limit(64)
                .build()
                .ok()?;
            Some(CompiledReplacement {
                regex,
                replacement: r.right_pattern.clone(),
                is_regex: r.is_regex,
            })
        })
        .collect()
}

fn apply_replacements(line: &str, rules: &[CompiledReplacement]) -> String {
    let mut current = line.to_string();
    for rule in rules {
        if let Cow::Owned(next) = rule.apply(&current) {
            current = next;
        }
    }
    current
}

#[derive(Default)]
struct HistogramBucket {
    positions: Vec<usize>,
    saturated: bool,
}

struct HistogramCtx<'a> {
    old: &'a [&'a str],
    new: &'a [&'a str],
    deadline: Instant,
    ops: Vec<similar::DiffOp>,
    approximate: bool,
}

impl<'a> HistogramCtx<'a> {
    fn myers_fallback(&mut self, old_start: usize, old_end: usize, new_start: usize, new_end: usize) {
        let remaining = self
            .deadline
            .saturating_duration_since(Instant::now())
            .max(Duration::from_millis(20));
        let started = Instant::now();
        let sub = TextDiff::configure()
            .algorithm(Algorithm::Myers)
            .timeout(remaining)
            .diff_slices(&self.old[old_start..old_end], &self.new[new_start..new_end]);
        if started.elapsed() >= remaining {
            self.approximate = true;
        }
        for op in sub.ops() {
            let shifted = match *op {
                similar::DiffOp::Equal {
                    old_index,
                    new_index,
                    len,
                } => similar::DiffOp::Equal {
                    old_index: old_start + old_index,
                    new_index: new_start + new_index,
                    len,
                },
                similar::DiffOp::Delete {
                    old_index,
                    old_len,
                    new_index,
                } => similar::DiffOp::Delete {
                    old_index: old_start + old_index,
                    old_len,
                    new_index: new_start + new_index,
                },
                similar::DiffOp::Insert {
                    old_index,
                    new_index,
                    new_len,
                } => similar::DiffOp::Insert {
                    old_index: old_start + old_index,
                    new_index: new_start + new_index,
                    new_len,
                },
                similar::DiffOp::Replace {
                    old_index,
                    old_len,
                    new_index,
                    new_len,
                } => similar::DiffOp::Replace {
                    old_index: old_start + old_index,
                    old_len,
                    new_index: new_start + new_index,
                    new_len,
                },
            };
            self.ops.push(shifted);
        }
    }

    fn diff_range(
        &mut self,
        mut old_start: usize,
        mut old_end: usize,
        mut new_start: usize,
        mut new_end: usize,
        depth: usize,
    ) {
        let orig_old_start = old_start;
        let orig_new_start = new_start;
        while old_start < old_end
            && new_start < new_end
            && self.old[old_start] == self.new[new_start]
        {
            old_start += 1;
            new_start += 1;
        }
        let prefix_len = old_start - orig_old_start;
        if prefix_len > 0 {
            self.ops.push(similar::DiffOp::Equal {
                old_index: orig_old_start,
                new_index: orig_new_start,
                len: prefix_len,
            });
        }

        let mut suffix_len = 0usize;
        while old_end > old_start
            && new_end > new_start
            && self.old[old_end - 1] == self.new[new_end - 1]
        {
            old_end -= 1;
            new_end -= 1;
            suffix_len += 1;
        }

        if old_start == old_end && new_start < new_end {
            self.ops.push(similar::DiffOp::Insert {
                old_index: old_start,
                new_index: new_start,
                new_len: new_end - new_start,
            });
        } else if new_start == new_end && old_start < old_end {
            self.ops.push(similar::DiffOp::Delete {
                old_index: old_start,
                old_len: old_end - old_start,
                new_index: new_start,
            });
        } else if old_start < old_end && new_start < new_end {
            let timed_out = Instant::now() >= self.deadline;
            if depth >= HISTOGRAM_MAX_DEPTH || timed_out {
                if timed_out {
                    self.approximate = true;
                }
                self.myers_fallback(old_start, old_end, new_start, new_end);
            } else {
                let mut table: HashMap<&'a str, HistogramBucket> =
                    HashMap::with_capacity((old_end - old_start).min(4096));
                for (rel, &line) in self.old[old_start..old_end].iter().enumerate() {
                    let bucket = table.entry(line).or_default();
                    if bucket.saturated {
                        continue;
                    }
                    if bucket.positions.len() >= HISTOGRAM_MAX_CHAIN {
                        bucket.positions.clear();
                        bucket.saturated = true;
                    } else {
                        bucket.positions.push(old_start + rel);
                    }
                }

                let mut has_common = false;
                let mut best_count = HISTOGRAM_MAX_CHAIN + 1;
                let mut best_region: Option<(usize, usize, usize)> = None;

                let mut b = new_start;
                while b < new_end {
                    let Some(bucket) = table.get(self.new[b]) else {
                        b += 1;
                        continue;
                    };
                    has_common = true;
                    if bucket.saturated || bucket.positions.len() > best_count {
                        b += 1;
                        continue;
                    }

                    let seed_count = bucket.positions.len();
                    let mut next_b = b + 1;
                    for &a_pos in &bucket.positions {
                        let mut a_s = a_pos;
                        let mut b_s = b;
                        let mut region_min = seed_count;

                        while a_s > old_start
                            && b_s > new_start
                            && self.old[a_s - 1] == self.new[b_s - 1]
                        {
                            a_s -= 1;
                            b_s -= 1;
                            if region_min > 1 {
                                if let Some(prev_b) = table.get(self.old[a_s]) {
                                    if !prev_b.saturated {
                                        region_min = region_min.min(prev_b.positions.len());
                                    }
                                }
                            }
                        }

                        let mut a_e = a_pos + 1;
                        let mut b_e = b + 1;
                        while a_e < old_end
                            && b_e < new_end
                            && self.old[a_e] == self.new[b_e]
                        {
                            if region_min > 1 {
                                if let Some(next_bkt) = table.get(self.old[a_e]) {
                                    if !next_bkt.saturated {
                                        region_min = region_min.min(next_bkt.positions.len());
                                    }
                                }
                            }
                            a_e += 1;
                            b_e += 1;
                        }

                        let region_len = a_e - a_s;
                        let better = match best_region {
                            None => true,
                            Some((_, _, best_len)) => {
                                region_min < best_count
                                    || (region_min == best_count && region_len > best_len)
                            }
                        };
                        if better {
                            best_count = region_min;
                            best_region = Some((a_s, b_s, region_len));
                        }
                        next_b = next_b.max(b_e);
                    }
                    b = next_b;
                }

                if !has_common {
                    self.ops.push(similar::DiffOp::Replace {
                        old_index: old_start,
                        old_len: old_end - old_start,
                        new_index: new_start,
                        new_len: new_end - new_start,
                    });
                } else if let Some((a_s, b_s, len)) = best_region {
                    self.diff_range(old_start, a_s, new_start, b_s, depth + 1);
                    self.ops.push(similar::DiffOp::Equal {
                        old_index: a_s,
                        new_index: b_s,
                        len,
                    });
                    self.diff_range(a_s + len, old_end, b_s + len, new_end, depth + 1);
                } else {
                    self.myers_fallback(old_start, old_end, new_start, new_end);
                }
            }
        }

        if suffix_len > 0 {
            self.ops.push(similar::DiffOp::Equal {
                old_index: old_end,
                new_index: new_end,
                len: suffix_len,
            });
        }
    }
}

fn coalesce_diff_ops(raw: Vec<similar::DiffOp>) -> Vec<similar::DiffOp> {
    let mut out: Vec<similar::DiffOp> = Vec::with_capacity(raw.len());
    for op in raw {
        if let Some(last) = out.last_mut() {
            match (*last, op) {
                (
                    similar::DiffOp::Equal {
                        old_index: lo,
                        new_index: ln,
                        len: ll,
                    },
                    similar::DiffOp::Equal { len: rl, .. },
                ) => {
                    *last = similar::DiffOp::Equal {
                        old_index: lo,
                        new_index: ln,
                        len: ll + rl,
                    };
                    continue;
                }
                (
                    similar::DiffOp::Delete {
                        old_index: lo,
                        old_len: lol,
                        new_index: ln,
                    },
                    similar::DiffOp::Delete { old_len: rol, .. },
                ) => {
                    *last = similar::DiffOp::Delete {
                        old_index: lo,
                        old_len: lol + rol,
                        new_index: ln,
                    };
                    continue;
                }
                (
                    similar::DiffOp::Insert {
                        old_index: lo,
                        new_index: ln,
                        new_len: lnl,
                    },
                    similar::DiffOp::Insert { new_len: rnl, .. },
                ) => {
                    *last = similar::DiffOp::Insert {
                        old_index: lo,
                        new_index: ln,
                        new_len: lnl + rnl,
                    };
                    continue;
                }
                (
                    similar::DiffOp::Delete {
                        old_index: lo,
                        old_len: lol,
                        new_index: ln,
                    },
                    similar::DiffOp::Insert { new_len: rnl, .. },
                ) => {
                    *last = similar::DiffOp::Replace {
                        old_index: lo,
                        old_len: lol,
                        new_index: ln,
                        new_len: rnl,
                    };
                    continue;
                }
                (
                    similar::DiffOp::Insert {
                        old_index: lo,
                        new_index: ln,
                        new_len: lnl,
                    },
                    similar::DiffOp::Delete { old_len: rol, .. },
                ) => {
                    *last = similar::DiffOp::Replace {
                        old_index: lo,
                        old_len: rol,
                        new_index: ln,
                        new_len: lnl,
                    };
                    continue;
                }
                (
                    similar::DiffOp::Replace {
                        old_index: lo,
                        old_len: lol,
                        new_index: ln,
                        new_len: lnl,
                    },
                    similar::DiffOp::Delete { old_len: rol, .. },
                ) => {
                    *last = similar::DiffOp::Replace {
                        old_index: lo,
                        old_len: lol + rol,
                        new_index: ln,
                        new_len: lnl,
                    };
                    continue;
                }
                (
                    similar::DiffOp::Replace {
                        old_index: lo,
                        old_len: lol,
                        new_index: ln,
                        new_len: lnl,
                    },
                    similar::DiffOp::Insert { new_len: rnl, .. },
                ) => {
                    *last = similar::DiffOp::Replace {
                        old_index: lo,
                        old_len: lol,
                        new_index: ln,
                        new_len: lnl + rnl,
                    };
                    continue;
                }
                (
                    similar::DiffOp::Replace {
                        old_index: lo,
                        old_len: lol,
                        new_index: ln,
                        new_len: lnl,
                    },
                    similar::DiffOp::Replace {
                        old_len: rol,
                        new_len: rnl,
                        ..
                    },
                ) => {
                    *last = similar::DiffOp::Replace {
                        old_index: lo,
                        old_len: lol + rol,
                        new_index: ln,
                        new_len: lnl + rnl,
                    };
                    continue;
                }
                _ => {}
            }
        }
        out.push(op);
    }
    out
}

/// Pure-Rust Git-style Histogram diff choosing lowest-occurrence common anchor lines recursively,
/// falling back to Myers on saturated high-frequency blocks or when the deadline is reached.
fn diff_slices_histogram(
    old: &[&str],
    new: &[&str],
    deadline: Instant,
) -> (Vec<similar::DiffOp>, bool) {
    let mut ctx = HistogramCtx {
        old,
        new,
        deadline,
        ops: Vec::with_capacity(old.len().min(new.len()).min(256) + 16),
        approximate: false,
    };
    ctx.diff_range(0, old.len(), 0, new.len(), 0);
    (coalesce_diff_ops(ctx.ops), ctx.approximate)
}

pub fn diff_texts(left: &str, right: &str, options: &TextDiffOptions) -> TextDiffResult {
    let left_raw = split_lines_preserving_empty(left);
    let right_raw = split_lines_preserving_empty(right);

    let compiled_regexes: Vec<Regex> = options
        .unimportant_regexes
        .iter()
        .filter(|pat| !pat.trim().is_empty() && pat.len() <= MAX_USER_REGEX_LEN)
        .take(MAX_USER_REGEXES)
        .filter_map(|pat| {
            RegexBuilder::new(pat)
                .size_limit(USER_REGEX_SIZE_LIMIT)
                .dfa_size_limit(USER_REGEX_SIZE_LIMIT)
                .nest_limit(64)
                .build()
                .ok()
        })
        .collect();
    let compiled_replacements = compile_replacement_rules(&options.replacements);

    let mut left_in_block_comment = false;
    let left_keys: Vec<Cow<'_, str>> = left_raw
        .iter()
        .map(|l| {
            normalize_line_for_compare(l, options, &compiled_regexes, &mut left_in_block_comment)
        })
        .collect();
    let mut right_in_block_comment = false;
    let right_keys: Vec<Cow<'_, str>> = right_raw
        .iter()
        .map(|r| {
            normalize_line_for_compare(r, options, &compiled_regexes, &mut right_in_block_comment)
        })
        .collect();

    let left_key_refs: Vec<&str> = left_keys.iter().map(Cow::as_ref).collect();
    let right_key_refs: Vec<&str> = right_keys.iter().map(Cow::as_ref).collect();

    let diff_started = Instant::now();
    let (raw_ops, mut approximate) = match options.algorithm {
        DiffAlgorithmKind::Histogram => {
            diff_slices_histogram(&left_key_refs, &right_key_refs, diff_started + LINE_DIFF_TIMEOUT)
        }
        DiffAlgorithmKind::Myers | DiffAlgorithmKind::Patience => {
            let algo = if options.algorithm == DiffAlgorithmKind::Patience {
                Algorithm::Patience
            } else {
                Algorithm::Myers
            };
            let diff = TextDiff::configure()
                .algorithm(algo)
                .timeout(LINE_DIFF_TIMEOUT)
                .diff_slices(&left_key_refs, &right_key_refs);
            (
                diff.ops().to_vec(),
                diff_started.elapsed() >= LINE_DIFF_TIMEOUT,
            )
        }
    };

    // Stage 2: refine `Replace` hunks using directional left -> right replacement equivalence rules.
    // Lines that become equal after applying replacement rules are promoted to `Equal` (and emitted
    // as `DiffRowKind::Unimportant` since raw lines differ), while keeping exact-equal lines untouched.
    let effective_ops: Vec<similar::DiffOp> = if compiled_replacements.is_empty() {
        raw_ops
    } else {
        let mut refined = Vec::with_capacity(raw_ops.len());
        for op in raw_ops {
            match op {
                similar::DiffOp::Replace {
                    old_index,
                    old_len,
                    new_index,
                    new_len,
                } => {
                    let left_rep_owned: Vec<String> = (old_index..old_index + old_len)
                        .map(|li| {
                            let base = if options.ignore_line_endings {
                                left_raw[li].trim_end_matches('\r')
                            } else {
                                left_raw[li]
                            };
                            let replaced_raw = apply_replacements(base, &compiled_replacements);
                            if replaced_raw != base {
                                let mut dummy_bc = false;
                                normalize_line_for_compare(
                                    &replaced_raw,
                                    options,
                                    &compiled_regexes,
                                    &mut dummy_bc,
                                )
                                .into_owned()
                            } else {
                                apply_replacements(left_key_refs[li], &compiled_replacements)
                            }
                        })
                        .collect();
                    let left_rep_refs: Vec<&str> =
                        left_rep_owned.iter().map(String::as_str).collect();
                    let right_sub = &right_key_refs[new_index..new_index + new_len];
                    let sub_diff = TextDiff::configure()
                        .algorithm(Algorithm::Myers)
                        .timeout(Duration::from_millis(500))
                        .diff_slices(&left_rep_refs, right_sub);
                    for sub_op in sub_diff.ops() {
                        let shifted = match *sub_op {
                            similar::DiffOp::Equal {
                                old_index: so,
                                new_index: sn,
                                len,
                            } => similar::DiffOp::Equal {
                                old_index: old_index + so,
                                new_index: new_index + sn,
                                len,
                            },
                            similar::DiffOp::Delete {
                                old_index: so,
                                old_len: sol,
                                new_index: sn,
                            } => similar::DiffOp::Delete {
                                old_index: old_index + so,
                                old_len: sol,
                                new_index: new_index + sn,
                            },
                            similar::DiffOp::Insert {
                                old_index: so,
                                new_index: sn,
                                new_len: snl,
                            } => similar::DiffOp::Insert {
                                old_index: old_index + so,
                                new_index: new_index + sn,
                                new_len: snl,
                            },
                            similar::DiffOp::Replace {
                                old_index: so,
                                old_len: sol,
                                new_index: sn,
                                new_len: snl,
                            } => similar::DiffOp::Replace {
                                old_index: old_index + so,
                                old_len: sol,
                                new_index: new_index + sn,
                                new_len: snl,
                            },
                        };
                        refined.push(shifted);
                    }
                }
                other => refined.push(other),
            }
        }
        refined
    };

    let mut rows: Vec<AlignedDiffRow> =
        Vec::with_capacity(left_raw.len().max(right_raw.len()) + 16);
    let mut hunks: Vec<DiffHunkSummary> = Vec::new();
    let mut stats = TextDiffStats::default();

    let inline_deadline = Instant::now() + INLINE_BUDGET_TIMEOUT;
    let mut inline_lines_used: usize = 0;
    let mut inline_bytes_used: usize = 0;

    for op in &effective_ops {
        match *op {
            similar::DiffOp::Equal {
                old_index,
                new_index,
                len,
            } => {
                for offset in 0..len {
                    let li = old_index + offset;
                    let ri = new_index + offset;
                    let l_txt = clean_cr(left_raw[li]);
                    let r_txt = clean_cr(right_raw[ri]);
                    let exact_equal = if options.ignore_line_endings {
                        l_txt == r_txt
                    } else {
                        left_raw[li] == right_raw[ri]
                    };
                    let kind = if exact_equal {
                        stats.same_lines += 1;
                        DiffRowKind::Equal
                    } else {
                        stats.unimportant_lines += 1;
                        DiffRowKind::Unimportant
                    };
                    rows.push(AlignedDiffRow {
                        row_index: rows.len(),
                        kind,
                        hunk_id: None,
                        left_line_no: Some(li + 1),
                        right_line_no: Some(ri + 1),
                        left_text: Some(l_txt),
                        right_text: Some(r_txt),
                        left_spans: None,
                        right_spans: None,
                        left_moved_id: None,
                        right_moved_id: None,
                    });
                }
            }
            similar::DiffOp::Delete {
                old_index,
                old_len,
                new_index,
            } => {
                let all_blank = options.ignore_blank_lines
                    && (old_index..old_index + old_len).all(|i| left_raw[i].trim().is_empty());
                let row_kind = if all_blank {
                    DiffRowKind::Unimportant
                } else {
                    DiffRowKind::LeftOnly
                };
                let hunk_id = if all_blank {
                    None
                } else {
                    let id = hunks.len();
                    hunks.push(DiffHunkSummary {
                        id,
                        start_row: rows.len(),
                        end_row: rows.len() + old_len - 1,
                        left_start_line: old_index + 1,
                        left_line_count: old_len,
                        right_start_line: new_index + 1,
                        right_line_count: 0,
                        kind: DiffRowKind::LeftOnly,
                        moved_id: None,
                    });
                    Some(id)
                };
                for offset in 0..old_len {
                    let li = old_index + offset;
                    if all_blank {
                        stats.unimportant_lines += 1;
                    } else {
                        stats.left_only_lines += 1;
                    }
                    rows.push(AlignedDiffRow {
                        row_index: rows.len(),
                        kind: row_kind,
                        hunk_id,
                        left_line_no: Some(li + 1),
                        right_line_no: None,
                        left_text: Some(clean_cr(left_raw[li])),
                        right_text: None,
                        left_spans: None,
                        right_spans: None,
                        left_moved_id: None,
                        right_moved_id: None,
                    });
                }
            }
            similar::DiffOp::Insert {
                old_index,
                new_index,
                new_len,
            } => {
                let all_blank = options.ignore_blank_lines
                    && (new_index..new_index + new_len).all(|i| right_raw[i].trim().is_empty());
                let row_kind = if all_blank {
                    DiffRowKind::Unimportant
                } else {
                    DiffRowKind::RightOnly
                };
                let hunk_id = if all_blank {
                    None
                } else {
                    let id = hunks.len();
                    hunks.push(DiffHunkSummary {
                        id,
                        start_row: rows.len(),
                        end_row: rows.len() + new_len - 1,
                        left_start_line: old_index + 1,
                        left_line_count: 0,
                        right_start_line: new_index + 1,
                        right_line_count: new_len,
                        kind: DiffRowKind::RightOnly,
                        moved_id: None,
                    });
                    Some(id)
                };
                for offset in 0..new_len {
                    let ri = new_index + offset;
                    if all_blank {
                        stats.unimportant_lines += 1;
                    } else {
                        stats.right_only_lines += 1;
                    }
                    rows.push(AlignedDiffRow {
                        row_index: rows.len(),
                        kind: row_kind,
                        hunk_id,
                        left_line_no: None,
                        right_line_no: Some(ri + 1),
                        left_text: None,
                        right_text: Some(clean_cr(right_raw[ri])),
                        left_spans: None,
                        right_spans: None,
                        left_moved_id: None,
                        right_moved_id: None,
                    });
                }
            }
            similar::DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                // When `ignore_blank_lines` is enabled, peel leading/trailing blank lines on each
                // side out of the Replace hunk as `Unimportant` so blank-only changes don't pollute hunks.
                let mut l_start = old_index;
                let mut l_end = old_index + old_len;
                let mut r_start = new_index;
                let mut r_end = new_index + new_len;

                if options.ignore_blank_lines {
                    while l_start < l_end && left_raw[l_start].trim().is_empty() {
                        stats.unimportant_lines += 1;
                        rows.push(AlignedDiffRow {
                            row_index: rows.len(),
                            kind: DiffRowKind::Unimportant,
                            hunk_id: None,
                            left_line_no: Some(l_start + 1),
                            right_line_no: None,
                            left_text: Some(clean_cr(left_raw[l_start])),
                            right_text: None,
                            left_spans: None,
                            right_spans: None,
                            left_moved_id: None,
                            right_moved_id: None,
                        });
                        l_start += 1;
                    }
                    while r_start < r_end && right_raw[r_start].trim().is_empty() {
                        stats.unimportant_lines += 1;
                        rows.push(AlignedDiffRow {
                            row_index: rows.len(),
                            kind: DiffRowKind::Unimportant,
                            hunk_id: None,
                            left_line_no: None,
                            right_line_no: Some(r_start + 1),
                            left_text: None,
                            right_text: Some(clean_cr(right_raw[r_start])),
                            left_spans: None,
                            right_spans: None,
                            left_moved_id: None,
                            right_moved_id: None,
                        });
                        r_start += 1;
                    }
                    while l_end > l_start && left_raw[l_end - 1].trim().is_empty() {
                        l_end -= 1;
                    }
                    while r_end > r_start && right_raw[r_end - 1].trim().is_empty() {
                        r_end -= 1;
                    }
                }

                let eff_old_len = l_end - l_start;
                let eff_new_len = r_end - r_start;
                let pair_len = eff_old_len.max(eff_new_len);

                if pair_len > 0 {
                    let hunk_kind = match (eff_old_len > 0, eff_new_len > 0) {
                        (true, true) => DiffRowKind::Changed,
                        (true, false) => DiffRowKind::LeftOnly,
                        (false, true) => DiffRowKind::RightOnly,
                        (false, false) => unreachable!(),
                    };
                    let hunk_id = hunks.len();
                    hunks.push(DiffHunkSummary {
                        id: hunk_id,
                        start_row: rows.len(),
                        end_row: rows.len() + pair_len - 1,
                        left_start_line: l_start + 1,
                        left_line_count: eff_old_len,
                        right_start_line: r_start + 1,
                        right_line_count: eff_new_len,
                        kind: hunk_kind,
                        moved_id: None,
                    });
                    let allow_inline_for_hunk =
                        options.compute_inline && pair_len <= MAX_INLINE_HUNK_PAIR_LEN;
                    if options.compute_inline && !allow_inline_for_hunk {
                        approximate = true;
                    }
                    for offset in 0..pair_len {
                        let has_l = offset < eff_old_len;
                        let has_r = offset < eff_new_len;
                        match (has_l, has_r) {
                            (true, true) => {
                                let li = l_start + offset;
                                let ri = r_start + offset;
                                let l_txt = clean_cr(left_raw[li]);
                                let r_txt = clean_cr(right_raw[ri]);
                                let (ls, rs) = if allow_inline_for_hunk
                                    && l_txt.len() <= 4096
                                    && r_txt.len() <= 4096
                                {
                                    let pair_bytes = l_txt.len() + r_txt.len();
                                    if inline_lines_used < MAX_INLINE_DIFF_LINES
                                        && inline_bytes_used + pair_bytes <= MAX_INLINE_TOTAL_BYTES
                                        && Instant::now() <= inline_deadline
                                    {
                                        inline_lines_used += 1;
                                        inline_bytes_used += pair_bytes;
                                        let (a, b) = if options.word_level_inline {
                                            compute_word_inline_spans(&l_txt, &r_txt)
                                        } else {
                                            compute_inline_spans(&l_txt, &r_txt)
                                        };
                                        (Some(a), Some(b))
                                    } else {
                                        approximate = true;
                                        (None, None)
                                    }
                                } else {
                                    (None, None)
                                };
                                stats.changed_lines += 1;
                                rows.push(AlignedDiffRow {
                                    row_index: rows.len(),
                                    kind: DiffRowKind::Changed,
                                    hunk_id: Some(hunk_id),
                                    left_line_no: Some(li + 1),
                                    right_line_no: Some(ri + 1),
                                    left_text: Some(l_txt),
                                    right_text: Some(r_txt),
                                    left_spans: ls,
                                    right_spans: rs,
                                    left_moved_id: None,
                                    right_moved_id: None,
                                });
                            }
                            (true, false) => {
                                let li = l_start + offset;
                                stats.left_only_lines += 1;
                                rows.push(AlignedDiffRow {
                                    row_index: rows.len(),
                                    kind: DiffRowKind::LeftOnly,
                                    hunk_id: Some(hunk_id),
                                    left_line_no: Some(li + 1),
                                    right_line_no: None,
                                    left_text: Some(clean_cr(left_raw[li])),
                                    right_text: None,
                                    left_spans: None,
                                    right_spans: None,
                                    left_moved_id: None,
                                    right_moved_id: None,
                                });
                            }
                            (false, true) => {
                                let ri = r_start + offset;
                                stats.right_only_lines += 1;
                                rows.push(AlignedDiffRow {
                                    row_index: rows.len(),
                                    kind: DiffRowKind::RightOnly,
                                    hunk_id: Some(hunk_id),
                                    left_line_no: None,
                                    right_line_no: Some(ri + 1),
                                    left_text: None,
                                    right_text: Some(clean_cr(right_raw[ri])),
                                    left_spans: None,
                                    right_spans: None,
                                    left_moved_id: None,
                                    right_moved_id: None,
                                });
                            }
                            (false, false) => unreachable!(),
                        }
                    }
                }

                // Emit any trailing peeled blank lines as Unimportant after the core hunk.
                if options.ignore_blank_lines {
                    for (li, line) in left_raw
                        .iter()
                        .enumerate()
                        .take(old_index + old_len)
                        .skip(l_end)
                    {
                        stats.unimportant_lines += 1;
                        rows.push(AlignedDiffRow {
                            row_index: rows.len(),
                            kind: DiffRowKind::Unimportant,
                            hunk_id: None,
                            left_line_no: Some(li + 1),
                            right_line_no: None,
                            left_text: Some(clean_cr(line)),
                            right_text: None,
                            left_spans: None,
                            right_spans: None,
                            left_moved_id: None,
                            right_moved_id: None,
                        });
                    }
                    for (ri, line) in right_raw
                        .iter()
                        .enumerate()
                        .take(new_index + new_len)
                        .skip(r_end)
                    {
                        stats.unimportant_lines += 1;
                        rows.push(AlignedDiffRow {
                            row_index: rows.len(),
                            kind: DiffRowKind::Unimportant,
                            hunk_id: None,
                            left_line_no: None,
                            right_line_no: Some(ri + 1),
                            left_text: None,
                            right_text: Some(clean_cr(line)),
                            left_spans: None,
                            right_spans: None,
                            left_moved_id: None,
                            right_moved_id: None,
                        });
                    }
                }
            }
        }
    }

    let moved_blocks = if options.detect_moved {
        detect_moved_blocks(
            &mut rows,
            &mut hunks,
            &left_key_refs,
            &right_key_refs,
            options.moved_min_lines,
        )
    } else {
        Vec::new()
    };

    stats.moved_lines = moved_blocks.iter().map(|b| b.line_count).sum();
    stats.total_rows = rows.len();
    stats.total_hunks = hunks.len();

    TextDiffResult {
        rows,
        hunks,
        stats,
        moved_blocks,
        approximate,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_inline_and_ignore_case_diffs() {
        let left = "Hello World\nconst port = 8080;\nkeep me";
        let right = "hello world\nconst port = 9090;\nkeep me\nextra line";

        let strict = diff_texts(left, right, &TextDiffOptions::default());
        assert_eq!(strict.stats.changed_lines, 2);
        assert_eq!(strict.stats.right_only_lines, 1);

        let ignore_case = diff_texts(
            left,
            right,
            &TextDiffOptions {
                ignore_case: true,
                ..Default::default()
            },
        );
        assert_eq!(ignore_case.stats.unimportant_lines, 1);
        assert_eq!(ignore_case.stats.changed_lines, 1);
        assert_eq!(ignore_case.stats.right_only_lines, 1);
    }

    #[test]
    fn supports_unimportant_regex() {
        let left = "timestamp=2026-01-01 user=alice";
        let right = "timestamp=2026-11-30 user=alice";
        let res = diff_texts(
            left,
            right,
            &TextDiffOptions {
                unimportant_regexes: vec![r"timestamp=\d{4}-\d{2}-\d{2}".into()],
                ..Default::default()
            },
        );
        assert_eq!(res.stats.changed_lines, 0);
        assert_eq!(res.stats.unimportant_lines, 1);
    }

    #[test]
    fn ignores_trailing_comments_outside_quotes_and_supports_word_inline_and_numbers() {
        let left = "let url = \"https://a.test\"; // old note\nlet count = 42;";
        let right = "let url = \"https://a.test\"; // new note\nlet count = 99;";

        let comment_only = diff_texts(
            left,
            right,
            &TextDiffOptions {
                ignore_comments: true,
                ..Default::default()
            },
        );
        assert_eq!(comment_only.stats.unimportant_lines, 1);
        assert_eq!(comment_only.stats.changed_lines, 1);

        let comment_and_num = diff_texts(
            left,
            right,
            &TextDiffOptions {
                ignore_comments: true,
                ignore_numbers: true,
                ..Default::default()
            },
        );
        assert_eq!(comment_and_num.stats.unimportant_lines, 2);
        assert_eq!(comment_and_num.stats.changed_lines, 0);

        let url_diff = diff_texts(
            "let url = \"https://a.test\";",
            "let url = \"https://b.test\";",
            &TextDiffOptions {
                ignore_comments: true,
                ..Default::default()
            },
        );
        assert_eq!(url_diff.stats.changed_lines, 1);

        let (ls, rs) = compute_word_inline_spans("fetchUserData(id)", "loadOrderInfo(id)");
        assert_eq!(ls.len(), 2);
        assert!(ls[0].changed);
        assert_eq!(ls[0].text, "fetchUserData");
        assert!(!ls[1].changed);
        assert_eq!(rs[0].text, "loadOrderInfo");
    }

    #[test]
    fn detects_moved_blocks_with_normalization_and_min_lines() {
        let left = "\
fn helper_a() {
    let x = 1;
    let y = 2;
    println!(\"{}\", x + y);
}
fn stay_one() {}
fn stay_two() {}
fn stay_three() {}
fn stay_four() {}
fn stay_five() {}
fn stay_six() {}
fn short_one() {}
";
        let right = "\
fn stay_one() {}
fn stay_two() {}
fn stay_three() {}
fn stay_four() {}
fn stay_five() {}
fn stay_six() {}
  fn helper_a() {
      let x = 1;
      let y = 2;
      println!(\"{}\", x + y);
  }
fn short_one() {}
";
        // Disabled by default
        let disabled = diff_texts(left, right, &TextDiffOptions::default());
        assert!(disabled.moved_blocks.is_empty());
        assert_eq!(disabled.stats.moved_lines, 0);

        // Enabled with whitespace normalization detects the 5-line moved function
        let enabled = diff_texts(
            left,
            right,
            &TextDiffOptions {
                detect_moved: true,
                moved_min_lines: 3,
                whitespace: WhitespaceRule::IgnoreLeading,
                ..Default::default()
            },
        );
        assert_eq!(enabled.moved_blocks.len(), 1);
        let mb = &enabled.moved_blocks[0];
        assert_eq!(mb.id, 0);
        assert_eq!(mb.line_count, 5);
        assert_eq!(mb.left_start_line, 1);
        assert_eq!(mb.right_start_line, 7);
        assert_eq!(enabled.stats.moved_lines, 5);

        // Verify per-row and hunk annotations
        for row in &enabled.rows[mb.left_start_row..=mb.left_end_row] {
            assert_eq!(row.left_moved_id, Some(0));
        }
        for row in &enabled.rows[mb.right_start_row..=mb.right_end_row] {
            assert_eq!(row.right_moved_id, Some(0));
        }
        assert!(enabled.hunks.iter().any(|h| h.moved_id == Some(0)));

        // Higher min_lines threshold excludes the 5-line block
        let high_min = diff_texts(
            left,
            right,
            &TextDiffOptions {
                detect_moved: true,
                moved_min_lines: 6,
                whitespace: WhitespaceRule::IgnoreLeading,
                ..Default::default()
            },
        );
        assert!(high_min.moved_blocks.is_empty());
    }

    #[test]
    fn handles_large_100k_line_synthetic_input_without_hanging() {
        let mut left = String::with_capacity(100_000 * 32);
        let mut right = String::with_capacity(100_000 * 32);
        for i in 0..100_000usize {
            let line = format!("row_{i:06}: payload_value_{}\n", i % 97);
            left.push_str(&line);
            if i == 25_000 {
                right.push_str("row_025000: MODIFIED_PAYLOAD\n");
            } else if i == 75_000 {
                right.push_str(&line);
                right.push_str("inserted_extra_line_1\ninserted_extra_line_2\n");
            } else {
                right.push_str(&line);
            }
        }

        let start = Instant::now();
        let res = diff_texts(
            &left,
            &right,
            &TextDiffOptions {
                detect_moved: true,
                ..Default::default()
            },
        );
        let elapsed = start.elapsed();

        assert!(
            elapsed < Duration::from_secs(5),
            "100k-line diff took too long: {elapsed:?}"
        );
        assert!(res.rows.len() >= 100_000);
        assert_eq!(res.stats.changed_lines, 1);
        assert_eq!(res.stats.right_only_lines, 2);
    }

    #[test]
    fn caps_inline_diff_on_huge_rewrite_and_sets_approximate() {
        let mut left = String::new();
        let mut right = String::new();
        for i in 0..3_000usize {
            left.push_str(&format!("old_line_{i}_abcdef\n"));
            right.push_str(&format!("new_line_{i}_ghijkl\n"));
        }

        let res = diff_texts(&left, &right, &TextDiffOptions::default());
        assert!(res.approximate);
        assert_eq!(res.stats.changed_lines, 3_000);
        // Inline spans were skipped on the giant Replace hunk to avoid hanging.
        assert!(res.rows[0].left_spans.is_none());
    }

    #[test]
    fn ignores_blank_lines_and_rust_lifetimes_and_multiline_comments() {
        let blank_res = diff_texts(
            "\n\nhello",
            "   \nhello",
            &TextDiffOptions {
                ignore_blank_lines: true,
                ..Default::default()
            },
        );
        assert_eq!(blank_res.stats.total_hunks, 0);

        let replace_blank = diff_texts(
            "a\n\n\nb",
            "a\nx\nb",
            &TextDiffOptions {
                ignore_blank_lines: true,
                ..Default::default()
            },
        );
        assert_eq!(replace_blank.stats.changed_lines, 0);
        assert_eq!(replace_blank.stats.right_only_lines, 1);
        assert_eq!(replace_blank.stats.unimportant_lines, 2);

        let comments = diff_texts(
            "fn f<'a>(s: &'a str) {} // old\nx = 1 # py old\nSELECT 1 -- sql old\n/* block\nold\n*/\nend",
            "fn f<'a>(s: &'a str) {} // new\nx = 1 # py new\nSELECT 1 -- sql new\n/* block\nnew\n*/\nend",
            &TextDiffOptions {
                ignore_comments: true,
                ..Default::default()
            },
        );
        assert_eq!(comments.stats.total_hunks, 0);
    }

    #[test]
    fn histogram_diff_anchors_low_frequency_blocks_and_handles_high_freq_fallback() {
        // Differing first & last lines defeat pure prefix/suffix trimming so Histogram must
        // genuinely rank line frequencies and anchor the low-frequency function signatures.
        let left = "\
// header v1
fn alpha() {
    init();
    run_alpha();
}
fn beta() {
    init();
    run_beta();
}
// footer v1
";
        let right = "\
// header v2
fn alpha() {
    init();
    run_alpha();
}
fn inserted_middle() {
    init();
    run_middle();
}
fn beta() {
    init();
    run_beta();
}
// footer v2
";
        let res = diff_texts(
            left,
            right,
            &TextDiffOptions {
                algorithm: DiffAlgorithmKind::Histogram,
                ..Default::default()
            },
        );
        // Header changed (1), 4-line inserted function (4 RightOnly), footer changed (1).
        assert_eq!(res.stats.total_hunks, 3);
        assert_eq!(res.stats.changed_lines, 2);
        assert_eq!(res.stats.right_only_lines, 4);
        assert_eq!(res.stats.left_only_lines, 0);

        // Verify exact reconstruction when ALL common lines exceed HISTOGRAM_MAX_CHAIN (64)
        // with differing head & tail so the Myers fallback branch is genuinely executed.
        let mut hf_left = String::from("old_head\n");
        let mut hf_right = String::from("new_head\n");
        for _ in 0..80 {
            hf_left.push_str("repeat_line\n");
            hf_right.push_str("repeat_line\n");
        }
        hf_left.push_str("old_tail\n");
        hf_right.push_str("new_tail\n");

        let hf_res = diff_texts(
            &hf_left,
            &hf_right,
            &TextDiffOptions {
                algorithm: DiffAlgorithmKind::Histogram,
                ..Default::default()
            },
        );
        assert_eq!(hf_res.stats.changed_lines, 2);
        assert_eq!(hf_res.stats.total_hunks, 2);
        let reconstructed_right: Vec<&str> = hf_res
            .rows
            .iter()
            .filter_map(|r| r.right_text.as_deref())
            .collect();
        let expected_right: Vec<&str> = hf_right.split('\n').collect();
        assert_eq!(reconstructed_right, expected_right);
    }

    #[test]
    fn replacement_equivalence_rules_mark_matched_pairs_unimportant_without_breaking_equal() {
        let left = "\
host = dev-db-01.internal
image = service:v1.old
keep = dev-db-01.internal
real_diff = alpha
";
        let right = "\
host = prod-db-02.internal
image = service:v1.new
keep = dev-db-01.internal
real_diff = beta
";
        let res = diff_texts(
            left,
            right,
            &TextDiffOptions {
                replacements: vec![
                    ReplacementRule {
                        left_pattern: "dev-db-01".into(),
                        right_pattern: "prod-db-02".into(),
                        is_regex: false,
                        case_sensitive: true,
                    },
                    ReplacementRule {
                        left_pattern: r"v(\d+)\.old".into(),
                        right_pattern: r"v${1}.new".into(),
                        is_regex: true,
                        case_sensitive: false,
                    },
                ],
                ..Default::default()
            },
        );

        // Line 1 & 2 become Unimportant; Line 3 stays Equal (never broken by replacement rule!);
        // Line 4 stays Changed (the only real hunk).
        assert_eq!(res.stats.unimportant_lines, 2);
        assert_eq!(res.stats.changed_lines, 1);
        assert_eq!(res.stats.total_hunks, 1);
        assert_eq!(res.rows[0].kind, DiffRowKind::Unimportant);
        assert_eq!(res.rows[1].kind, DiffRowKind::Unimportant);
        assert_eq!(res.rows[2].kind, DiffRowKind::Equal);
        assert_eq!(res.rows[3].kind, DiffRowKind::Changed);

        // Directional check: reversing left & right does NOT falsely match left->right rule.
        let rev = diff_texts(
            "host = prod-db-02.internal",
            "host = dev-db-01.internal",
            &TextDiffOptions {
                replacements: vec![ReplacementRule {
                    left_pattern: "dev-db-01".into(),
                    right_pattern: "prod-db-02".into(),
                    is_regex: false,
                    case_sensitive: true,
                }],
                ..Default::default()
            },
        );
        assert_eq!(rev.stats.changed_lines, 1);
        assert_eq!(rev.stats.unimportant_lines, 0);
    }
}
