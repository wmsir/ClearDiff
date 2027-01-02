use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use similar::{capture_diff_slices_deadline, Algorithm, ChangeTag, DiffOp, TextDiff};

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
/// Caps for Line Details char/byte Myers alignment to guarantee sub-millisecond responsiveness.
const MAX_LINE_DETAIL_CHARS: usize = 4_096;
const MAX_LINE_DETAIL_BYTES: usize = 8_192;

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DelimitedIgnoreRule {
    pub start: String,
    pub end: String,
    #[serde(default)]
    pub case_insensitive: bool,
    #[serde(default)]
    pub multiline: bool,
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
    pub ignore_strings: bool,
    #[serde(default)]
    pub ignore_keywords: bool,
    #[serde(default)]
    pub ignore_identifiers: bool,
    #[serde(default)]
    pub detect_moved: bool,
    #[serde(default = "default_moved_min_lines")]
    pub moved_min_lines: usize,
    #[serde(default)]
    pub ignore_columns: Vec<(usize, usize)>,
    #[serde(default)]
    pub ignore_delimited: Vec<DelimitedIgnoreRule>,
    #[serde(default)]
    pub ignored_left_lines: Vec<usize>,
    #[serde(default)]
    pub ignored_right_lines: Vec<usize>,
}

fn default_true() -> bool {
    true
}

fn default_moved_min_lines() -> usize {
    3
}

fn is_false(b: &bool) -> bool {
    !*b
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
            ignore_strings: false,
            ignore_keywords: false,
            ignore_identifiers: false,
            detect_moved: false,
            moved_min_lines: default_moved_min_lines(),
            ignore_columns: Vec::new(),
            ignore_delimited: Vec::new(),
            ignored_left_lines: Vec::new(),
            ignored_right_lines: Vec::new(),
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    #[serde(default, skip_serializing_if = "is_false")]
    pub manually_ignored: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LineDetailChar {
    pub ch: Option<String>,
    pub codepoint: Option<u32>,
    pub utf8_hex: String,
    pub changed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invisible_tag: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LineDetailByte {
    pub byte: Option<u8>,
    pub hex: String,
    pub ascii: String,
    pub changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LineDetailAlignment {
    pub left_chars: Vec<LineDetailChar>,
    pub right_chars: Vec<LineDetailChar>,
    pub left_hex_bytes: Vec<LineDetailByte>,
    pub right_hex_bytes: Vec<LineDetailByte>,
    pub invisible_warnings: Vec<String>,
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

/// Upper byte bound for single-line lexical grammar normalization to guarantee bounded CPU/memory.
const MAX_GRAMMAR_NORM_LINE_BYTES: usize = 262_144;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveMultilineString {
    TripleDouble,
    TripleSingle,
    Backtick,
    RawDouble { hashes: usize },
}

/// Cross-line lexical state machine for [`normalize_grammar_elements_stateful`], tracking
/// triple-quoted strings (`"""..."""`, `'''...'''`), backtick template literals (`` `...` ``),
/// and raw string literals (`r#"..."#` with exact `#` delimiter count).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GrammarLexerState {
    active_string: Option<ActiveMultilineString>,
}

impl GrammarLexerState {
    /// Returns `true` when the lexer is currently inside an unclosed multi-line string literal.
    pub fn is_in_multiline_string(&self) -> bool {
        self.active_string.is_some()
    }

    /// Resets any open multi-line string state back to top-level code.
    pub fn reset(&mut self) {
        self.active_string = None;
    }
}

fn find_closing_quote_utf8(line: &str, start: usize, quote: u8) -> Option<usize> {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut j = start;
    while j < len {
        let b = bytes[j];
        if b == b'\\' {
            j += 1;
            if j < len {
                if bytes[j] < 0x80 {
                    j += 1;
                } else if let Some(ch) = line[j..].chars().next() {
                    j += ch.len_utf8();
                } else {
                    break;
                }
            }
            continue;
        }
        if b == quote {
            return Some(j);
        }
        if b < 0x80 {
            j += 1;
        } else if let Some(ch) = line[j..].chars().next() {
            j += ch.len_utf8();
        } else {
            break;
        }
    }
    None
}

/// Finds the exclusive byte end of a closing triple-quote (`"""` or `'''`), respecting
/// UTF-8-safe backslash escapes.
fn find_closing_triple_quote_utf8(line: &str, start: usize, quote: u8) -> Option<usize> {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut j = start;
    while j < len {
        let b = bytes[j];
        if b == b'\\' {
            j += 1;
            if j < len {
                if bytes[j] < 0x80 {
                    j += 1;
                } else if let Some(ch) = line[j..].chars().next() {
                    j += ch.len_utf8();
                } else {
                    break;
                }
            }
            continue;
        }
        if b == quote && j + 2 < len && bytes[j + 1] == quote && bytes[j + 2] == quote {
            return Some(j + 3);
        }
        if b < 0x80 {
            j += 1;
        } else if let Some(ch) = line[j..].chars().next() {
            j += ch.len_utf8();
        } else {
            break;
        }
    }
    None
}

/// Matches a raw string opening (`r"..."`, `r#"..."#`, `r##"..."##`, `br#"..."#`, `cr#"..."#`)
/// at byte offset `start`, returning `(content_start, hashes)`.
/// Defers `r"""` (0 hashes + triple quote) so Python raw triple-quoted docstrings parse as
/// `TripleDouble`.
fn match_raw_string_start(bytes: &[u8], start: usize) -> Option<(usize, usize)> {
    let len = bytes.len();
    let prefix_end = if bytes[start] == b'r' {
        start + 1
    } else if (bytes[start] == b'b' || bytes[start] == b'c')
        && start + 1 < len
        && bytes[start + 1] == b'r'
    {
        start + 2
    } else {
        return None;
    };

    let mut j = prefix_end;
    while j < len && bytes[j] == b'#' {
        j += 1;
    }
    let hashes = j - prefix_end;
    if j < len && bytes[j] == b'"' {
        if hashes == 0 && j + 2 < len && bytes[j + 1] == b'"' && bytes[j + 2] == b'"' {
            return None;
        }
        return Some((j + 1, hashes));
    }
    None
}

/// Finds the exclusive byte end of a closing raw string delimiter (`"` followed by `hashes` `#`s).
/// Backslashes are literal inside raw strings and do not escape quotes.
fn find_closing_raw_double(line: &str, start: usize, hashes: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut j = start;
    while j < len {
        if bytes[j] == b'"' && j + 1 + hashes <= len {
            let mut matched = true;
            for k in 0..hashes {
                if bytes[j + 1 + k] != b'#' {
                    matched = false;
                    break;
                }
            }
            if matched {
                return Some(j + 1 + hashes);
            }
        }
        j += 1;
    }
    None
}

fn is_programming_keyword(token: &str) -> bool {
    matches!(
        token,
        // Core programming keywords across C/C++/Java/C#/Go/JS/TS/Python/Swift/Kotlin/etc.
        "fn"
            | "func"
            | "function"
            | "def"
            | "pub"
            | "public"
            | "private"
            | "protected"
            | "internal"
            | "let"
            | "const"
            | "var"
            | "mut"
            | "val"
            | "static"
            | "extern"
            | "readonly"
            | "final"
            | "volatile"
            | "inline"
            | "auto"
            | "class"
            | "struct"
            | "enum"
            | "union"
            | "trait"
            | "interface"
            | "impl"
            | "type"
            | "typedef"
            | "record"
            | "abstract"
            | "virtual"
            | "override"
            | "sealed"
            | "extends"
            | "implements"
            | "if"
            | "else"
            | "elif"
            | "for"
            | "while"
            | "loop"
            | "do"
            | "match"
            | "switch"
            | "case"
            | "default"
            | "break"
            | "continue"
            | "return"
            | "yield"
            | "goto"
            | "try"
            | "catch"
            | "except"
            | "finally"
            | "throw"
            | "throws"
            | "raise"
            | "import"
            | "export"
            | "from"
            | "as"
            | "use"
            | "using"
            | "mod"
            | "module"
            | "package"
            | "namespace"
            | "crate"
            | "async"
            | "await"
            | "defer"
            | "go"
            | "chan"
            | "select"
            | "new"
            | "delete"
            | "typeof"
            | "instanceof"
            | "sizeof"
            | "in"
            | "of"
            | "is"
            | "and"
            | "or"
            | "not"
            | "where"
            | "move"
            | "ref"
            | "dyn"
            | "unsafe"
            | "super"
            | "self"
            | "this"
            | "lambda"
            | "pass"
            | "with"
            | "global"
            | "nonlocal"
            | "del"
            | "assert"
            | "void"
            // Unambiguous lowercase SQL DDL/DML keywords
            | "create"
            | "table"
            | "join"
            | "insert"
            | "into"
            | "update"
            | "drop"
            | "alter"
            | "having"
            | "distinct"
            | "inner"
            | "outer"
            // Uppercase SQL keywords
            | "SELECT"
            | "FROM"
            | "WHERE"
            | "JOIN"
            | "INNER"
            | "LEFT"
            | "RIGHT"
            | "OUTER"
            | "FULL"
            | "CROSS"
            | "ON"
            | "CREATE"
            | "TABLE"
            | "ALTER"
            | "DROP"
            | "INSERT"
            | "INTO"
            | "VALUES"
            | "UPDATE"
            | "SET"
            | "DELETE"
            | "INDEX"
            | "VIEW"
            | "DATABASE"
            | "SCHEMA"
            | "PRIMARY"
            | "FOREIGN"
            | "KEY"
            | "REFERENCES"
            | "CONSTRAINT"
            | "UNIQUE"
            | "CHECK"
            | "DEFAULT"
            | "GROUP"
            | "ORDER"
            | "BY"
            | "HAVING"
            | "LIMIT"
            | "OFFSET"
            | "DISTINCT"
            | "UNION"
            | "ALL"
            | "AS"
            | "AND"
            | "OR"
            | "NOT"
            | "IN"
            | "IS"
            | "LIKE"
            | "ILIKE"
            | "BETWEEN"
            | "EXISTS"
            | "CASE"
            | "WHEN"
            | "THEN"
            | "ELSE"
            | "END"
            | "IF"
            | "WITH"
            | "RETURNING"
            | "ASC"
            | "DESC"
            | "BEGIN"
            | "COMMIT"
            | "ROLLBACK"
            | "TRANSACTION"
            | "GRANT"
            | "REVOKE"
            | "TRUNCATE"
            | "REPLACE"
            | "EXPLAIN"
            | "CASCADE"
            | "RESTRICT"
            | "TEMPORARY"
            | "TEMP"
            | "TRIGGER"
            | "PROCEDURE"
            | "FUNCTION"
    )
}

fn is_literal_word(token: &str) -> bool {
    matches!(
        token,
        "true" | "false" | "True" | "False" | "null" | "NULL" | "nil" | "None" | "undefined" | "NaN" | "Infinity"
    )
}

/// Fast, bounded, single-pass UTF-8-safe stateful lexical normalizer for grammar-element
/// importance rules across single and multi-line strings:
/// - Tracks cross-line triple-quoted strings (`"""..."""`, `'''...'''`), backtick template
///   literals (`` `...` ``), and raw strings (`r"..."`, `r#"..."#`, `br#"..."#`, `cr#"..."#`
///   with exact `#` delimiter count) via `state`.
/// - `ignore_strings`: replaces single-line and multi-line string segments with `<STR>`.
/// - `ignore_keywords`: removes recognized whole-word programming/SQL keywords along with
///   redundant separator whitespace so modifier/keyword-only edits become unimportant.
/// - `ignore_identifiers`: replaces non-keyword, non-literal identifier tokens with `<ID>`
///   so structural, numeric, boolean, and operator changes stand out.
pub fn normalize_grammar_elements_stateful(
    line: &str,
    state: &mut GrammarLexerState,
    ignore_strings: bool,
    ignore_keywords: bool,
    ignore_identifiers: bool,
) -> String {
    if (!ignore_strings && !ignore_keywords && !ignore_identifiers)
        || line.len() > MAX_GRAMMAR_NORM_LINE_BYTES
    {
        return line.to_string();
    }

    if line.is_empty() {
        return if state.active_string.is_some() && ignore_strings {
            "<STR_CONT>".to_string()
        } else {
            String::new()
        };
    }

    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0usize;
    let mut no_more_dquote = false;
    let mut no_more_squote = false;

    // 0. Continue an active multi-line string from a preceding line.
    if let Some(active) = state.active_string {
        let close_end = match active {
            ActiveMultilineString::TripleDouble => find_closing_triple_quote_utf8(line, 0, b'"'),
            ActiveMultilineString::TripleSingle => find_closing_triple_quote_utf8(line, 0, b'\''),
            ActiveMultilineString::Backtick => {
                find_closing_quote_utf8(line, 0, b'`').map(|pos| pos + 1)
            }
            ActiveMultilineString::RawDouble { hashes } => find_closing_raw_double(line, 0, hashes),
        };
        if let Some(end_pos) = close_end {
            if ignore_strings {
                out.push_str("<STR_CLOSE>");
            } else {
                out.push_str(&line[..end_pos]);
            }
            state.active_string = None;
            i = end_pos;
        } else {
            if ignore_strings {
                out.push_str("<STR_CONT>");
            } else {
                out.push_str(line);
            }
            return out;
        }
    }

    while i < len {
        let b = bytes[i];

        // 1a. Triple-quoted strings (`"""..."""`, `'''...'''`) — may span multiple lines.
        if (b == b'"' || b == b'\'') && i + 2 < len && bytes[i + 1] == b && bytes[i + 2] == b {
            let kind = if b == b'"' {
                ActiveMultilineString::TripleDouble
            } else {
                ActiveMultilineString::TripleSingle
            };
            if let Some(end_pos) = find_closing_triple_quote_utf8(line, i + 3, b) {
                if ignore_strings {
                    out.push_str("<STR>");
                } else {
                    out.push_str(&line[i..end_pos]);
                }
                i = end_pos;
            } else {
                if ignore_strings {
                    out.push_str("<STR_OPEN>");
                } else {
                    out.push_str(&line[i..]);
                }
                state.active_string = Some(kind);
                return out;
            }
            continue;
        }

        // 1b. Backtick template literals (`` `...` ``) — may span multiple lines.
        if b == b'`' {
            if let Some(close_pos) = find_closing_quote_utf8(line, i + 1, b'`') {
                if ignore_strings {
                    out.push_str("<STR>");
                } else {
                    out.push_str(&line[i..=close_pos]);
                }
                i = close_pos + 1;
            } else {
                if ignore_strings {
                    out.push_str("<STR_OPEN>");
                } else {
                    out.push_str(&line[i..]);
                }
                state.active_string = Some(ActiveMultilineString::Backtick);
                return out;
            }
            continue;
        }

        // 1c. Raw double-quoted strings (`r"..."`, `r#"..."#`, `br#"..."#`, `cr#"..."#`) — may span multiple lines.
        if let Some((content_start, hashes)) = match_raw_string_start(bytes, i) {
            if let Some(end_pos) = find_closing_raw_double(line, content_start, hashes) {
                if ignore_strings {
                    out.push_str("<STR>");
                } else {
                    out.push_str(&line[i..end_pos]);
                }
                i = end_pos;
            } else {
                if ignore_strings {
                    out.push_str("<STR_OPEN>");
                } else {
                    out.push_str(&line[i..]);
                }
                state.active_string = Some(ActiveMultilineString::RawDouble { hashes });
                return out;
            }
            continue;
        }

        // 1d. Single-line string literals (`"..."`, `'...'`), always lexed so inner tokens are not
        //     misclassified as keywords or identifiers when `ignore_strings` is false.
        if b == b'"' || b == b'\'' {
            let no_more = if b == b'"' {
                &mut no_more_dquote
            } else {
                &mut no_more_squote
            };
            if !*no_more {
                if let Some(close_pos) = find_closing_quote_utf8(line, i + 1, b) {
                    if ignore_strings {
                        out.push_str("<STR>");
                    } else {
                        out.push_str(&line[i..=close_pos]);
                    }
                    i = close_pos + 1;
                    continue;
                }
                *no_more = true;
            }
            out.push(b as char);
            i += 1;
            continue;
        }

        // 2. Numeric literals (including hex/binary/octal prefixes and type suffixes like `0xFF`, `42u64`)
        //    emitted verbatim so suffixes/hex digits are never misclassified as identifiers.
        if b.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            out.push_str(&line[start..i]);
            continue;
        }

        // 3. Whole-word identifier / keyword tokens (ASCII or Unicode alphabetic + `_`).
        let is_ident_start = if b < 0x80 {
            b.is_ascii_alphabetic() || b == b'_'
        } else {
            line[i..].chars().next().is_some_and(char::is_alphabetic)
        };
        if is_ident_start {
            let start = i;
            let mut end = start;
            for (rel, ch) in line[start..].char_indices() {
                if ch.is_alphanumeric() || ch == '_' {
                    end = start + rel + ch.len_utf8();
                } else {
                    break;
                }
            }
            let token = &line[start..end];
            i = end;

            if is_programming_keyword(token) {
                if ignore_keywords {
                    let ws_start = i;
                    while i < len && (bytes[i] == b' ' || bytes[i] == b'\t') {
                        i += 1;
                    }
                    // If the keyword sat at end-of-line after separating spaces, trim those spaces
                    // while preserving pure leading indentation.
                    if i == len && i == ws_start && out.bytes().any(|c| c != b' ' && c != b'\t') {
                        while out.ends_with(' ') || out.ends_with('\t') {
                            out.pop();
                        }
                    }
                } else {
                    out.push_str(token);
                }
            } else if is_literal_word(token) {
                out.push_str(token);
            } else if ignore_identifiers {
                out.push_str("<ID>");
            } else {
                out.push_str(token);
            }
            continue;
        }

        // 4. Operators, whitespace, punctuation, and non-alphabetic Unicode characters verbatim.
        if b < 0x80 {
            out.push(b as char);
            i += 1;
        } else if let Some(ch) = line[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    out
}

/// Fast, bounded, single-pass UTF-8-safe lexical normalizer for grammar-element importance rules:
/// - `ignore_strings`: replaces `"..."`, `'...'`, `"""..."""`, `'''...'''`, `` `...` ``, and
///   raw string literals (`r#"..."#`) with `<STR>`.
/// - `ignore_keywords`: removes recognized whole-word programming/SQL keywords along with
///   redundant separator whitespace so modifier/keyword-only edits become unimportant.
/// - `ignore_identifiers`: replaces non-keyword, non-literal identifier tokens with `<ID>`
///   so structural, numeric, boolean, and operator changes stand out.
///
/// Thin stateless wrapper around [`normalize_grammar_elements_stateful`].
pub fn normalize_grammar_elements(
    line: &str,
    ignore_strings: bool,
    ignore_keywords: bool,
    ignore_identifiers: bool,
) -> String {
    let mut state = GrammarLexerState::default();
    normalize_grammar_elements_stateful(
        line,
        &mut state,
        ignore_strings,
        ignore_keywords,
        ignore_identifiers,
    )
}

/// Normalizes and merges 1-based inclusive character column ranges `(start, end)` into
/// sorted, non-overlapping ranges.
fn merge_column_ranges(ranges: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut cleaned: Vec<(usize, usize)> = ranges
        .iter()
        .filter_map(|&(a, b)| {
            if b == 0 && a == 0 {
                return None;
            }
            let (lo, hi) = if a == 0 {
                (1, b)
            } else if b == 0 {
                return None;
            } else if a <= b {
                (a, b)
            } else {
                (b, a)
            };
            Some((lo, hi))
        })
        .collect();
    if cleaned.is_empty() {
        return cleaned;
    }
    cleaned.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(cleaned.len());
    for (lo, hi) in cleaned {
        if let Some(last) = merged.last_mut() {
            if lo <= last.1.saturating_add(1) {
                if hi > last.1 {
                    last.1 = hi;
                }
                continue;
            }
        }
        merged.push((lo, hi));
    }
    merged
}

/// Strips 1-based inclusive character column ranges from a line.
fn strip_column_ranges(line: &str, ranges: &[(usize, usize)]) -> String {
    if ranges.is_empty() || line.is_empty() {
        return line.to_string();
    }
    let mut out = String::with_capacity(line.len());
    let mut range_idx = 0usize;
    for (idx, ch) in line.chars().enumerate() {
        let col = idx + 1;
        while range_idx < ranges.len() && col > ranges[range_idx].1 {
            range_idx += 1;
        }
        if range_idx < ranges.len() && col >= ranges[range_idx].0 && col <= ranges[range_idx].1 {
            continue;
        }
        out.push(ch);
    }
    out
}

enum DelimiterMatcher {
    Literal(String),
    Regex(Regex),
}

impl DelimiterMatcher {
    fn compile(pattern: &str, case_insensitive: bool) -> Option<Self> {
        if pattern.is_empty() || pattern.len() > MAX_USER_REGEX_LEN {
            return None;
        }
        if !case_insensitive {
            return Some(Self::Literal(pattern.to_string()));
        }
        let re = RegexBuilder::new(&regex::escape(pattern))
            .case_insensitive(true)
            .size_limit(USER_REGEX_SIZE_LIMIT)
            .dfa_size_limit(USER_REGEX_SIZE_LIMIT)
            .nest_limit(64)
            .build()
            .ok()?;
        Some(Self::Regex(re))
    }

    fn find(&self, haystack: &str) -> Option<(usize, usize)> {
        match self {
            Self::Literal(lit) => haystack.find(lit.as_str()).map(|s| (s, s + lit.len())),
            Self::Regex(re) => re.find(haystack).map(|m| (m.start(), m.end())),
        }
    }
}

struct CompiledDelimitedRule {
    start: DelimiterMatcher,
    end: Option<DelimiterMatcher>,
    multiline: bool,
}

fn compile_delimited_rules(rules: &[DelimitedIgnoreRule]) -> Vec<CompiledDelimitedRule> {
    rules
        .iter()
        .filter(|r| !r.start.is_empty() && r.start.len() <= MAX_USER_REGEX_LEN)
        .take(MAX_USER_REGEXES)
        .filter_map(|r| {
            let start = DelimiterMatcher::compile(&r.start, r.case_insensitive)?;
            let end = if r.end.is_empty() {
                None
            } else {
                Some(DelimiterMatcher::compile(&r.end, r.case_insensitive)?)
            };
            Some(CompiledDelimitedRule {
                start,
                end,
                multiline: r.multiline,
            })
        })
        .collect()
}

/// Strips delimited spans from a single line, maintaining active multiline delimiter state.
/// Returns `(stripped_line, delimited_only)` where `delimited_only` is true when at least
/// one delimited rule matched on this line and no non-whitespace content remained outside it.
fn strip_delimited_stateful(
    line: &str,
    rules: &[CompiledDelimitedRule],
    active_rule: &mut Option<usize>,
) -> (String, bool) {
    if rules.is_empty() {
        return (line.to_string(), false);
    }
    let mut out = String::with_capacity(line.len());
    let mut pos = 0usize;
    let mut had_delimited = false;

    while pos <= line.len() {
        if let Some(rule_idx) = *active_rule {
            had_delimited = true;
            let rule = &rules[rule_idx];
            if let Some(ref end_matcher) = rule.end {
                if let Some((_, rel_end)) = end_matcher.find(&line[pos..]) {
                    pos += rel_end;
                    *active_rule = None;
                    if pos >= line.len() {
                        break;
                    }
                    continue;
                }
            } else {
                *active_rule = None;
            }
            // Rest of line belongs to the active multiline delimited block.
            break;
        }

        if pos >= line.len() {
            break;
        }

        let tail = &line[pos..];
        let mut earliest: Option<(usize, usize, usize)> = None;
        for (idx, rule) in rules.iter().enumerate() {
            if let Some((rel_start, rel_end)) = rule.start.find(tail) {
                let better = match earliest {
                    None => true,
                    Some((_, best_start, _)) => rel_start < best_start,
                };
                if better {
                    earliest = Some((idx, rel_start, rel_end));
                    if rel_start == 0 {
                        break;
                    }
                }
            }
        }

        let Some((rule_idx, rel_start, rel_end)) = earliest else {
            out.push_str(tail);
            break;
        };

        let rule = &rules[rule_idx];
        let after_start = pos + rel_end;

        match rule.end {
            None => {
                // Empty end delimiter strips to end of current line.
                out.push_str(&line[pos..pos + rel_start]);
                had_delimited = true;
                break;
            }
            Some(ref end_matcher) => {
                if let Some((_, end_rel_end)) = end_matcher.find(&line[after_start..]) {
                    out.push_str(&line[pos..pos + rel_start]);
                    had_delimited = true;
                    pos = after_start + end_rel_end;
                } else if rule.multiline {
                    out.push_str(&line[pos..pos + rel_start]);
                    had_delimited = true;
                    *active_rule = Some(rule_idx);
                    break;
                } else {
                    // Single-line rule with no closing delimiter on this line: keep unstripped.
                    out.push_str(&line[pos..]);
                    break;
                }
            }
        }
    }

    let delimited_only = had_delimited && out.trim().is_empty();
    (out, delimited_only)
}

struct NormalizeContext<'a> {
    opts: &'a TextDiffOptions,
    regexes: &'a [Regex],
    column_ranges: &'a [(usize, usize)],
    delimited_rules: &'a [CompiledDelimitedRule],
}

#[derive(Default)]
struct NormalizeState {
    in_block_comment: bool,
    active_delimited: Option<usize>,
    grammar: GrammarLexerState,
}

fn normalize_line_for_compare<'a>(
    line: &'a str,
    ctx: &NormalizeContext<'_>,
    state: &mut NormalizeState,
) -> (Cow<'a, str>, bool) {
    let opts = ctx.opts;
    let base: &'a str = if opts.ignore_line_endings {
        line.trim_end_matches('\r')
    } else {
        line
    };

    // Zero-allocation fast path when no text normalization rules are active (the default).
    if !opts.ignore_comments
        && !opts.ignore_numbers
        && !opts.ignore_strings
        && !opts.ignore_keywords
        && !opts.ignore_identifiers
        && ctx.regexes.is_empty()
        && ctx.column_ranges.is_empty()
        && ctx.delimited_rules.is_empty()
        && !opts.ignore_blank_lines
        && opts.whitespace == WhitespaceRule::Exact
        && !opts.ignore_case
    {
        return (Cow::Borrowed(base), false);
    }

    let mut s = if !ctx.column_ranges.is_empty() {
        strip_column_ranges(base, ctx.column_ranges)
    } else {
        base.to_string()
    };

    let delimited_only = if !ctx.delimited_rules.is_empty() {
        let (stripped, only) =
            strip_delimited_stateful(&s, ctx.delimited_rules, &mut state.active_delimited);
        s = stripped;
        only
    } else {
        false
    };

    if opts.ignore_comments {
        s = strip_simple_comments_stateful(&s, &mut state.in_block_comment);
    }

    let started_in_multiline_string = state.grammar.is_in_multiline_string();
    if opts.ignore_strings || opts.ignore_keywords || opts.ignore_identifiers {
        s = normalize_grammar_elements_stateful(
            &s,
            &mut state.grammar,
            opts.ignore_strings,
            opts.ignore_keywords,
            opts.ignore_identifiers,
        );
    }
    let string_interior_only =
        opts.ignore_strings && started_in_multiline_string && state.grammar.is_in_multiline_string();
    let ignorable_span_only = delimited_only || string_interior_only;

    if opts.ignore_numbers {
        s = normalize_numbers(&s);
    }

    for re in ctx.regexes {
        s = re.replace_all(&s, "").into_owned();
    }

    if opts.ignore_blank_lines && s.trim().is_empty() {
        return (Cow::Borrowed(""), ignorable_span_only);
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

    (Cow::Owned(s), ignorable_span_only)
}

fn classify_invisible_or_homoglyph(ch: char) -> Option<&'static str> {
    match ch {
        // Zero-width, BOM, soft hyphen, bidi controls
        '\u{200B}' => Some("ZWSP"),
        '\u{200C}' => Some("ZWNJ"),
        '\u{200D}' => Some("ZWJ"),
        '\u{FEFF}' => Some("BOM"),
        '\u{00AD}' => Some("SHY"),
        '\u{2060}' => Some("WJ"),
        '\u{200E}' => Some("LRM"),
        '\u{200F}' => Some("RLM"),
        '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' => Some("BIDI"),
        // Whitespace & EOL & control characters
        '\u{00A0}' => Some("NBSP"),
        '\t' => Some("TAB"),
        '\r' => Some("CR"),
        '\n' => Some("LF"),
        '\u{000B}' => Some("VT"),
        '\u{000C}' => Some("FF"),
        '\u{0000}' => Some("NUL"),
        '\u{2000}'..='\u{200A}' | '\u{202F}' | '\u{205F}' => Some("UNICODE-SPACE"),
        // Full-width spaces, quotes, and full-width ASCII lookalikes
        '\u{3000}' => Some("FW-SPACE"),
        '\u{FF02}' | '\u{201C}' | '\u{201D}' => Some("FW-DQUOTE"),
        '\u{FF07}' | '\u{2018}' | '\u{2019}' => Some("FW-SQUOTE"),
        '\u{FF01}'..='\u{FF5E}' => Some("FULLWIDTH"),
        // Cyrillic Latin-lookalike homoglyphs (lowercase & uppercase)
        '\u{0430}' => Some("HOMOGLYPH:CYRILLIC-a"),
        '\u{0435}' => Some("HOMOGLYPH:CYRILLIC-e"),
        '\u{043E}' => Some("HOMOGLYPH:CYRILLIC-o"),
        '\u{0440}' => Some("HOMOGLYPH:CYRILLIC-p"),
        '\u{0441}' => Some("HOMOGLYPH:CYRILLIC-c"),
        '\u{0443}' => Some("HOMOGLYPH:CYRILLIC-y"),
        '\u{0445}' => Some("HOMOGLYPH:CYRILLIC-x"),
        '\u{0456}' => Some("HOMOGLYPH:CYRILLIC-i"),
        '\u{0458}' => Some("HOMOGLYPH:CYRILLIC-j"),
        '\u{0455}' => Some("HOMOGLYPH:CYRILLIC-s"),
        '\u{04BB}' => Some("HOMOGLYPH:CYRILLIC-h"),
        '\u{0410}' => Some("HOMOGLYPH:CYRILLIC-A"),
        '\u{0412}' => Some("HOMOGLYPH:CYRILLIC-B"),
        '\u{0415}' => Some("HOMOGLYPH:CYRILLIC-E"),
        '\u{041A}' => Some("HOMOGLYPH:CYRILLIC-K"),
        '\u{041C}' => Some("HOMOGLYPH:CYRILLIC-M"),
        '\u{041D}' => Some("HOMOGLYPH:CYRILLIC-H"),
        '\u{041E}' => Some("HOMOGLYPH:CYRILLIC-O"),
        '\u{0420}' => Some("HOMOGLYPH:CYRILLIC-P"),
        '\u{0421}' => Some("HOMOGLYPH:CYRILLIC-C"),
        '\u{0422}' => Some("HOMOGLYPH:CYRILLIC-T"),
        '\u{0425}' => Some("HOMOGLYPH:CYRILLIC-X"),
        '\u{0406}' => Some("HOMOGLYPH:CYRILLIC-I"),
        '\u{0408}' => Some("HOMOGLYPH:CYRILLIC-J"),
        '\u{0405}' => Some("HOMOGLYPH:CYRILLIC-S"),
        // Greek Latin-lookalike homoglyphs (uppercase & lowercase)
        '\u{0391}' => Some("HOMOGLYPH:GREEK-A"),
        '\u{0392}' => Some("HOMOGLYPH:GREEK-B"),
        '\u{0395}' => Some("HOMOGLYPH:GREEK-E"),
        '\u{0396}' => Some("HOMOGLYPH:GREEK-Z"),
        '\u{0397}' => Some("HOMOGLYPH:GREEK-H"),
        '\u{0399}' => Some("HOMOGLYPH:GREEK-I"),
        '\u{039A}' => Some("HOMOGLYPH:GREEK-K"),
        '\u{039C}' => Some("HOMOGLYPH:GREEK-M"),
        '\u{039D}' => Some("HOMOGLYPH:GREEK-N"),
        '\u{039F}' => Some("HOMOGLYPH:GREEK-O"),
        '\u{03A1}' => Some("HOMOGLYPH:GREEK-P"),
        '\u{03A4}' => Some("HOMOGLYPH:GREEK-T"),
        '\u{03A5}' => Some("HOMOGLYPH:GREEK-Y"),
        '\u{03A7}' => Some("HOMOGLYPH:GREEK-X"),
        '\u{03BF}' => Some("HOMOGLYPH:GREEK-o"),
        '\u{03B1}' => Some("HOMOGLYPH:GREEK-a"),
        '\u{03BD}' => Some("HOMOGLYPH:GREEK-v"),
        '\u{03C1}' => Some("HOMOGLYPH:GREEK-p"),
        '\u{03C7}' => Some("HOMOGLYPH:GREEK-x"),
        '\u{03B9}' => Some("HOMOGLYPH:GREEK-i"),
        '\u{03BA}' => Some("HOMOGLYPH:GREEK-k"),
        _ if ch.is_control() => Some("CTRL"),
        _ => None,
    }
}

fn format_char_utf8_hex(ch: char) -> String {
    let mut buf = [0u8; 4];
    let bytes = ch.encode_utf8(&mut buf).as_bytes();
    let mut out = String::with_capacity(bytes.len() * 3);
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02X}");
    }
    out
}

fn make_detail_char(ch: Option<char>, changed: bool) -> LineDetailChar {
    match ch {
        Some(c) => LineDetailChar {
            ch: Some(c.to_string()),
            codepoint: Some(u32::from(c)),
            utf8_hex: format_char_utf8_hex(c),
            changed,
            invisible_tag: classify_invisible_or_homoglyph(c).map(str::to_string),
        },
        None => LineDetailChar {
            ch: None,
            codepoint: None,
            utf8_hex: String::new(),
            changed,
            invisible_tag: None,
        },
    }
}

fn make_detail_byte(byte: Option<u8>, changed: bool) -> LineDetailByte {
    match byte {
        Some(b) => {
            let ascii = if b.is_ascii_graphic() || b == b' ' {
                (b as char).to_string()
            } else {
                ".".to_string()
            };
            LineDetailByte {
                byte: Some(b),
                hex: format!("{b:02X}"),
                ascii,
                changed,
            }
        }
        None => LineDetailByte {
            byte: None,
            hex: String::new(),
            ascii: String::new(),
            changed,
        },
    }
}

fn detect_trailing_eol_label(line: &str) -> &'static str {
    if line.ends_with("\r\n") {
        "CRLF"
    } else if line.ends_with('\n') {
        "LF"
    } else if line.ends_with('\r') {
        "CR"
    } else {
        "NONE"
    }
}

fn collect_invisible_warnings(left: &str, right: &str) -> Vec<String> {
    let mut warnings: Vec<String> = Vec::new();

    let left_eol = detect_trailing_eol_label(left);
    let right_eol = detect_trailing_eol_label(right);
    if left_eol != right_eol {
        warnings.push(format!(
            "Line ending differs: left={left_eol}, right={right_eol}"
        ));
    }

    let mut left_zw = Vec::new();
    let mut right_zw = Vec::new();
    let mut left_nbsp = Vec::new();
    let mut right_nbsp = Vec::new();
    let mut left_fw = Vec::new();
    let mut right_fw = Vec::new();
    let mut left_homo = Vec::new();
    let mut right_homo = Vec::new();
    let mut left_tabs = 0usize;
    let mut right_tabs = 0usize;

    let scan = |s: &str,
                zw: &mut Vec<String>,
                nbsp: &mut Vec<String>,
                fw: &mut Vec<String>,
                homo: &mut Vec<String>,
                tabs: &mut usize| {
        for ch in s.chars() {
            if ch == '\t' {
                *tabs += 1;
                continue;
            }
            if let Some(tag) = classify_invisible_or_homoglyph(ch) {
                let desc = format!("{tag} U+{:04X}", u32::from(ch));
                if matches!(
                    tag,
                    "ZWSP" | "ZWNJ" | "ZWJ" | "BOM" | "SHY" | "WJ" | "LRM" | "RLM" | "BIDI"
                ) {
                    if !zw.contains(&desc) {
                        zw.push(desc);
                    }
                } else if matches!(tag, "NBSP" | "UNICODE-SPACE" | "FW-SPACE") {
                    if !nbsp.contains(&desc) {
                        nbsp.push(desc);
                    }
                } else if matches!(tag, "FW-DQUOTE" | "FW-SQUOTE" | "FULLWIDTH") {
                    if !fw.contains(&desc) {
                        fw.push(desc);
                    }
                } else if tag.starts_with("HOMOGLYPH:") && !homo.contains(&desc) {
                    homo.push(desc);
                }
            }
        }
    };

    scan(
        left,
        &mut left_zw,
        &mut left_nbsp,
        &mut left_fw,
        &mut left_homo,
        &mut left_tabs,
    );
    scan(
        right,
        &mut right_zw,
        &mut right_nbsp,
        &mut right_fw,
        &mut right_homo,
        &mut right_tabs,
    );

    if left_tabs != right_tabs {
        warnings.push(format!(
            "Tab count differs: left={left_tabs}, right={right_tabs}"
        ));
    }
    if !left_zw.is_empty() || !right_zw.is_empty() {
        warnings.push(format!(
            "Zero-width/invisible characters detected: left=[{}], right=[{}]",
            left_zw.join(", "),
            right_zw.join(", ")
        ));
    }
    if !left_nbsp.is_empty() || !right_nbsp.is_empty() {
        warnings.push(format!(
            "Special/non-breaking spaces detected: left=[{}], right=[{}]",
            left_nbsp.join(", "),
            right_nbsp.join(", ")
        ));
    }
    if !left_fw.is_empty() || !right_fw.is_empty() {
        warnings.push(format!(
            "Full-width characters/quotes detected: left=[{}], right=[{}]",
            left_fw.join(", "),
            right_fw.join(", ")
        ));
    }
    if !left_homo.is_empty() || !right_homo.is_empty() {
        warnings.push(format!(
            "Latin-lookalike homoglyphs detected: left=[{}], right=[{}]",
            left_homo.join(", "),
            right_homo.join(", ")
        ));
    }

    warnings
}

/// Computes dual-row character alignment and UTF-8 hex byte alignment for the
/// bottom "Line Details" inspector, flagging invisible, full-width, EOL, and
/// Cyrillic/Greek homoglyph characters.
pub fn compute_line_detail_alignment(left: &str, right: &str) -> LineDetailAlignment {
    let left_vec: Vec<char> = left.chars().collect();
    let right_vec: Vec<char> = right.chars().collect();

    let mut left_chars: Vec<LineDetailChar> =
        Vec::with_capacity(left_vec.len().max(right_vec.len()));
    let mut right_chars: Vec<LineDetailChar> =
        Vec::with_capacity(left_vec.len().max(right_vec.len()));

    if left_vec.len() <= MAX_LINE_DETAIL_CHARS && right_vec.len() <= MAX_LINE_DETAIL_CHARS {
        let ops = capture_diff_slices_deadline(
            Algorithm::Myers,
            &left_vec,
            &right_vec,
            Some(Instant::now() + SINGLE_INLINE_TIMEOUT),
        );
        for op in ops {
            match op {
                DiffOp::Equal {
                    old_index,
                    new_index,
                    len,
                } => {
                    for k in 0..len {
                        left_chars.push(make_detail_char(Some(left_vec[old_index + k]), false));
                        right_chars.push(make_detail_char(Some(right_vec[new_index + k]), false));
                    }
                }
                DiffOp::Delete {
                    old_index,
                    old_len,
                    ..
                } => {
                    for k in 0..old_len {
                        left_chars.push(make_detail_char(Some(left_vec[old_index + k]), true));
                        right_chars.push(make_detail_char(None, true));
                    }
                }
                DiffOp::Insert {
                    new_index,
                    new_len,
                    ..
                } => {
                    for k in 0..new_len {
                        left_chars.push(make_detail_char(None, true));
                        right_chars.push(make_detail_char(Some(right_vec[new_index + k]), true));
                    }
                }
                DiffOp::Replace {
                    old_index,
                    old_len,
                    new_index,
                    new_len,
                } => {
                    let span = old_len.max(new_len);
                    for k in 0..span {
                        let lc = (k < old_len).then(|| left_vec[old_index + k]);
                        let rc = (k < new_len).then(|| right_vec[new_index + k]);
                        left_chars.push(make_detail_char(lc, true));
                        right_chars.push(make_detail_char(rc, true));
                    }
                }
            }
        }
    } else {
        let limit = left_vec
            .len()
            .max(right_vec.len())
            .min(MAX_LINE_DETAIL_CHARS * 4);
        for k in 0..limit {
            let lc = left_vec.get(k).copied();
            let rc = right_vec.get(k).copied();
            let changed = lc != rc;
            left_chars.push(make_detail_char(lc, changed));
            right_chars.push(make_detail_char(rc, changed));
        }
    }

    let left_bytes = left.as_bytes();
    let right_bytes = right.as_bytes();
    let mut left_hex_bytes: Vec<LineDetailByte> =
        Vec::with_capacity(left_bytes.len().max(right_bytes.len()));
    let mut right_hex_bytes: Vec<LineDetailByte> =
        Vec::with_capacity(left_bytes.len().max(right_bytes.len()));

    if left_bytes.len() <= MAX_LINE_DETAIL_BYTES && right_bytes.len() <= MAX_LINE_DETAIL_BYTES {
        let bops = capture_diff_slices_deadline(
            Algorithm::Myers,
            left_bytes,
            right_bytes,
            Some(Instant::now() + SINGLE_INLINE_TIMEOUT),
        );
        for op in bops {
            match op {
                DiffOp::Equal {
                    old_index,
                    new_index,
                    len,
                } => {
                    for k in 0..len {
                        left_hex_bytes
                            .push(make_detail_byte(Some(left_bytes[old_index + k]), false));
                        right_hex_bytes
                            .push(make_detail_byte(Some(right_bytes[new_index + k]), false));
                    }
                }
                DiffOp::Delete {
                    old_index,
                    old_len,
                    ..
                } => {
                    for k in 0..old_len {
                        left_hex_bytes
                            .push(make_detail_byte(Some(left_bytes[old_index + k]), true));
                        right_hex_bytes.push(make_detail_byte(None, true));
                    }
                }
                DiffOp::Insert {
                    new_index,
                    new_len,
                    ..
                } => {
                    for k in 0..new_len {
                        left_hex_bytes.push(make_detail_byte(None, true));
                        right_hex_bytes
                            .push(make_detail_byte(Some(right_bytes[new_index + k]), true));
                    }
                }
                DiffOp::Replace {
                    old_index,
                    old_len,
                    new_index,
                    new_len,
                } => {
                    let span = old_len.max(new_len);
                    for k in 0..span {
                        let lb = (k < old_len).then(|| left_bytes[old_index + k]);
                        let rb = (k < new_len).then(|| right_bytes[new_index + k]);
                        left_hex_bytes.push(make_detail_byte(lb, true));
                        right_hex_bytes.push(make_detail_byte(rb, true));
                    }
                }
            }
        }
    } else {
        let limit = left_bytes
            .len()
            .max(right_bytes.len())
            .min(MAX_LINE_DETAIL_BYTES * 2);
        for k in 0..limit {
            let lb = left_bytes.get(k).copied();
            let rb = right_bytes.get(k).copied();
            let changed = lb != rb;
            left_hex_bytes.push(make_detail_byte(lb, changed));
            right_hex_bytes.push(make_detail_byte(rb, changed));
        }
    }

    let invisible_warnings = collect_invisible_warnings(left, right);

    LineDetailAlignment {
        left_chars,
        right_chars,
        left_hex_bytes,
        right_hex_bytes,
        invisible_warnings,
    }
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

fn apply_manual_line_ignores(
    rows: &mut [AlignedDiffRow],
    hunks: &mut Vec<DiffHunkSummary>,
    stats: &mut TextDiffStats,
    ignored_left_lines: &[usize],
    ignored_right_lines: &[usize],
) {
    if ignored_left_lines.is_empty() && ignored_right_lines.is_empty() {
        return;
    }
    let ignored_left: HashSet<usize> = ignored_left_lines.iter().copied().collect();
    let ignored_right: HashSet<usize> = ignored_right_lines.iter().copied().collect();

    let mut any_downgraded = false;
    for row in rows.iter_mut() {
        let should_ignore = match row.kind {
            DiffRowKind::Changed => {
                let l_ok = row.left_line_no.is_none_or(|n| ignored_left.contains(&n));
                let r_ok = row.right_line_no.is_none_or(|n| ignored_right.contains(&n));
                (row.left_line_no.is_some() || row.right_line_no.is_some()) && l_ok && r_ok
            }
            DiffRowKind::LeftOnly => row.left_line_no.is_some_and(|n| ignored_left.contains(&n)),
            DiffRowKind::RightOnly => row
                .right_line_no
                .is_some_and(|n| ignored_right.contains(&n)),
            DiffRowKind::Equal | DiffRowKind::Unimportant => false,
        };
        if should_ignore {
            row.kind = DiffRowKind::Unimportant;
            row.hunk_id = None;
            row.left_spans = None;
            row.right_spans = None;
            row.manually_ignored = true;
            any_downgraded = true;
        }
    }

    if !any_downgraded {
        return;
    }

    let mut new_hunks: Vec<DiffHunkSummary> = Vec::new();
    let mut i = 0usize;
    let mut last_left_line = 0usize;
    let mut last_right_line = 0usize;

    while i < rows.len() {
        let row_hunk = rows[i].hunk_id;
        let is_diff = matches!(
            rows[i].kind,
            DiffRowKind::Changed | DiffRowKind::LeftOnly | DiffRowKind::RightOnly
        );
        if !is_diff {
            if let Some(l) = rows[i].left_line_no {
                last_left_line = l;
            }
            if let Some(r) = rows[i].right_line_no {
                last_right_line = r;
            }
            rows[i].hunk_id = None;
            i += 1;
            continue;
        }

        let start = i;
        let mut left_start: Option<usize> = None;
        let mut left_count = 0usize;
        let mut right_start: Option<usize> = None;
        let mut right_count = 0usize;

        while i < rows.len()
            && rows[i].hunk_id == row_hunk
            && matches!(
                rows[i].kind,
                DiffRowKind::Changed | DiffRowKind::LeftOnly | DiffRowKind::RightOnly
            )
        {
            if let Some(l) = rows[i].left_line_no {
                if left_start.is_none() {
                    left_start = Some(l);
                }
                left_count += 1;
                last_left_line = l;
            }
            if let Some(r) = rows[i].right_line_no {
                if right_start.is_none() {
                    right_start = Some(r);
                }
                right_count += 1;
                last_right_line = r;
            }
            i += 1;
        }

        let end = i - 1;
        let new_id = new_hunks.len();
        for r in &mut rows[start..=end] {
            r.hunk_id = Some(new_id);
        }
        let kind = match (left_count > 0, right_count > 0) {
            (true, true) => DiffRowKind::Changed,
            (true, false) => DiffRowKind::LeftOnly,
            (false, true) => DiffRowKind::RightOnly,
            (false, false) => DiffRowKind::Changed,
        };
        new_hunks.push(DiffHunkSummary {
            id: new_id,
            start_row: start,
            end_row: end,
            left_start_line: left_start.unwrap_or(last_left_line + 1),
            left_line_count: left_count,
            right_start_line: right_start.unwrap_or(last_right_line + 1),
            right_line_count: right_count,
            kind,
            moved_id: None,
        });
    }

    *hunks = new_hunks;

    stats.same_lines = 0;
    stats.unimportant_lines = 0;
    stats.changed_lines = 0;
    stats.left_only_lines = 0;
    stats.right_only_lines = 0;
    for row in rows.iter() {
        match row.kind {
            DiffRowKind::Equal => stats.same_lines += 1,
            DiffRowKind::Unimportant => stats.unimportant_lines += 1,
            DiffRowKind::Changed => stats.changed_lines += 1,
            DiffRowKind::LeftOnly => stats.left_only_lines += 1,
            DiffRowKind::RightOnly => stats.right_only_lines += 1,
        }
    }
    stats.total_rows = rows.len();
    stats.total_hunks = hunks.len();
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
    let merged_columns = merge_column_ranges(&options.ignore_columns);
    let compiled_delimited = compile_delimited_rules(&options.ignore_delimited);
    let norm_ctx = NormalizeContext {
        opts: options,
        regexes: &compiled_regexes,
        column_ranges: &merged_columns,
        delimited_rules: &compiled_delimited,
    };

    let mut left_state = NormalizeState::default();
    let mut left_keys: Vec<Cow<'_, str>> = Vec::with_capacity(left_raw.len());
    let mut left_delimited_only: Vec<bool> = Vec::with_capacity(left_raw.len());
    for l in &left_raw {
        let (key, delim_only) = normalize_line_for_compare(l, &norm_ctx, &mut left_state);
        left_keys.push(key);
        left_delimited_only.push(delim_only);
    }

    let mut right_state = NormalizeState::default();
    let mut right_keys: Vec<Cow<'_, str>> = Vec::with_capacity(right_raw.len());
    let mut right_delimited_only: Vec<bool> = Vec::with_capacity(right_raw.len());
    for r in &right_raw {
        let (key, delim_only) = normalize_line_for_compare(r, &norm_ctx, &mut right_state);
        right_keys.push(key);
        right_delimited_only.push(delim_only);
    }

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
                                let mut dummy_state = NormalizeState::default();
                                normalize_line_for_compare(
                                    &replaced_raw,
                                    &norm_ctx,
                                    &mut dummy_state,
                                )
                                .0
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

    let has_ignorable_span_rules = !compiled_delimited.is_empty() || options.ignore_strings;
    let has_peelable_rules = options.ignore_blank_lines || has_ignorable_span_rules;
    let is_ignorable_left = |i: usize| -> bool {
        left_delimited_only[i] || (options.ignore_blank_lines && left_raw[i].trim().is_empty())
    };
    let is_ignorable_right = |i: usize| -> bool {
        right_delimited_only[i] || (options.ignore_blank_lines && right_raw[i].trim().is_empty())
    };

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
                        manually_ignored: false,
                    });
                }
            }
            similar::DiffOp::Delete {
                old_index,
                old_len,
                new_index,
            } => {
                let all_ignorable = (old_index..old_index + old_len).all(&is_ignorable_left);
                if all_ignorable {
                    for offset in 0..old_len {
                        let li = old_index + offset;
                        stats.unimportant_lines += 1;
                        rows.push(AlignedDiffRow {
                            row_index: rows.len(),
                            kind: DiffRowKind::Unimportant,
                            hunk_id: None,
                            left_line_no: Some(li + 1),
                            right_line_no: None,
                            left_text: Some(clean_cr(left_raw[li])),
                            right_text: None,
                            left_spans: None,
                            right_spans: None,
                            left_moved_id: None,
                            right_moved_id: None,
                            manually_ignored: false,
                        });
                    }
                    continue;
                }

                let mut l_start = old_index;
                let mut l_end = old_index + old_len;
                if has_ignorable_span_rules {
                    while l_start < l_end && left_delimited_only[l_start] {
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
                            manually_ignored: false,
                        });
                        l_start += 1;
                    }
                    while l_end > l_start && left_delimited_only[l_end - 1] {
                        l_end -= 1;
                    }
                }

                let core_len = l_end - l_start;
                if core_len > 0 {
                    let id = hunks.len();
                    hunks.push(DiffHunkSummary {
                        id,
                        start_row: rows.len(),
                        end_row: rows.len() + core_len - 1,
                        left_start_line: l_start + 1,
                        left_line_count: core_len,
                        right_start_line: new_index + 1,
                        right_line_count: 0,
                        kind: DiffRowKind::LeftOnly,
                        moved_id: None,
                    });
                    for (li, line) in left_raw.iter().enumerate().take(l_end).skip(l_start) {
                        stats.left_only_lines += 1;
                        rows.push(AlignedDiffRow {
                            row_index: rows.len(),
                            kind: DiffRowKind::LeftOnly,
                            hunk_id: Some(id),
                            left_line_no: Some(li + 1),
                            right_line_no: None,
                            left_text: Some(clean_cr(line)),
                            right_text: None,
                            left_spans: None,
                            right_spans: None,
                            left_moved_id: None,
                            right_moved_id: None,
                            manually_ignored: false,
                        });
                    }
                }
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
                        manually_ignored: false,
                    });
                }
            }
            similar::DiffOp::Insert {
                old_index,
                new_index,
                new_len,
            } => {
                let all_ignorable = (new_index..new_index + new_len).all(&is_ignorable_right);
                if all_ignorable {
                    for offset in 0..new_len {
                        let ri = new_index + offset;
                        stats.unimportant_lines += 1;
                        rows.push(AlignedDiffRow {
                            row_index: rows.len(),
                            kind: DiffRowKind::Unimportant,
                            hunk_id: None,
                            left_line_no: None,
                            right_line_no: Some(ri + 1),
                            left_text: None,
                            right_text: Some(clean_cr(right_raw[ri])),
                            left_spans: None,
                            right_spans: None,
                            left_moved_id: None,
                            right_moved_id: None,
                            manually_ignored: false,
                        });
                    }
                    continue;
                }

                let mut r_start = new_index;
                let mut r_end = new_index + new_len;
                if has_ignorable_span_rules {
                    while r_start < r_end && right_delimited_only[r_start] {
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
                            manually_ignored: false,
                        });
                        r_start += 1;
                    }
                    while r_end > r_start && right_delimited_only[r_end - 1] {
                        r_end -= 1;
                    }
                }

                let core_len = r_end - r_start;
                if core_len > 0 {
                    let id = hunks.len();
                    hunks.push(DiffHunkSummary {
                        id,
                        start_row: rows.len(),
                        end_row: rows.len() + core_len - 1,
                        left_start_line: old_index + 1,
                        left_line_count: 0,
                        right_start_line: r_start + 1,
                        right_line_count: core_len,
                        kind: DiffRowKind::RightOnly,
                        moved_id: None,
                    });
                    for (ri, line) in right_raw.iter().enumerate().take(r_end).skip(r_start) {
                        stats.right_only_lines += 1;
                        rows.push(AlignedDiffRow {
                            row_index: rows.len(),
                            kind: DiffRowKind::RightOnly,
                            hunk_id: Some(id),
                            left_line_no: None,
                            right_line_no: Some(ri + 1),
                            left_text: None,
                            right_text: Some(clean_cr(line)),
                            left_spans: None,
                            right_spans: None,
                            left_moved_id: None,
                            right_moved_id: None,
                            manually_ignored: false,
                        });
                    }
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
                        manually_ignored: false,
                    });
                }
            }
            similar::DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                // When `ignore_blank_lines` or `ignore_delimited` is enabled, peel leading/trailing
                // ignorable lines on each side out of the Replace hunk as `Unimportant`.
                let mut l_start = old_index;
                let mut l_end = old_index + old_len;
                let mut r_start = new_index;
                let mut r_end = new_index + new_len;

                if has_peelable_rules {
                    while l_start < l_end && is_ignorable_left(l_start) {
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
                            manually_ignored: false,
                        });
                        l_start += 1;
                    }
                    while r_start < r_end && is_ignorable_right(r_start) {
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
                            manually_ignored: false,
                        });
                        r_start += 1;
                    }
                    while l_end > l_start && is_ignorable_left(l_end - 1) {
                        l_end -= 1;
                    }
                    while r_end > r_start && is_ignorable_right(r_end - 1) {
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
                                    manually_ignored: false,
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
                                    manually_ignored: false,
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
                                    manually_ignored: false,
                                });
                            }
                            (false, false) => unreachable!(),
                        }
                    }
                }

                // Emit any trailing peeled blank/delimited lines as Unimportant after the core hunk.
                if has_peelable_rules {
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
                            manually_ignored: false,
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
                            manually_ignored: false,
                        });
                    }
                }
            }
        }
    }

    apply_manual_line_ignores(
        &mut rows,
        &mut hunks,
        &mut stats,
        &options.ignored_left_lines,
        &options.ignored_right_lines,
    );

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

    #[test]
    fn ignore_columns_strips_fixed_width_timestamps_and_preserves_raw_display() {
        let left = "\
2026-12-28 08:00:01.100 INFO server started
2026-12-28 08:00:02.250 WARN disk 80%
2026-12-28 08:00:03.500 INFO identical raw
2026-12-28 08:00:04.900 ERR  timeout A";
        let right = "\
2026-12-29 19:45:12.999 INFO server started
2026-12-29 19:45:13.001 WARN disk 80%
2026-12-28 08:00:03.500 INFO identical raw
2026-12-29 19:45:15.400 ERR  timeout B";

        let res = diff_texts(
            left,
            right,
            &TextDiffOptions {
                // Intentionally unsorted & overlapping ranges covering cols 1..=23
                ignore_columns: vec![(10, 23), (1, 12)],
                ..Default::default()
            },
        );
        assert_eq!(res.stats.unimportant_lines, 2);
        assert_eq!(res.stats.same_lines, 1);
        assert_eq!(res.stats.changed_lines, 1);
        assert_eq!(res.stats.total_hunks, 1);
        assert_eq!(res.rows[0].kind, DiffRowKind::Unimportant);
        // Raw line text stays completely intact for UI display!
        assert_eq!(
            res.rows[0].left_text.as_deref(),
            Some("2026-12-28 08:00:01.100 INFO server started")
        );
        assert_eq!(
            res.rows[0].right_text.as_deref(),
            Some("2026-12-29 19:45:12.999 INFO server started")
        );
        assert_eq!(res.rows[2].kind, DiffRowKind::Equal);
        assert_eq!(res.rows[3].kind, DiffRowKind::Changed);

        // Unicode character-column safety (CJK chars are 1 column each, multi-byte UTF-8)
        let u_res = diff_texts(
            "序号一：hello",
            "序号二：hello",
            &TextDiffOptions {
                ignore_columns: vec![(1, 4)],
                ..Default::default()
            },
        );
        assert_eq!(u_res.stats.unimportant_lines, 1);
        assert_eq!(u_res.stats.changed_lines, 0);
    }

    #[test]
    fn ignore_delimited_handles_single_line_multiline_case_insensitive_and_banners() {
        let left = "\
title = Report
=== PAGE HEADER ===
Printed: 2026-01-01
Page 1 of 3
=== END HEADER ===
row1 = 100
row2 = 200 [meta: old-tag]
row3 = keep";
        let right = "\
title = Report
=== page header ===
Printed: 2026-12-28
=== end header ===
row1 = 100
row2 = 200 [META: new-tag]
row3 = keep";

        let res = diff_texts(
            left,
            right,
            &TextDiffOptions {
                ignore_delimited: vec![
                    DelimitedIgnoreRule {
                        start: "=== PAGE HEADER ===".into(),
                        end: "=== END HEADER ===".into(),
                        case_insensitive: true,
                        multiline: true,
                    },
                    DelimitedIgnoreRule {
                        start: "[meta:".into(),
                        end: "]".into(),
                        case_insensitive: true,
                        multiline: false,
                    },
                ],
                ..Default::default()
            },
        );
        assert_eq!(res.stats.total_hunks, 0);
        assert_eq!(res.stats.changed_lines, 0);
        assert_eq!(res.stats.left_only_lines, 0);
        assert_eq!(res.stats.right_only_lines, 0);
        assert!(res.stats.unimportant_lines >= 4);

        // Single-line rule (`multiline: false`) must NOT swallow across lines
        let single_only = diff_texts(
            "a /* start\nmiddle_left\nend */ b",
            "a /* start\nmiddle_right\nend */ b",
            &TextDiffOptions {
                ignore_delimited: vec![DelimitedIgnoreRule {
                    start: "/*".into(),
                    end: "*/".into(),
                    case_insensitive: false,
                    multiline: false,
                }],
                ..Default::default()
            },
        );
        assert_eq!(single_only.stats.changed_lines, 1);

        // Banner present only on Left side adjacent to a real change is peeled cleanly as Unimportant
        let one_sided = diff_texts(
            "keep\n<<BANNER\npage 1\nBANNER>>\nval = 1",
            "keep\nval = 2",
            &TextDiffOptions {
                ignore_delimited: vec![DelimitedIgnoreRule {
                    start: "<<BANNER".into(),
                    end: "BANNER>>".into(),
                    case_insensitive: false,
                    multiline: true,
                }],
                ..Default::default()
            },
        );
        assert_eq!(one_sided.stats.total_hunks, 1);
        assert_eq!(one_sided.stats.changed_lines, 1);
        assert_eq!(one_sided.stats.unimportant_lines, 3);
        assert_eq!(one_sided.stats.left_only_lines, 0);
    }

    #[test]
    fn manual_session_line_ignore_downgrades_rows_and_rebuilds_hunks_cleanly() {
        let left = "eq1\nchg1_a\nchg2_a\nchg3_a\neq2\nleft_only_line\neq3";
        let right = "eq1\nchg1_b\nchg2_b\nchg3_b\neq2\neq3\nright_only_line";

        // Ignore middle row of the 3-line Changed hunk (line 3 on both sides) + LeftOnly (left 6) + RightOnly (right 7)
        let res = diff_texts(
            left,
            right,
            &TextDiffOptions {
                ignored_left_lines: vec![3, 6],
                ignored_right_lines: vec![3, 7],
                ..Default::default()
            },
        );

        // Original 3-line changed hunk split into two 1-line hunks (row 1 and row 3); LeftOnly & RightOnly gone!
        assert_eq!(res.stats.total_hunks, 2);
        assert_eq!(res.hunks.len(), 2);
        assert_eq!(res.stats.changed_lines, 2);
        assert_eq!(res.stats.left_only_lines, 0);
        assert_eq!(res.stats.right_only_lines, 0);
        assert_eq!(res.stats.unimportant_lines, 3);

        // Verify manually_ignored flags & hunk_id clearing
        assert_eq!(res.rows[2].kind, DiffRowKind::Unimportant);
        assert!(res.rows[2].manually_ignored);
        assert!(res.rows[2].hunk_id.is_none());
        assert!(res.rows[2].left_spans.is_none());

        assert_eq!(res.rows[1].hunk_id, Some(0));
        assert_eq!(res.rows[3].hunk_id, Some(1));
        assert!(!res.rows[1].manually_ignored);

        // Partial ignore on a Changed row (only left ignored, right NOT ignored) must NOT downgrade it
        let partial = diff_texts(
            "a\nb",
            "a\nc",
            &TextDiffOptions {
                ignored_left_lines: vec![2],
                ignored_right_lines: vec![],
                ..Default::default()
            },
        );
        assert_eq!(partial.stats.changed_lines, 1);
        assert_eq!(partial.stats.total_hunks, 1);
        assert!(!partial.rows[1].manually_ignored);

        // Full serde backwards compatibility: legacy JSON without new fields deserializes cleanly
        let legacy: TextDiffOptions =
            serde_json::from_str(r#"{"ignoreCase":true}"#).expect("legacy JSON must parse");
        assert!(legacy.ignore_case);
        assert!(legacy.ignore_columns.is_empty());
        assert!(legacy.ignore_delimited.is_empty());
        assert!(legacy.ignored_left_lines.is_empty());
        assert!(legacy.ignored_right_lines.is_empty());
    }

    #[test]
    fn line_detail_alignment_detects_invisible_fullwidth_eol_and_homoglyphs() {
        // 1. Zero-width space, NBSP, full-width quote/space, Cyrillic 'а' (U+0430) & Greek 'Α' (U+0391)
        let left = "Admin \"a\" \r\n";
        let right = "\u{0391}dmin\u{00A0}\u{201C}\u{0430}\u{201D}\u{200B}\u{3000}\n";

        let detail = compute_line_detail_alignment(left, right);
        assert_eq!(detail.left_chars.len(), detail.right_chars.len());
        assert_eq!(detail.left_hex_bytes.len(), detail.right_hex_bytes.len());

        // Check Greek Alpha homoglyph tag & UTF-8 hex (`CE 91`)
        let greek_slot = detail
            .right_chars
            .iter()
            .find(|c| c.codepoint == Some(0x0391))
            .expect("Greek Alpha slot");
        assert_eq!(
            greek_slot.invisible_tag.as_deref(),
            Some("HOMOGLYPH:GREEK-A")
        );
        assert_eq!(greek_slot.utf8_hex, "CE 91");
        assert!(greek_slot.changed);

        // Check Cyrillic 'а' homoglyph tag & UTF-8 hex (`D0 B0`)
        let cyr_slot = detail
            .right_chars
            .iter()
            .find(|c| c.codepoint == Some(0x0430))
            .expect("Cyrillic a slot");
        assert_eq!(
            cyr_slot.invisible_tag.as_deref(),
            Some("HOMOGLYPH:CYRILLIC-a")
        );
        assert_eq!(cyr_slot.utf8_hex, "D0 B0");

        // Check ZWSP, NBSP, FW-SPACE, FW-DQUOTE, CR, LF tags
        assert!(detail
            .right_chars
            .iter()
            .any(|c| c.invisible_tag.as_deref() == Some("ZWSP") && c.utf8_hex == "E2 80 8B"));
        assert!(detail
            .right_chars
            .iter()
            .any(|c| c.invisible_tag.as_deref() == Some("NBSP") && c.utf8_hex == "C2 A0"));
        assert!(detail
            .right_chars
            .iter()
            .any(|c| c.invisible_tag.as_deref() == Some("FW-SPACE") && c.utf8_hex == "E3 80 80"));
        assert!(detail
            .right_chars
            .iter()
            .any(|c| c.invisible_tag.as_deref() == Some("FW-DQUOTE")));
        assert!(detail
            .left_chars
            .iter()
            .any(|c| c.invisible_tag.as_deref() == Some("CR")));
        assert!(detail
            .left_chars
            .iter()
            .any(|c| c.invisible_tag.as_deref() == Some("LF")));

        // Check hex bytes contain expected ASCII & hex encodings
        assert!(detail
            .left_hex_bytes
            .iter()
            .any(|b| b.byte == Some(b'A') && b.hex == "41" && b.ascii == "A" && b.changed));
        assert!(detail
            .right_hex_bytes
            .iter()
            .any(|b| b.byte == Some(0xCE) && b.hex == "CE" && b.ascii == "." && b.changed));

        // Warnings cover EOL mismatch, zero-width, NBSP/FW-space, full-width quotes, and homoglyphs
        assert!(detail.invisible_warnings.iter().any(|w| w.contains("CRLF")));
        assert!(detail
            .invisible_warnings
            .iter()
            .any(|w| w.contains("ZWSP")));
        assert!(detail
            .invisible_warnings
            .iter()
            .any(|w| w.contains("NBSP")));
        assert!(detail
            .invisible_warnings
            .iter()
            .any(|w| w.contains("FW-DQUOTE")));
        assert!(detail
            .invisible_warnings
            .iter()
            .any(|w| w.contains("HOMOGLYPH:CYRILLIC-a")));

        // Clean identical ASCII lines produce zero warnings and all changed == false
        let clean = compute_line_detail_alignment("hello world", "hello world");
        assert!(clean.invisible_warnings.is_empty());
        assert!(clean.left_chars.iter().all(|c| !c.changed));
        assert!(clean.left_hex_bytes.iter().all(|b| !b.changed));

        // BOM, ZWNJ, ZWJ, TAB detection
        let special = compute_line_detail_alignment("\u{FEFF}\tfoo", "foo\u{200C}\u{200D}");
        assert!(special
            .left_chars
            .iter()
            .any(|c| c.invisible_tag.as_deref() == Some("BOM")));
        assert!(special
            .left_chars
            .iter()
            .any(|c| c.invisible_tag.as_deref() == Some("TAB")));
        assert!(special
            .right_chars
            .iter()
            .any(|c| c.invisible_tag.as_deref() == Some("ZWNJ")));
        assert!(special
            .right_chars
            .iter()
            .any(|c| c.invisible_tag.as_deref() == Some("ZWJ")));
        assert!(special
            .invisible_warnings
            .iter()
            .any(|w| w.contains("Tab count differs")));
    }

    #[test]
    fn grammar_ignore_strings_handles_double_single_backtick_and_escapes() {
        let left = concat!(
            "let a = \"hello \\\"world\\\"\";\n",
            "let b = 'single \\'quoted\\'';\n",
            "let c = `template \\`str\\``;\n",
            "let d = \"path\\\\\";\n",
            "let same = \"exact\";\n",
            "let num = 100;\n",
            "// don't swallow apostrophe: x = 1"
        );
        let right = concat!(
            "let a = \"goodbye\";\n",
            "let b = \"switched quote kind\";\n",
            "let c = 'another string';\n",
            "let d = \"other\\\\\";\n",
            "let same = \"exact\";\n",
            "let num = 200;\n",
            "// don't swallow apostrophe: x = 2"
        );

        let res = diff_texts(
            left,
            right,
            &TextDiffOptions {
                ignore_strings: true,
                ..Default::default()
            },
        );

        // Lines 1..=4 differ only in string literals -> Unimportant
        assert_eq!(res.rows[0].kind, DiffRowKind::Unimportant);
        assert_eq!(res.rows[1].kind, DiffRowKind::Unimportant);
        assert_eq!(res.rows[2].kind, DiffRowKind::Unimportant);
        assert_eq!(res.rows[3].kind, DiffRowKind::Unimportant);
        // Line 5 is exact equal -> Equal
        assert_eq!(res.rows[4].kind, DiffRowKind::Equal);
        // Line 6 differs in number & line 7 has unclosed apostrophe + differing number -> Changed
        assert_eq!(res.rows[5].kind, DiffRowKind::Changed);
        assert_eq!(res.rows[6].kind, DiffRowKind::Changed);
        assert_eq!(res.stats.unimportant_lines, 4);
        assert_eq!(res.stats.same_lines, 1);
        assert_eq!(res.stats.changed_lines, 2);
    }

    #[test]
    fn grammar_ignore_keywords_matches_whole_words_across_languages_and_sql() {
        let left = concat!(
            "let count = 10;\n",
            "  pub async fn process(x: i32) -> i32\n",
            "SELECT id, name FROM users INNER JOIN orders ON id = user_id WHERE active = 1\n",
            "CREATE TABLE items (id INT)\n",
            "fn_name(1);\n",
            "value return\n",
            "  let indented = 1;"
        );
        let right = concat!(
            "const count = 10;\n",
            "  fn process(x: i32) -> i32\n",
            "select id, name from users LEFT JOIN orders ON id = user_id where active = 1\n",
            "ALTER TABLE items (id INT)\n",
            "func_name(1);\n",
            "value\n",
            "    const indented = 1;"
        );

        let res = diff_texts(
            left,
            right,
            &TextDiffOptions {
                ignore_keywords: true,
                ..Default::default()
            },
        );

        // Lines 1..=4 differ only in keywords -> Unimportant
        assert_eq!(res.rows[0].kind, DiffRowKind::Unimportant);
        assert_eq!(res.rows[1].kind, DiffRowKind::Unimportant);
        assert_eq!(res.rows[2].kind, DiffRowKind::Unimportant);
        assert_eq!(res.rows[3].kind, DiffRowKind::Unimportant);
        // Line 5: `fn_name` vs `func_name` are whole-word identifiers, NOT keywords -> Changed
        assert_eq!(res.rows[4].kind, DiffRowKind::Changed);
        // Line 6: trailing keyword `return` stripped cleanly -> Unimportant
        assert_eq!(res.rows[5].kind, DiffRowKind::Unimportant);
        // Line 7: leading indentation preserved under WhitespaceRule::Exact -> Changed
        assert_eq!(res.rows[6].kind, DiffRowKind::Changed);
        assert_eq!(res.stats.unimportant_lines, 5);
        assert_eq!(res.stats.changed_lines, 2);
    }

    #[test]
    fn grammar_ignore_identifiers_highlights_structural_numeric_and_operator_changes() {
        let left = concat!(
            "let total_amount = unit_price * 100;\n",
            "let mask = 0xFF;\n",
            "let enabled = true;\n",
            "let flag = true;\n",
            "let msg = \"alpha\";\n",
            "if lhs < rhs { compute(a, b); }\n",
            "if lhs < rhs { compute(a, b); }\n",
            "let x = 1;"
        );
        let right = concat!(
            "let grand_sum = item_cost * 100;\n",
            "let mask = 0x0A;\n",
            "let active = true;\n",
            "let ready = false;\n",
            "let label = \"beta\";\n",
            "if left > right { compute(a, b); }\n",
            "if left < right { run(p, q, r); }\n",
            "const y = 1;"
        );

        let res = diff_texts(
            left,
            right,
            &TextDiffOptions {
                ignore_identifiers: true,
                ..Default::default()
            },
        );

        // Line 1: only identifiers renamed (`total_amount`/`unit_price` -> `grand_sum`/`item_cost`) -> Unimportant
        assert_eq!(res.rows[0].kind, DiffRowKind::Unimportant);
        // Line 2: hex numeric literal changed (`0xFF` -> `0x0A`) -> Changed
        assert_eq!(res.rows[1].kind, DiffRowKind::Changed);
        // Line 3: identifier renamed, boolean literal `true` unchanged -> Unimportant
        assert_eq!(res.rows[2].kind, DiffRowKind::Unimportant);
        // Line 4: boolean literal flipped (`true` -> `false`) -> Changed
        assert_eq!(res.rows[3].kind, DiffRowKind::Changed);
        // Line 5: string literal changed while `ignore_strings` is false -> Changed
        assert_eq!(res.rows[4].kind, DiffRowKind::Changed);
        // Line 6: operator changed (`<` -> `>`) -> Changed
        assert_eq!(res.rows[5].kind, DiffRowKind::Changed);
        // Line 7: structural arity changed (2 args -> 3 args) -> Changed
        assert_eq!(res.rows[6].kind, DiffRowKind::Changed);
        // Line 8: keyword changed (`let` -> `const`) while `ignore_keywords` is false -> Changed
        assert_eq!(res.rows[7].kind, DiffRowKind::Changed);
        assert_eq!(res.stats.unimportant_lines, 2);
        assert_eq!(res.stats.changed_lines, 6);
    }

    #[test]
    fn grammar_importance_combinations_unicode_safety_and_serde_compat() {
        // Combined strings + keywords + identifiers + numbers
        let left = "pub fn greet(用户名称: &str) { log(\"你好\\\"世界\\\" 🚀\", 10); }";
        let right = "async def welcome(café_用户: &str) { print('こんにちは', 20); }";

        let combined_no_num = diff_texts(
            left,
            right,
            &TextDiffOptions {
                ignore_strings: true,
                ignore_keywords: true,
                ignore_identifiers: true,
                ..Default::default()
            },
        );
        // Only number `10` vs `20` remains different
        assert_eq!(combined_no_num.stats.changed_lines, 1);

        let combined_with_num = diff_texts(
            left,
            right,
            &TextDiffOptions {
                ignore_strings: true,
                ignore_keywords: true,
                ignore_identifiers: true,
                ignore_numbers: true,
                ..Default::default()
            },
        );
        assert_eq!(combined_with_num.stats.changed_lines, 0);
        assert_eq!(combined_with_num.stats.unimportant_lines, 1);

        // Non-ASCII & malformed escape safety (must NEVER panic on multi-byte char after `\`)
        let tricky_utf8 = "\"测试\\中文\" + '日本語\\🚀 + `未闭合\\α` + 变量_1";
        let normalized = normalize_grammar_elements(tricky_utf8, true, true, true);
        assert!(normalized.contains("<STR>"));
        assert!(normalized.contains("<ID>"));

        // Pathological repeated & unclosed quote inputs stay linear and bounded:
        // 20,000 `'` parses as 3,333 empty `'''...'''` literals (19,998 chars) + 1 empty `''` (2 chars).
        let repeated_empty = "'".repeat(20_000);
        let started = Instant::now();
        let out_empty = normalize_grammar_elements(&repeated_empty, true, true, true);
        assert_eq!(out_empty.len(), 3_334 * "<STR>".len());
        assert!(started.elapsed() < Duration::from_secs(1));

        let unclosed_escaped = format!("'{}", "\\'".repeat(10_000));
        let started_unclosed = Instant::now();
        let out_unclosed = normalize_grammar_elements(&unclosed_escaped, true, true, true);
        assert_eq!(out_unclosed.len(), unclosed_escaped.len());
        assert!(started_unclosed.elapsed() < Duration::from_secs(1));

        // Serde backward compatibility & camelCase round-trip
        let legacy: TextDiffOptions =
            serde_json::from_str(r#"{"ignoreCase":true}"#).expect("legacy options");
        assert!(!legacy.ignore_strings);
        assert!(!legacy.ignore_keywords);
        assert!(!legacy.ignore_identifiers);

        let modern: TextDiffOptions = serde_json::from_str(
            r#"{"ignoreStrings":true,"ignoreKeywords":true,"ignoreIdentifiers":true}"#,
        )
        .expect("modern options");
        assert!(modern.ignore_strings);
        assert!(modern.ignore_keywords);
        assert!(modern.ignore_identifiers);
    }

    #[test]
    fn grammar_stateful_tracks_multiline_triple_quotes_templates_and_raw_strings() {
        // 1. Direct GrammarLexerState state transitions across triple double/single quotes
        let mut st = GrammarLexerState::default();
        assert!(!st.is_in_multiline_string());
        assert_eq!(
            normalize_grammar_elements_stateful("doc = \"\"\"start", &mut st, true, false, false),
            "doc = <STR_OPEN>"
        );
        assert!(st.is_in_multiline_string());
        assert_eq!(
            normalize_grammar_elements_stateful("middle line with \"quotes\"", &mut st, true, false, false),
            "<STR_CONT>"
        );
        assert!(st.is_in_multiline_string());
        assert_eq!(
            normalize_grammar_elements_stateful("", &mut st, true, false, false),
            "<STR_CONT>"
        );
        assert!(st.is_in_multiline_string());
        assert_eq!(
            normalize_grammar_elements_stateful("end\"\"\" + suffix", &mut st, true, false, false),
            "<STR_CLOSE> + suffix"
        );
        assert!(!st.is_in_multiline_string());

        // Single-quote triple-quoted string (`'''...'''`) with escaped `'''` inside
        assert_eq!(
            normalize_grammar_elements_stateful("s = '''line1", &mut st, true, false, false),
            "s = <STR_OPEN>"
        );
        assert!(st.is_in_multiline_string());
        assert_eq!(
            normalize_grammar_elements_stateful("escaped \\''' stays inside", &mut st, true, false, false),
            "<STR_CONT>"
        );
        assert!(st.is_in_multiline_string());
        assert_eq!(
            normalize_grammar_elements_stateful("done'''", &mut st, true, false, false),
            "<STR_CLOSE>"
        );
        assert!(!st.is_in_multiline_string());

        // 2. Backtick template literals (`...`) with escaped backticks
        assert_eq!(
            normalize_grammar_elements_stateful("const tpl = `hello ${user}", &mut st, true, false, false),
            "const tpl = <STR_OPEN>"
        );
        assert!(st.is_in_multiline_string());
        assert_eq!(
            normalize_grammar_elements_stateful("inline \\`code\\` still template", &mut st, true, false, false),
            "<STR_CONT>"
        );
        assert!(st.is_in_multiline_string());
        assert_eq!(
            normalize_grammar_elements_stateful("tail`; // after", &mut st, true, false, false),
            "<STR_CLOSE>; // after"
        );
        assert!(!st.is_in_multiline_string());

        // 3. Raw strings (`r##"..."##`, `br#"..."#`) respecting EXACT `#` delimiter count
        //    and treating backslashes as literal (not escape sequences!)
        assert_eq!(
            normalize_grammar_elements_stateful("let sql = r##\"SELECT * FROM t", &mut st, true, false, false),
            "let sql = <STR_OPEN>"
        );
        assert!(st.is_in_multiline_string());
        // `"#` only has 1 hash, NOT 2 -> must NOT close `r##"..."##`!
        assert_eq!(
            normalize_grammar_elements_stateful("WHERE note = \"#still_inside\" AND path = \"C:\\\"", &mut st, true, false, false),
            "<STR_CONT>"
        );
        assert!(st.is_in_multiline_string());
        // Trailing backslash right before `"##` must NOT escape the closing quote!
        assert_eq!(
            normalize_grammar_elements_stateful("C:\\\"##;", &mut st, true, false, false),
            "<STR_CLOSE>;"
        );
        assert!(!st.is_in_multiline_string());

        // `br#"..."#` multi-line byte raw string
        assert_eq!(
            normalize_grammar_elements_stateful("const RAW: &[u8] = br#\"first", &mut st, true, false, false),
            "const RAW: &[u8] = <STR_OPEN>"
        );
        assert!(st.is_in_multiline_string());
        assert_eq!(
            normalize_grammar_elements_stateful("second\"#;", &mut st, true, false, false),
            "<STR_CLOSE>;"
        );
        assert!(!st.is_in_multiline_string());

        // When ignore_strings is false, inner words inside multi-line strings are NOT rewritten
        // by ignore_keywords / ignore_identifiers!
        let mut kw_st = GrammarLexerState::default();
        assert_eq!(
            normalize_grammar_elements_stateful("let doc = \"\"\"start", &mut kw_st, false, true, true),
            "<ID> = \"\"\"start"
        );
        assert!(kw_st.is_in_multiline_string());
        assert_eq!(
            normalize_grammar_elements_stateful("pub fn inside_string() return x", &mut kw_st, false, true, true),
            "pub fn inside_string() return x"
        );
        assert_eq!(
            normalize_grammar_elements_stateful("end\"\"\" + real_var", &mut kw_st, false, true, true),
            "end\"\"\" + <ID>"
        );
        assert!(!kw_st.is_in_multiline_string());
    }

    #[test]
    fn diff_texts_downgrades_multiline_docstrings_templates_and_raw_strings_when_ignore_strings() {
        // 1. Python triple-quoted docstrings (both `"""` and `'''`, including added interior line)
        let py_left = concat!(
            "def compute(x):\n",
            "    \"\"\"\n",
            "    Old summary line.\n",
            "    Old parameter description.\n",
            "    \"\"\"\n",
            "    note = '''\n",
            "    old note body\n",
            "    '''\n",
            "    return x + 1\n"
        );
        let py_right = concat!(
            "def compute(x):\n",
            "    \"\"\"\n",
            "    Updated summary line.\n",
            "    Expanded parameter description.\n",
            "    Extra docstring detail line.\n",
            "    \"\"\"\n",
            "    note = '''\n",
            "    new note body\n",
            "    '''\n",
            "    return x + 1\n"
        );
        let py_res = diff_texts(
            py_left,
            py_right,
            &TextDiffOptions {
                ignore_strings: true,
                ..Default::default()
            },
        );
        assert_eq!(py_res.stats.total_hunks, 0);
        assert_eq!(py_res.stats.changed_lines, 0);
        assert_eq!(py_res.stats.left_only_lines, 0);
        assert_eq!(py_res.stats.right_only_lines, 0);
        assert!(py_res.stats.unimportant_lines >= 4);

        // 2. JS/TS multi-line backtick template string (code outside template still flags Changed)
        let js_left = concat!(
            "const tpl = `Hello ${name},\n",
            "Old body line 1\n",
            "Old body line 2`;\n",
            "const version = 1;\n"
        );
        let js_right = concat!(
            "const tpl = `Hi ${name},\n",
            "New body line 1\n",
            "New body line 2`;\n",
            "const version = 2;\n"
        );
        let js_res = diff_texts(
            js_left,
            js_right,
            &TextDiffOptions {
                ignore_strings: true,
                ..Default::default()
            },
        );
        assert_eq!(js_res.stats.total_hunks, 1);
        assert_eq!(js_res.stats.changed_lines, 1);
        assert_eq!(js_res.stats.unimportant_lines, 3);
        assert_eq!(js_res.rows[0].kind, DiffRowKind::Unimportant);
        assert_eq!(js_res.rows[1].kind, DiffRowKind::Unimportant);
        assert_eq!(js_res.rows[2].kind, DiffRowKind::Unimportant);
        assert_eq!(js_res.rows[3].kind, DiffRowKind::Changed);

        // 3. Multi-line raw string with `r##"..."##` containing inner `"#` decoy delimiters
        let raw_left = concat!(
            "const CFG: &str = r##\"\n",
            "title = \"#Old Title\"\n",
            "footer = \"old\"\n",
            "\"##;\n",
            "let keep = 42;\n"
        );
        let raw_right = concat!(
            "const CFG: &str = r##\"\n",
            "title = \"#New Title\"\n",
            "footer = \"new\"\n",
            "\"##;\n",
            "let keep = 42;\n"
        );
        let raw_res = diff_texts(
            raw_left,
            raw_right,
            &TextDiffOptions {
                ignore_strings: true,
                ..Default::default()
            },
        );
        assert_eq!(raw_res.stats.total_hunks, 0);
        assert_eq!(raw_res.stats.changed_lines, 0);
        assert_eq!(raw_res.stats.unimportant_lines, 2);

        // With ignore_strings disabled, those raw string changes remain Changed
        let raw_strict = diff_texts(raw_left, raw_right, &TextDiffOptions::default());
        assert_eq!(raw_strict.stats.changed_lines, 2);
        assert_eq!(raw_strict.stats.total_hunks, 1);
    }
}
