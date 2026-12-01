use regex::Regex;
use serde::{Deserialize, Serialize};
use similar::{Algorithm, ChangeTag, TextDiff};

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
    pub algorithm: DiffAlgorithmKind,
    #[serde(default = "default_true")]
    pub compute_inline: bool,
    #[serde(default)]
    pub word_level_inline: bool,
    #[serde(default)]
    pub ignore_numbers: bool,
}

fn default_true() -> bool {
    true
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
            algorithm: DiffAlgorithmKind::Myers,
            compute_inline: true,
            word_level_inline: false,
            ignore_numbers: false,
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextDiffResult {
    pub rows: Vec<AlignedDiffRow>,
    pub hunks: Vec<DiffHunkSummary>,
    pub stats: TextDiffStats,
}

fn split_lines_preserving_empty(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    text.split('\n').collect()
}

fn strip_simple_comments(line: &str) -> String {
    let trimmed = line.trim_start();
    if trimmed.starts_with("//") || trimmed.starts_with('#') || trimmed.starts_with("--") {
        return String::new();
    }

    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;
    let mut chunk_start = 0;
    let mut quote: Option<u8> = None;
    let mut stripped_any = false;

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
            b'"' | b'\'' => {
                quote = Some(b);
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
                    chunk_start = len;
                    break;
                }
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

fn normalize_line_for_compare(line: &str, opts: &TextDiffOptions, regexes: &[Regex]) -> String {
    let mut s = if opts.ignore_line_endings {
        line.trim_end_matches('\r').to_string()
    } else {
        line.to_string()
    };

    if opts.ignore_comments {
        s = strip_simple_comments(&s);
    }

    if opts.ignore_numbers {
        s = normalize_numbers(&s);
    }

    for re in regexes {
        s = re.replace_all(&s, "").into_owned();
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

    s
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
    // Avoid pathological CPU time on giant minified single lines (> 4096 chars)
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

    let diff = if word_level {
        TextDiff::from_unicode_words(left, right)
    } else {
        TextDiff::from_chars(left, right)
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

pub fn diff_texts(left: &str, right: &str, options: &TextDiffOptions) -> TextDiffResult {
    let left_raw = split_lines_preserving_empty(left);
    let right_raw = split_lines_preserving_empty(right);

    let compiled_regexes: Vec<Regex> = options
        .unimportant_regexes
        .iter()
        .filter(|pat| !pat.trim().is_empty())
        .filter_map(|pat| Regex::new(pat).ok())
        .collect();

    let left_keys: Vec<String> = left_raw
        .iter()
        .map(|l| normalize_line_for_compare(l, options, &compiled_regexes))
        .collect();
    let right_keys: Vec<String> = right_raw
        .iter()
        .map(|r| normalize_line_for_compare(r, options, &compiled_regexes))
        .collect();

    let left_key_refs: Vec<&str> = left_keys.iter().map(String::as_str).collect();
    let right_key_refs: Vec<&str> = right_keys.iter().map(String::as_str).collect();

    let algo = match options.algorithm {
        DiffAlgorithmKind::Myers => Algorithm::Myers,
        DiffAlgorithmKind::Patience => Algorithm::Patience,
    };

    let diff = TextDiff::configure()
        .algorithm(algo)
        .diff_slices(&left_key_refs, &right_key_refs);

    let mut rows: Vec<AlignedDiffRow> = Vec::with_capacity(left_raw.len().max(right_raw.len()) + 16);
    let mut hunks: Vec<DiffHunkSummary> = Vec::new();
    let mut stats = TextDiffStats::default();

    for op in diff.ops() {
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
                    });
                }
            }
            similar::DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                let pair_len = old_len.max(new_len);
                let hunk_id = hunks.len();
                hunks.push(DiffHunkSummary {
                    id: hunk_id,
                    start_row: rows.len(),
                    end_row: rows.len() + pair_len - 1,
                    left_start_line: old_index + 1,
                    left_line_count: old_len,
                    right_start_line: new_index + 1,
                    right_line_count: new_len,
                    kind: DiffRowKind::Changed,
                });
                for offset in 0..pair_len {
                    let has_l = offset < old_len;
                    let has_r = offset < new_len;
                    match (has_l, has_r) {
                        (true, true) => {
                            let li = old_index + offset;
                            let ri = new_index + offset;
                            let l_txt = clean_cr(left_raw[li]);
                            let r_txt = clean_cr(right_raw[ri]);
                            let (ls, rs) = if options.compute_inline {
                                let (a, b) = if options.word_level_inline {
                                    compute_word_inline_spans(&l_txt, &r_txt)
                                } else {
                                    compute_inline_spans(&l_txt, &r_txt)
                                };
                                (Some(a), Some(b))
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
                            });
                        }
                        (true, false) => {
                            let li = old_index + offset;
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
                            });
                        }
                        (false, true) => {
                            let ri = new_index + offset;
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
                            });
                        }
                        (false, false) => unreachable!(),
                    }
                }
            }
        }
    }

    stats.total_rows = rows.len();
    stats.total_hunks = hunks.len();

    TextDiffResult { rows, hunks, stats }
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
}
