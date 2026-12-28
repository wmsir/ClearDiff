use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use cleardiff_core::{
    atomic_write_bytes, clean_display_path, decode_bytes_raw, detect_line_ending, encode_text,
    validate_path, CoreError, CoreResult,
};
use serde::{Deserialize, Serialize};

use crate::text::{compute_inline_spans, DiffRowKind, InlineSpan};

const MAX_PATCH_VISUAL_INLINE_LINES: usize = 4_000;

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchParseError {
    pub line: usize,
    pub message: String,
}

impl PatchParseError {
    fn new(line: usize, message: impl Into<String>) -> Self {
        Self {
            line,
            message: message.into(),
        }
    }
}

impl fmt::Display for PatchParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line > 0 {
            write!(
                f,
                "Patch parse error at line {}: {}",
                self.line, self.message
            )
        } else {
            write!(f, "Patch parse error: {}", self.message)
        }
    }
}

impl std::error::Error for PatchParseError {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnifiedPatch {
    pub files: Vec<FilePatch>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilePatch {
    pub old_path: String,
    pub new_path: String,
    pub is_new_file: bool,
    pub is_deleted_file: bool,
    pub header: Vec<String>,
    pub hunks: Vec<PatchHunk>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchHunk {
    pub old_start: usize,
    pub old_count: usize,
    pub new_start: usize,
    pub new_count: usize,
    pub section: String,
    pub lines: Vec<PatchLine>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PatchLineKind {
    Context,
    Add,
    Remove,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchLine {
    pub kind: PatchLineKind,
    pub text: String,
    #[serde(default)]
    pub no_newline: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchApplyOptions {
    #[serde(default = "default_fuzz")]
    pub fuzz: usize,
    #[serde(default)]
    pub max_offset: Option<usize>,
    #[serde(default)]
    pub ignore_whitespace: bool,
    #[serde(default)]
    pub reverse: bool,
}

fn default_fuzz() -> usize {
    2
}

impl Default for PatchApplyOptions {
    fn default() -> Self {
        Self {
            fuzz: default_fuzz(),
            max_offset: None,
            ignore_whitespace: false,
            reverse: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PatchRejectReason {
    ContextMismatch,
    AlreadyApplied,
    OutOfRange,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppliedHunk {
    pub index: usize,
    pub old_start: usize,
    pub applied_at: usize,
    pub offset: isize,
    pub fuzz: usize,
    pub output_start: usize,
    pub output_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RejectedHunk {
    pub index: usize,
    pub old_start: usize,
    pub reason: PatchRejectReason,
    pub message: String,
    pub hunk_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchApplyResult {
    pub output: String,
    pub applied_hunks: Vec<AppliedHunk>,
    pub rejected_hunks: Vec<RejectedHunk>,
    pub total_hunks: usize,
    pub max_offset: isize,
    pub max_fuzz: usize,
    pub clean: bool,
    pub ends_with_newline: bool,
}

fn strip_cr(line: &str) -> &str {
    line.strip_suffix('\r').unwrap_or(line)
}

fn unquote_patch_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.next() {
                    Some('t') => out.push('\t'),
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(ch);
            }
        }
        out
    } else {
        trimmed.to_string()
    }
}

fn parse_header_path(rest: &str, expected_prefix: &str) -> (String, bool) {
    // Strip optional timestamp after tab (`--- a/foo.rs\t2026-01-01 ...`)
    let before_tab = rest.split('\t').next().unwrap_or(rest).trim();
    let unquoted = unquote_patch_path(before_tab);
    if unquoted == "/dev/null" || unquoted == "dev/null" {
        return ("/dev/null".to_string(), true);
    }
    let cleaned = unquoted
        .strip_prefix(expected_prefix)
        .unwrap_or(&unquoted)
        .to_string();
    (cleaned, false)
}

fn parse_range_pair(
    token: &str,
    prefix: char,
    line_no: usize,
) -> Result<(usize, usize), PatchParseError> {
    let body = token.strip_prefix(prefix).ok_or_else(|| {
        PatchParseError::new(
            line_no,
            format!("Invalid hunk range '{token}': expected leading '{prefix}'"),
        )
    })?;
    if let Some((start_s, count_s)) = body.split_once(',') {
        let start = start_s.parse::<usize>().map_err(|_| {
            PatchParseError::new(
                line_no,
                format!("Invalid line number '{start_s}' in hunk header"),
            )
        })?;
        let count = count_s.parse::<usize>().map_err(|_| {
            PatchParseError::new(
                line_no,
                format!("Invalid line count '{count_s}' in hunk header"),
            )
        })?;
        Ok((start, count))
    } else {
        let start = body.parse::<usize>().map_err(|_| {
            PatchParseError::new(
                line_no,
                format!("Invalid line number '{body}' in hunk header"),
            )
        })?;
        Ok((start, 1))
    }
}

fn parse_hunk_header(
    line: &str,
    line_no: usize,
    remaining_lines: usize,
) -> Result<PatchHunk, PatchParseError> {
    let after_open = line
        .strip_prefix("@@ ")
        .ok_or_else(|| PatchParseError::new(line_no, format!("Malformed hunk header: '{line}'")))?;
    let end_marker = after_open.find(" @@").ok_or_else(|| {
        PatchParseError::new(
            line_no,
            format!("Missing closing '@@' in hunk header: '{line}'"),
        )
    })?;
    let ranges = after_open[..end_marker].trim();
    let section = after_open[end_marker + 3..].trim().to_string();

    let mut parts = ranges.split_whitespace();
    let old_tok = parts.next().ok_or_else(|| {
        PatchParseError::new(
            line_no,
            format!("Missing old range in hunk header: '{line}'"),
        )
    })?;
    let new_tok = parts.next().ok_or_else(|| {
        PatchParseError::new(
            line_no,
            format!("Missing new range in hunk header: '{line}'"),
        )
    })?;

    let (old_start, old_count) = parse_range_pair(old_tok, '-', line_no)?;
    let (new_start, new_count) = parse_range_pair(new_tok, '+', line_no)?;

    if old_count > remaining_lines || new_count > remaining_lines {
        return Err(PatchParseError::new(
            line_no,
            format!(
                "Hunk line count (-{old_count}/+{new_count}) exceeds remaining patch lines ({remaining_lines})"
            ),
        ));
    }

    let cap = old_count.max(new_count).min(remaining_lines).min(65_536);

    Ok(PatchHunk {
        old_start,
        old_count,
        new_start,
        new_count,
        section,
        lines: Vec::with_capacity(cap),
    })
}

fn parse_diff_git_paths(line: &str) -> (String, String) {
    let rest = line.strip_prefix("diff --git ").unwrap_or("").trim();
    if let Some(split_pos) = rest.find(" b/") {
        let old_part = rest[..split_pos].trim();
        let new_part = rest[split_pos + 1..].trim();
        let (old_p, _) = parse_header_path(old_part, "a/");
        let (new_p, _) = parse_header_path(new_part, "b/");
        return (old_p, new_p);
    }
    let mut parts = rest.split_whitespace();
    let old_raw = parts.next().unwrap_or("");
    let new_raw = parts.next().unwrap_or("");
    let (old_p, _) = parse_header_path(old_raw, "a/");
    let (new_p, _) = parse_header_path(new_raw, "b/");
    (old_p, new_p)
}

fn is_no_newline_marker(line: &str) -> bool {
    line.starts_with("\\ ")
}

/// Parses a single- or multi-file unified diff patch (standard `diff -u` or `git diff`).
pub fn parse_unified_patch(patch_text: &str) -> Result<UnifiedPatch, PatchParseError> {
    let raw_lines: Vec<&str> = patch_text.split('\n').map(strip_cr).collect();
    let mut files: Vec<FilePatch> = Vec::new();
    let mut current: Option<FilePatch> = None;
    let mut pending_header: Vec<String> = Vec::new();
    let mut i = 0usize;

    while i < raw_lines.len() {
        let line = raw_lines[i];

        if line.starts_with("diff --git ") {
            if let Some(file) = current.take() {
                files.push(file);
            }
            let (old_path, new_path) = parse_diff_git_paths(line);
            let mut fp = FilePatch {
                old_path,
                new_path,
                is_new_file: false,
                is_deleted_file: false,
                header: Vec::new(),
                hunks: Vec::new(),
            };
            fp.header.append(&mut pending_header);
            fp.header.push(line.to_string());
            current = Some(fp);
            i += 1;
            continue;
        }

        if let Some(old_rest) = line.strip_prefix("--- ") {
            // Look ahead for matching `+++ ` header.
            if i + 1 < raw_lines.len() {
                if let Some(new_rest) = raw_lines[i + 1].strip_prefix("+++ ") {
                    let (old_path, is_new_file) = parse_header_path(old_rest, "a/");
                    let (new_path, is_deleted_file) = parse_header_path(new_rest, "b/");

                    let attach_to_current = current.as_ref().is_some_and(|fp| {
                        fp.hunks.is_empty()
                            && fp.header.iter().any(|h| h.starts_with("diff --git "))
                    });

                    if attach_to_current {
                        if let Some(fp) = current.as_mut() {
                            fp.old_path = old_path;
                            fp.new_path = new_path;
                            fp.is_new_file = fp.is_new_file || is_new_file;
                            fp.is_deleted_file = fp.is_deleted_file || is_deleted_file;
                        }
                    } else {
                        if let Some(file) = current.take() {
                            files.push(file);
                        }
                        let mut fp = FilePatch {
                            old_path,
                            new_path,
                            is_new_file,
                            is_deleted_file,
                            header: Vec::new(),
                            hunks: Vec::new(),
                        };
                        fp.header.append(&mut pending_header);
                        current = Some(fp);
                    }
                    i += 2;
                    continue;
                }
            }
        }

        if line.starts_with("@@ ") {
            let remaining_lines = raw_lines.len().saturating_sub(i + 1);
            let mut hunk = parse_hunk_header(line, i + 1, remaining_lines)?;
            let mut rem_old = hunk.old_count;
            let mut rem_new = hunk.new_count;
            i += 1;

            while i < raw_lines.len() && (rem_old > 0 || rem_new > 0) {
                let hl = raw_lines[i];
                if is_no_newline_marker(hl) {
                    if let Some(last) = hunk.lines.last_mut() {
                        last.no_newline = true;
                    }
                    i += 1;
                    continue;
                }
                if let Some(text) = hl.strip_prefix(' ') {
                    if rem_old == 0 || rem_new == 0 {
                        return Err(PatchParseError::new(
                            i + 1,
                            "Unexpected context line past hunk line count",
                        ));
                    }
                    hunk.lines.push(PatchLine {
                        kind: PatchLineKind::Context,
                        text: text.to_string(),
                        no_newline: false,
                    });
                    rem_old -= 1;
                    rem_new -= 1;
                    i += 1;
                } else if let Some(text) = hl.strip_prefix('-') {
                    if rem_old == 0 {
                        return Err(PatchParseError::new(
                            i + 1,
                            "Unexpected removed line past hunk old count",
                        ));
                    }
                    hunk.lines.push(PatchLine {
                        kind: PatchLineKind::Remove,
                        text: text.to_string(),
                        no_newline: false,
                    });
                    rem_old -= 1;
                    i += 1;
                } else if let Some(text) = hl.strip_prefix('+') {
                    if rem_new == 0 {
                        return Err(PatchParseError::new(
                            i + 1,
                            "Unexpected added line past hunk new count",
                        ));
                    }
                    hunk.lines.push(PatchLine {
                        kind: PatchLineKind::Add,
                        text: text.to_string(),
                        no_newline: false,
                    });
                    rem_new -= 1;
                    i += 1;
                } else if hl.is_empty() && rem_old > 0 && rem_new > 0 {
                    // Editors/mailers often strip trailing space on blank context lines.
                    hunk.lines.push(PatchLine {
                        kind: PatchLineKind::Context,
                        text: String::new(),
                        no_newline: false,
                    });
                    rem_old -= 1;
                    rem_new -= 1;
                    i += 1;
                } else {
                    return Err(PatchParseError::new(
                        i + 1,
                        format!("Unexpected line inside hunk: '{hl}'"),
                    ));
                }
            }

            // A `\ No newline at end of file` line may appear immediately after the final hunk line.
            if i < raw_lines.len() && is_no_newline_marker(raw_lines[i]) {
                if let Some(last) = hunk.lines.last_mut() {
                    last.no_newline = true;
                }
                i += 1;
            }

            if rem_old != 0 || rem_new != 0 {
                return Err(PatchParseError::new(
                    i.min(raw_lines.len()),
                    format!(
                        "Truncated hunk: expected {rem_old} more old line(s) and {rem_new} more new line(s)"
                    ),
                ));
            }

            if current.is_none() {
                current = Some(FilePatch {
                    old_path: String::new(),
                    new_path: String::new(),
                    is_new_file: hunk.old_start == 0 && hunk.old_count == 0,
                    is_deleted_file: hunk.new_start == 0 && hunk.new_count == 0,
                    header: std::mem::take(&mut pending_header),
                    hunks: Vec::new(),
                });
            }
            if let Some(fp) = current.as_mut() {
                fp.hunks.push(hunk);
            }
            continue;
        }

        // Capture git metadata header lines between `diff --git` and `---`/`+++`
        let is_attached_git_header = current.as_ref().is_some_and(|fp| {
            fp.hunks.is_empty() && is_git_metadata_line(line)
        });
        if is_attached_git_header {
            if let Some(fp) = current.as_mut() {
                if line.starts_with("new file mode") {
                    fp.is_new_file = true;
                } else if line.starts_with("deleted file mode") {
                    fp.is_deleted_file = true;
                } else if let Some(rf) = line.strip_prefix("rename from ") {
                    fp.old_path = unquote_patch_path(rf);
                } else if let Some(rt) = line.strip_prefix("rename to ") {
                    fp.new_path = unquote_patch_path(rt);
                }
                fp.header.push(line.to_string());
                i += 1;
                continue;
            }
        }

        if let Some(rest) = line
            .strip_prefix("Binary files ")
            .and_then(|s| s.strip_suffix(" differ"))
        {
            if let Some((old_raw, new_raw)) = rest.split_once(" and ") {
                if let Some(file) = current.take() {
                    files.push(file);
                }
                let (old_path, is_new_file) = parse_header_path(old_raw, "a/");
                let (new_path, is_deleted_file) = parse_header_path(new_raw, "b/");
                let mut fp = FilePatch {
                    old_path,
                    new_path,
                    is_new_file,
                    is_deleted_file,
                    header: std::mem::take(&mut pending_header),
                    hunks: Vec::new(),
                };
                fp.header.push(line.to_string());
                files.push(fp);
                i += 1;
                continue;
            }
        } else if current.is_none() && (line.starts_with("Index: ") || line.starts_with("====")) {
            pending_header.push(line.to_string());
        }

        i += 1;
    }

    if let Some(file) = current.take() {
        files.push(file);
    }

    if files.is_empty() {
        return Err(PatchParseError::new(
            0,
            "No valid unified diff headers or hunks found in patch",
        ));
    }

    Ok(UnifiedPatch { files })
}

fn is_git_metadata_line(line: &str) -> bool {
    line.starts_with("index ")
        || line.starts_with("old mode ")
        || line.starts_with("new mode ")
        || line.starts_with("new file mode ")
        || line.starts_with("deleted file mode ")
        || line.starts_with("similarity index ")
        || line.starts_with("dissimilarity index ")
        || line.starts_with("rename from ")
        || line.starts_with("rename to ")
        || line.starts_with("copy from ")
        || line.starts_with("copy to ")
        || line.starts_with("Binary files ")
        || line == "GIT binary patch"
}

fn split_original_lines(original: &str) -> (Vec<String>, &'static str, bool) {
    let eol = if original.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    if original.is_empty() {
        return (Vec::new(), eol, false);
    }
    let ends_with_newline = original.ends_with('\n');
    let body = if ends_with_newline {
        let without_lf = &original[..original.len() - 1];
        without_lf.strip_suffix('\r').unwrap_or(without_lf)
    } else {
        original
    };
    let lines = body.split('\n').map(|l| strip_cr(l).to_string()).collect();
    (lines, eol, ends_with_newline)
}

/// Zero-allocation comparison of two lines with collapsed runs of whitespace and trimmed edges.
fn eq_collapsed_ws(a: &str, b: &str) -> bool {
    let mut ai = a.split_whitespace();
    let mut bi = b.split_whitespace();
    loop {
        match (ai.next(), bi.next()) {
            (Some(aw), Some(bw)) => {
                if aw != bw {
                    return false;
                }
            }
            (None, None) => return true,
            _ => return false,
        }
    }
}

fn lines_equal(a: &str, b: &str, ignore_whitespace: bool) -> bool {
    if a == b {
        return true;
    }
    if ignore_whitespace {
        eq_collapsed_ws(a, b)
    } else {
        false
    }
}

fn slice_matches(
    haystack: &[String],
    start: usize,
    needle: &[&str],
    ignore_whitespace: bool,
) -> bool {
    if start + needle.len() > haystack.len() {
        return false;
    }
    for (idx, expected) in needle.iter().enumerate() {
        if !lines_equal(&haystack[start + idx], expected, ignore_whitespace) {
            return false;
        }
    }
    true
}

fn format_hunk_text(hunk: &PatchHunk) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "@@ -{},{} +{},{} @@",
        hunk.old_start, hunk.old_count, hunk.new_start, hunk.new_count
    ));
    if !hunk.section.is_empty() {
        out.push(' ');
        out.push_str(&hunk.section);
    }
    out.push('\n');
    for line in &hunk.lines {
        let prefix = match line.kind {
            PatchLineKind::Context => ' ',
            PatchLineKind::Add => '+',
            PatchLineKind::Remove => '-',
        };
        out.push(prefix);
        out.push_str(&line.text);
        out.push('\n');
        if line.no_newline {
            out.push_str("\\ No newline at end of file\n");
        }
    }
    out
}

fn orient_hunk(hunk: &PatchHunk, reverse: bool) -> PatchHunk {
    if !reverse {
        return hunk.clone();
    }
    PatchHunk {
        old_start: hunk.new_start,
        old_count: hunk.new_count,
        new_start: hunk.old_start,
        new_count: hunk.old_count,
        section: hunk.section.clone(),
        lines: hunk
            .lines
            .iter()
            .map(|l| PatchLine {
                kind: match l.kind {
                    PatchLineKind::Context => PatchLineKind::Context,
                    PatchLineKind::Add => PatchLineKind::Remove,
                    PatchLineKind::Remove => PatchLineKind::Add,
                },
                text: l.text.clone(),
                no_newline: l.no_newline,
            })
            .collect(),
    }
}

fn search_match_position(
    work_lines: &[String],
    pattern: &[&str],
    expected_idx: isize,
    min_allowed: usize,
    max_offset: Option<usize>,
    ignore_whitespace: bool,
) -> Option<usize> {
    if pattern.is_empty() {
        let clamped = expected_idx.clamp(min_allowed as isize, work_lines.len() as isize) as usize;
        return Some(clamped);
    }
    if pattern.len() > work_lines.len() {
        return None;
    }
    let max_start = work_lines.len() - pattern.len();
    if min_allowed > max_start {
        return None;
    }

    let min_i = min_allowed as isize;
    let max_i = max_start as isize;
    let min_dist: usize = if expected_idx < min_i {
        min_i.abs_diff(expected_idx)
    } else if expected_idx > max_i {
        expected_idx.abs_diff(max_i)
    } else {
        0
    };
    let max_needed = expected_idx.abs_diff(min_i).max(expected_idx.abs_diff(max_i));
    let search_limit = max_offset
        .map(|m| m.min(max_needed))
        .unwrap_or(max_needed);
    if min_dist > search_limit {
        return None;
    }

    for dist in min_dist..=search_limit {
        let candidates: [Option<isize>; 2] = if dist == 0 {
            [Some(expected_idx), None]
        } else if let Ok(d) = isize::try_from(dist) {
            [expected_idx.checked_add(d), expected_idx.checked_sub(d)]
        } else {
            break;
        };
        for cand in candidates.into_iter().flatten() {
            if cand < min_i || cand > max_i {
                continue;
            }
            let idx = cand as usize;
            if slice_matches(work_lines, idx, pattern, ignore_whitespace) {
                return Some(idx);
            }
        }
    }
    None
}

/// Applies a parsed `FilePatch` to `original` using default options (fuzz = 2, unlimited offset).
pub fn apply_unified_patch(original: &str, file_patch: &FilePatch) -> PatchApplyResult {
    apply_unified_patch_with(original, file_patch, &PatchApplyOptions::default())
}

/// Applies a parsed `FilePatch` to `original` with configurable fuzz, offset bound, whitespace and reverse mode.
pub fn apply_unified_patch_with(
    original: &str,
    file_patch: &FilePatch,
    options: &PatchApplyOptions,
) -> PatchApplyResult {
    let (orig_lines, eol, mut ends_with_newline) = split_original_lines(original);
    let mut out_lines: Vec<String> = Vec::with_capacity(orig_lines.len());
    let mut orig_cursor: usize = 0;
    let mut applied_hunks: Vec<AppliedHunk> = Vec::new();
    let mut rejected_hunks: Vec<RejectedHunk> = Vec::new();
    let mut running_delta: isize = 0;
    let mut max_offset: isize = 0;
    let mut max_fuzz: usize = 0;

    let total_hunks = file_patch.hunks.len();

    for (hunk_idx, raw_hunk) in file_patch.hunks.iter().enumerate() {
        let hunk = orient_hunk(raw_hunk, options.reverse);

        // Determine leading/trailing context counts so fuzz never eats edits.
        let lead_ctx = hunk
            .lines
            .iter()
            .take_while(|l| l.kind == PatchLineKind::Context)
            .count();
        let trail_ctx = hunk
            .lines
            .iter()
            .rev()
            .take_while(|l| l.kind == PatchLineKind::Context)
            .count();
        let has_edits = hunk.lines.iter().any(|l| l.kind != PatchLineKind::Context);
        let max_safe_fuzz = if has_edits {
            options.fuzz.min(lead_ctx.max(trail_ctx))
        } else {
            0
        };

        // Base 0-based start line in `orig_lines` (and expected position in output).
        let raw_start = if hunk.old_count == 0 {
            hunk.old_start
        } else {
            hunk.old_start.saturating_sub(1)
        }
        .min((isize::MAX / 4) as usize);
        let orig_expected: isize = raw_start as isize;
        let base_expected: isize = orig_expected.saturating_add(running_delta);

        struct HunkMatch<'a> {
            orig_pos: usize,
            fuzz: usize,
            trim_lead: usize,
            old_pat: Vec<&'a str>,
            new_pat: Vec<&'a str>,
        }

        let mut matched: Option<HunkMatch<'_>> = None;

        for fuzz in 0..=max_safe_fuzz {
            let trim_lead = fuzz.min(lead_ctx);
            let trim_trail = fuzz.min(trail_ctx);
            if trim_lead + trim_trail >= hunk.lines.len() && has_edits {
                continue;
            }
            let slice = &hunk.lines[trim_lead..hunk.lines.len() - trim_trail];
            let old_pat: Vec<&str> = slice
                .iter()
                .filter(|l| l.kind != PatchLineKind::Add)
                .map(|l| l.text.as_str())
                .collect();
            let new_pat: Vec<&str> = slice
                .iter()
                .filter(|l| l.kind != PatchLineKind::Remove)
                .map(|l| l.text.as_str())
                .collect();

            // Pure insertion with 0 old lines should only succeed at fuzz 0 when within file bounds.
            if old_pat.is_empty() {
                if fuzz > 0 {
                    continue;
                }
                if orig_expected >= orig_cursor as isize
                    && orig_expected <= orig_lines.len() as isize
                {
                    let idx = orig_expected as usize;
                    matched = Some(HunkMatch {
                        orig_pos: idx,
                        fuzz,
                        trim_lead,
                        old_pat,
                        new_pat,
                    });
                    break;
                }
                continue;
            }

            let expected_trimmed = orig_expected.saturating_add(trim_lead as isize);
            if let Some(pos) = search_match_position(
                &orig_lines,
                &old_pat,
                expected_trimmed,
                orig_cursor,
                options.max_offset,
                options.ignore_whitespace,
            ) {
                matched = Some(HunkMatch {
                    orig_pos: pos,
                    fuzz,
                    trim_lead,
                    old_pat,
                    new_pat,
                });
                break;
            }
        }

        if let Some(HunkMatch {
            orig_pos,
            fuzz: fuzz_used,
            trim_lead,
            old_pat,
            new_pat,
        }) = matched
        {
            let old_pat_len = old_pat.len();
            let new_pat_len = new_pat.len();
            let touched_eof = orig_pos + old_pat_len == orig_lines.len();

            // Stream untouched lines + replacement in O(1) amortized (no O(H * N) Vec::splice).
            out_lines.extend(orig_lines[orig_cursor..orig_pos].iter().cloned());
            let match_idx = out_lines.len();
            out_lines.extend(new_pat.iter().map(|s| (*s).to_string()));
            orig_cursor = orig_pos + old_pat_len;

            // Update trailing newline state when hunk reaches end of file.
            if touched_eof && out_lines.is_empty() {
                ends_with_newline = false;
            } else if touched_eof {
                let last_new = hunk
                    .lines
                    .iter()
                    .rev()
                    .find(|l| l.kind != PatchLineKind::Remove);
                let last_old = hunk
                    .lines
                    .iter()
                    .rev()
                    .find(|l| l.kind != PatchLineKind::Add);
                if let Some(ln) = last_new {
                    if ln.no_newline {
                        ends_with_newline = false;
                    } else if ln.kind == PatchLineKind::Add
                        || last_old.is_some_and(|lo| lo.no_newline)
                    {
                        ends_with_newline = true;
                    }
                }
            }

            let logical_start = (match_idx as isize).saturating_sub(trim_lead as isize);
            let offset = logical_start.saturating_sub(base_expected);
            if offset.unsigned_abs() > max_offset.unsigned_abs() {
                max_offset = offset;
            }
            if fuzz_used > max_fuzz {
                max_fuzz = fuzz_used;
            }

            let delta = (new_pat_len as isize).saturating_sub(old_pat_len as isize);
            running_delta = running_delta.saturating_add(delta);

            applied_hunks.push(AppliedHunk {
                index: hunk_idx,
                old_start: hunk.old_start,
                applied_at: (logical_start.max(0) as usize).saturating_add(1),
                offset,
                fuzz: fuzz_used,
                output_start: match_idx + 1,
                output_count: new_pat_len,
            });
        } else {
            // Diagnose why this hunk failed: already applied, out of range, or context mismatch.
            let full_new: Vec<&str> = hunk
                .lines
                .iter()
                .filter(|l| l.kind != PatchLineKind::Remove)
                .map(|l| l.text.as_str())
                .collect();
            let already_applied = !full_new.is_empty()
                && search_match_position(
                    &orig_lines,
                    &full_new,
                    orig_expected,
                    0,
                    options.max_offset,
                    options.ignore_whitespace,
                )
                .is_some();

            let (reason, message) = if already_applied {
                (
                    PatchRejectReason::AlreadyApplied,
                    format!(
                        "Hunk #{} (line {}) appears to be already applied",
                        hunk_idx + 1,
                        hunk.old_start
                    ),
                )
            } else if orig_expected > orig_lines.len() as isize
                || (hunk.old_count > orig_lines.len() && !orig_lines.is_empty())
            {
                (
                    PatchRejectReason::OutOfRange,
                    format!(
                        "Hunk #{} expects line {} ({} lines) beyond target length ({} lines)",
                        hunk_idx + 1,
                        hunk.old_start,
                        hunk.old_count,
                        orig_lines.len()
                    ),
                )
            } else {
                (
                    PatchRejectReason::ContextMismatch,
                    format!(
                        "Hunk #{} failed at line {} (context mismatch even with fuzz {})",
                        hunk_idx + 1,
                        hunk.old_start,
                        options.fuzz
                    ),
                )
            };

            rejected_hunks.push(RejectedHunk {
                index: hunk_idx,
                old_start: hunk.old_start,
                reason,
                message,
                hunk_text: format_hunk_text(&hunk),
            });
        }
    }

    out_lines.extend(orig_lines[orig_cursor..].iter().cloned());

    let output = if out_lines.is_empty() {
        String::new()
    } else if ends_with_newline {
        let mut s = out_lines.join(eol);
        s.push_str(eol);
        s
    } else {
        out_lines.join(eol)
    };

    let clean = rejected_hunks.is_empty();
    PatchApplyResult {
        output,
        applied_hunks,
        rejected_hunks,
        total_hunks,
        max_offset,
        max_fuzz,
        clean,
        ends_with_newline,
    }
}

/// Convenience helper: parses `patch_text` and applies the `file_index`-th `FilePatch` to `original`.
pub fn apply_patch_text(
    original: &str,
    patch_text: &str,
    file_index: usize,
    options: &PatchApplyOptions,
) -> Result<PatchApplyResult, PatchParseError> {
    let parsed = parse_unified_patch(patch_text)?;
    let fp = parsed.files.get(file_index).ok_or_else(|| {
        PatchParseError::new(
            0,
            format!(
                "Patch file index {file_index} out of bounds (patch has {} file(s))",
                parsed.files.len()
            ),
        )
    })?;
    Ok(apply_unified_patch_with(original, fp, options))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DirectoryPatchAction {
    Create,
    Modify,
    Delete,
    Rename,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryPatchFileStatus {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    pub action: DirectoryPatchAction,
    pub applied_hunks: usize,
    pub rejected_hunks: usize,
    pub clean: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryPatchResult {
    pub root_dir: String,
    pub dry_run: bool,
    pub reverse: bool,
    pub clean: bool,
    pub applied: bool,
    pub rolled_back: bool,
    pub files_total: usize,
    pub files_succeeded: usize,
    pub files_failed: usize,
    pub files: Vec<DirectoryPatchFileStatus>,
}

enum StagedFsOp {
    WriteFile { path: PathBuf, bytes: Vec<u8> },
    DeleteFile { path: PathBuf },
}

enum RollbackOp {
    RestoreFile {
        path: PathBuf,
        original_bytes: Vec<u8>,
    },
    RemoveFile {
        path: PathBuf,
    },
    RemoveDir {
        path: PathBuf,
    },
}

fn is_rename_patch(fp: &FilePatch) -> bool {
    fp.header
        .iter()
        .any(|h| h.starts_with("rename from ") || h.starts_with("rename to "))
        || (!fp.is_new_file
            && !fp.is_deleted_file
            && !fp.old_path.is_empty()
            && !fp.new_path.is_empty()
            && fp.old_path != "/dev/null"
            && fp.new_path != "/dev/null"
            && fp.old_path != fp.new_path)
}

fn is_binary_patch(fp: &FilePatch) -> bool {
    fp.header
        .iter()
        .any(|h| h.starts_with("Binary files ") || h == "GIT binary patch")
}

/// Validates a relative path from a patch file against `canonical_root`, rejecting absolute paths,
/// Windows drive prefixes, `..` traversal, and any symlink ancestor or target escaping `root_dir`.
fn resolve_safe_patch_target(canonical_root: &Path, raw_rel: &str) -> CoreResult<PathBuf> {
    let trimmed = raw_rel.trim();
    if trimmed.is_empty() || trimmed == "/dev/null" {
        return Err(CoreError::InvalidInput(
            "补丁目标路径无效 / Invalid patch target path".into(),
        ));
    }
    if trimmed.contains('\0') {
        return Err(CoreError::InvalidInput(
            "补丁路径包含非法空字符 / Patch path contains NUL byte".into(),
        ));
    }
    if trimmed.starts_with('/')
        || trimmed.starts_with('\\')
        || trimmed.as_bytes().get(1) == Some(&b':')
    {
        return Err(CoreError::PermissionDenied(format!(
            "拒绝绝对路径补丁目标 / Absolute patch target rejected: {trimmed}"
        )));
    }

    let normalized = trimmed.replace('\\', "/");
    let mut safe_rel = PathBuf::new();
    for comp in Path::new(&normalized).components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(seg) => {
                if seg.to_string_lossy().contains(':') {
                    return Err(CoreError::PermissionDenied(format!(
                        "补丁路径包含非法盘符或流名 / Illegal colon in patch path: {trimmed}"
                    )));
                }
                safe_rel.push(seg);
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(CoreError::PermissionDenied(format!(
                    "拒绝越界补丁路径 / Traversal patch path rejected: {trimmed}"
                )));
            }
        }
    }
    if safe_rel.as_os_str().is_empty() {
        return Err(CoreError::InvalidInput(format!(
            "补丁目标路径为空 / Empty normalized patch path: {trimmed}"
        )));
    }

    // Verify every existing path prefix (and the target itself) is neither a symlink nor outside root.
    let mut cur = canonical_root.to_path_buf();
    for comp in safe_rel.components() {
        cur.push(comp);
        match fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(CoreError::PermissionDenied(format!(
                        "拒绝通过符号链接应用补丁 / Symlink escape rejected: {trimmed}"
                    )));
                }
                let canon = fs::canonicalize(&cur)?;
                if !canon.starts_with(canonical_root) {
                    return Err(CoreError::PermissionDenied(format!(
                        "补丁目标逃逸根目录 / Patch path escapes root directory: {trimmed}"
                    )));
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => break,
            Err(e) => return Err(CoreError::Io(e)),
        }
    }

    let full = canonical_root.join(&safe_rel);
    if let Ok(meta) = fs::symlink_metadata(&full) {
        if meta.file_type().is_symlink() {
            return Err(CoreError::PermissionDenied(format!(
                "拒绝覆盖符号链接目标 / Symlink target rejected: {trimmed}"
            )));
        }
        if meta.is_dir() {
            return Err(CoreError::InvalidInput(format!(
                "补丁目标是一个目录而非文件 / Patch target is a directory: {trimmed}"
            )));
        }
    }

    Ok(full)
}

fn read_virtual_file(
    path: &Path,
    virtual_fs: &HashMap<PathBuf, Option<Vec<u8>>>,
) -> CoreResult<Option<Vec<u8>>> {
    if let Some(entry) = virtual_fs.get(path) {
        return Ok(entry.clone());
    }
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(CoreError::PermissionDenied(format!(
                    "拒绝读取符号链接补丁目标 / Symlink target rejected: {}",
                    path.display()
                )));
            }
            if meta.is_dir() {
                return Err(CoreError::InvalidInput(format!(
                    "补丁目标是目录而非文件 / Patch target is a directory: {}",
                    path.display()
                )));
            }
            Ok(Some(fs::read(path)?))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(CoreError::Io(e)),
    }
}

fn encode_patched_bytes(output: &str, encoding: &str, has_bom: bool) -> Vec<u8> {
    let upper = encoding.trim().to_ascii_uppercase();
    if matches!(
        upper.as_str(),
        "UTF-8" | "UTF8" | "UTF-8 BOM" | "UTF-8-BOM" | "UTF8-BOM"
    ) {
        let mut out = Vec::with_capacity(output.len() + 3);
        if has_bom {
            out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
        }
        out.extend_from_slice(output.as_bytes());
        return out;
    }
    let eol = detect_line_ending(output);
    encode_text(output, encoding, eol.as_str(), has_bom)
}

fn ensure_parent_dirs_tracked(
    parent: &Path,
    canonical_root: &Path,
    rollback: &mut Vec<RollbackOp>,
) -> io::Result<()> {
    let mut missing = Vec::new();
    let mut cur = parent.to_path_buf();
    while cur != canonical_root && !cur.exists() {
        missing.push(cur.clone());
        let Some(next) = cur.parent() else {
            break;
        };
        cur = next.to_path_buf();
    }
    for dir in missing.into_iter().rev() {
        fs::create_dir(&dir)?;
        rollback.push(RollbackOp::RemoveDir { path: dir });
    }
    Ok(())
}

fn rollback_all(rollback_ops: Vec<RollbackOp>) {
    for op in rollback_ops.into_iter().rev() {
        match op {
            RollbackOp::RestoreFile {
                path,
                original_bytes,
            } => {
                let _ = atomic_write_bytes(&path, &original_bytes);
            }
            RollbackOp::RemoveFile { path } => {
                let _ = fs::remove_file(&path);
            }
            RollbackOp::RemoveDir { path } => {
                let _ = fs::remove_dir(&path);
            }
        }
    }
}

fn commit_staged_ops_with_hook<F>(
    canonical_root: &Path,
    ops: &[StagedFsOp],
    mut before_op: F,
) -> io::Result<()>
where
    F: FnMut(usize) -> io::Result<()>,
{
    let mut rollback_ops: Vec<RollbackOp> = Vec::with_capacity(ops.len() * 2);

    for (idx, op) in ops.iter().enumerate() {
        if let Err(err) = before_op(idx) {
            rollback_all(rollback_ops);
            return Err(err);
        }

        match op {
            StagedFsOp::WriteFile { path, bytes } => {
                if let Some(parent) = path.parent() {
                    if let Err(err) =
                        ensure_parent_dirs_tracked(parent, canonical_root, &mut rollback_ops)
                    {
                        rollback_all(rollback_ops);
                        return Err(err);
                    }
                }
                match fs::read(path) {
                    Ok(orig) => rollback_ops.push(RollbackOp::RestoreFile {
                        path: path.clone(),
                        original_bytes: orig,
                    }),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        rollback_ops.push(RollbackOp::RemoveFile { path: path.clone() });
                    }
                    Err(err) => {
                        rollback_all(rollback_ops);
                        return Err(err);
                    }
                }
                if let Err(err) = atomic_write_bytes(path, bytes) {
                    rollback_all(rollback_ops);
                    return Err(err);
                }
            }
            StagedFsOp::DeleteFile { path } => {
                let orig = match fs::read(path) {
                    Ok(bytes) => bytes,
                    Err(err) => {
                        rollback_all(rollback_ops);
                        return Err(err);
                    }
                };
                rollback_ops.push(RollbackOp::RestoreFile {
                    path: path.clone(),
                    original_bytes: orig,
                });
                if let Err(err) = fs::remove_file(path) {
                    rollback_all(rollback_ops);
                    return Err(err);
                }
            }
        }
    }

    Ok(())
}

/// Applies a multi-file unified / Git patch to `root_dir` with full two-phase preflight
/// verification, path-traversal & symlink-escape rejection, and atomic staging with full rollback.
///
/// Supports `/dev/null` file creation, `/dev/null` file deletion, `rename from`/`rename to`
/// (with or without content hunks), `dry_run` preview, and `reverse` unapply.
pub fn apply_patch_to_directory(
    root_dir: &Path,
    patch_text: &str,
    dry_run: bool,
    reverse: bool,
) -> CoreResult<DirectoryPatchResult> {
    validate_path(root_dir)?;
    if !root_dir.is_dir() {
        return Err(CoreError::NotFound(format!(
            "目标目录不存在 / Target directory not found: {}",
            root_dir.display()
        )));
    }
    let canonical_root = fs::canonicalize(root_dir)?;
    let parsed = parse_unified_patch(patch_text)
        .map_err(|e| CoreError::ParseError(e.to_string()))?;

    let apply_opts = PatchApplyOptions {
        reverse,
        ..Default::default()
    };

    let mut virtual_fs: HashMap<PathBuf, Option<Vec<u8>>> = HashMap::new();
    let mut staged_ops: Vec<StagedFsOp> = Vec::new();
    let mut statuses: Vec<DirectoryPatchFileStatus> = Vec::with_capacity(parsed.files.len());
    let mut all_clean = true;

    for fp in &parsed.files {
        let is_new = fp.is_new_file || fp.old_path == "/dev/null";
        let is_deleted = fp.is_deleted_file || fp.new_path == "/dev/null";
        let is_rename = is_rename_patch(fp);

        let action = if is_new {
            if reverse {
                DirectoryPatchAction::Delete
            } else {
                DirectoryPatchAction::Create
            }
        } else if is_deleted {
            if reverse {
                DirectoryPatchAction::Create
            } else {
                DirectoryPatchAction::Delete
            }
        } else if is_rename {
            DirectoryPatchAction::Rename
        } else {
            DirectoryPatchAction::Modify
        };

        let (src_rel_opt, dst_rel_opt) = match action {
            DirectoryPatchAction::Create => {
                let target = if is_new { &fp.new_path } else { &fp.old_path };
                (None, Some(target.as_str()))
            }
            DirectoryPatchAction::Delete => {
                let target = if is_deleted {
                    &fp.old_path
                } else {
                    &fp.new_path
                };
                (Some(target.as_str()), None)
            }
            DirectoryPatchAction::Rename => {
                if reverse {
                    (Some(fp.new_path.as_str()), Some(fp.old_path.as_str()))
                } else {
                    (Some(fp.old_path.as_str()), Some(fp.new_path.as_str()))
                }
            }
            DirectoryPatchAction::Modify => {
                let target = if !fp.new_path.is_empty() && fp.new_path != "/dev/null" {
                    fp.new_path.as_str()
                } else {
                    fp.old_path.as_str()
                };
                (Some(target), Some(target))
            }
        };

        let display_rel = dst_rel_opt.or(src_rel_opt).unwrap_or("").to_string();
        let old_rel_display = if action == DirectoryPatchAction::Rename {
            src_rel_opt.map(str::to_string)
        } else {
            None
        };

        // Security checks run unconditionally before any file I/O.
        let src_abs = match src_rel_opt {
            Some(rel) => Some(resolve_safe_patch_target(&canonical_root, rel)?),
            None => None,
        };
        let dst_abs = match dst_rel_opt {
            Some(rel) => Some(resolve_safe_patch_target(&canonical_root, rel)?),
            None => None,
        };

        if is_binary_patch(fp) {
            all_clean = false;
            statuses.push(DirectoryPatchFileStatus {
                path: display_rel,
                old_path: old_rel_display,
                action,
                applied_hunks: 0,
                rejected_hunks: fp.hunks.len().max(1),
                clean: false,
                message: Some(
                    "不支持直接应用二进制补丁 / Binary patches are not supported".into(),
                ),
            });
            continue;
        }

        match action {
            DirectoryPatchAction::Create => {
                let dst = dst_abs.ok_or_else(|| {
                    CoreError::InvalidInput("新增文件补丁缺少目标路径".into())
                })?;
                if read_virtual_file(&dst, &virtual_fs)?.is_some() {
                    all_clean = false;
                    statuses.push(DirectoryPatchFileStatus {
                        path: display_rel,
                        old_path: None,
                        action,
                        applied_hunks: 0,
                        rejected_hunks: fp.hunks.len().max(1),
                        clean: false,
                        message: Some(
                            "目标文件已存在，无法创建 / Target file already exists".into(),
                        ),
                    });
                    continue;
                }
                let res = apply_unified_patch_with("", fp, &apply_opts);
                if res.clean {
                    let new_bytes = res.output.into_bytes();
                    virtual_fs.insert(dst.clone(), Some(new_bytes.clone()));
                    staged_ops.push(StagedFsOp::WriteFile {
                        path: dst,
                        bytes: new_bytes,
                    });
                    statuses.push(DirectoryPatchFileStatus {
                        path: display_rel,
                        old_path: None,
                        action,
                        applied_hunks: res.applied_hunks.len(),
                        rejected_hunks: 0,
                        clean: true,
                        message: None,
                    });
                } else {
                    all_clean = false;
                    let msg = res
                        .rejected_hunks
                        .first()
                        .map(|r| r.message.clone())
                        .unwrap_or_else(|| "补丁块应用失败".into());
                    statuses.push(DirectoryPatchFileStatus {
                        path: display_rel,
                        old_path: None,
                        action,
                        applied_hunks: res.applied_hunks.len(),
                        rejected_hunks: res.rejected_hunks.len(),
                        clean: false,
                        message: Some(msg),
                    });
                }
            }
            DirectoryPatchAction::Delete => {
                let src = src_abs.ok_or_else(|| {
                    CoreError::InvalidInput("删除文件补丁缺少源路径".into())
                })?;
                let Some(orig_bytes) = read_virtual_file(&src, &virtual_fs)? else {
                    all_clean = false;
                    statuses.push(DirectoryPatchFileStatus {
                        path: display_rel,
                        old_path: None,
                        action,
                        applied_hunks: 0,
                        rejected_hunks: fp.hunks.len().max(1),
                        clean: false,
                        message: Some(
                            "待删除目标文件不存在 / Target file to delete does not exist".into(),
                        ),
                    });
                    continue;
                };
                if fp.hunks.is_empty() {
                    virtual_fs.insert(src.clone(), None);
                    staged_ops.push(StagedFsOp::DeleteFile { path: src });
                    statuses.push(DirectoryPatchFileStatus {
                        path: display_rel,
                        old_path: None,
                        action,
                        applied_hunks: 0,
                        rejected_hunks: 0,
                        clean: true,
                        message: None,
                    });
                } else {
                    let (raw_text, _, _, _) = decode_bytes_raw(&orig_bytes, None);
                    let res = apply_unified_patch_with(&raw_text, fp, &apply_opts);
                    if res.clean && res.output.is_empty() {
                        virtual_fs.insert(src.clone(), None);
                        staged_ops.push(StagedFsOp::DeleteFile { path: src });
                        statuses.push(DirectoryPatchFileStatus {
                            path: display_rel,
                            old_path: None,
                            action,
                            applied_hunks: res.applied_hunks.len(),
                            rejected_hunks: 0,
                            clean: true,
                            message: None,
                        });
                    } else {
                        all_clean = false;
                        let msg = if let Some(rej) = res.rejected_hunks.first() {
                            rej.message.clone()
                        } else {
                            "删除补丁未能清空目标文件全部内容 / Delete patch did not match full file content"
                                .into()
                        };
                        statuses.push(DirectoryPatchFileStatus {
                            path: display_rel,
                            old_path: None,
                            action,
                            applied_hunks: res.applied_hunks.len(),
                            rejected_hunks: res.rejected_hunks.len().max(1),
                            clean: false,
                            message: Some(msg),
                        });
                    }
                }
            }
            DirectoryPatchAction::Rename => {
                let src = src_abs.ok_or_else(|| {
                    CoreError::InvalidInput("重命名补丁缺少源路径".into())
                })?;
                let dst = dst_abs.ok_or_else(|| {
                    CoreError::InvalidInput("重命名补丁缺少目标路径".into())
                })?;
                let Some(orig_bytes) = read_virtual_file(&src, &virtual_fs)? else {
                    all_clean = false;
                    statuses.push(DirectoryPatchFileStatus {
                        path: display_rel,
                        old_path: old_rel_display,
                        action,
                        applied_hunks: 0,
                        rejected_hunks: fp.hunks.len().max(1),
                        clean: false,
                        message: Some(
                            "待重命名源文件不存在 / Source file for rename does not exist".into(),
                        ),
                    });
                    continue;
                };
                if dst != src && read_virtual_file(&dst, &virtual_fs)?.is_some() {
                    all_clean = false;
                    statuses.push(DirectoryPatchFileStatus {
                        path: display_rel,
                        old_path: old_rel_display,
                        action,
                        applied_hunks: 0,
                        rejected_hunks: fp.hunks.len().max(1),
                        clean: false,
                        message: Some(
                            "重命名目标文件已存在 / Destination file for rename already exists"
                                .into(),
                        ),
                    });
                    continue;
                }
                if fp.hunks.is_empty() {
                    let same_path = dst == src;
                    virtual_fs.insert(src.clone(), None);
                    virtual_fs.insert(dst.clone(), Some(orig_bytes.clone()));
                    staged_ops.push(StagedFsOp::WriteFile {
                        path: dst,
                        bytes: orig_bytes,
                    });
                    if !same_path {
                        staged_ops.push(StagedFsOp::DeleteFile { path: src });
                    }
                    statuses.push(DirectoryPatchFileStatus {
                        path: display_rel,
                        old_path: old_rel_display,
                        action,
                        applied_hunks: 0,
                        rejected_hunks: 0,
                        clean: true,
                        message: None,
                    });
                } else {
                    let (raw_text, enc_name, has_bom, _) = decode_bytes_raw(&orig_bytes, None);
                    let res = apply_unified_patch_with(&raw_text, fp, &apply_opts);
                    if res.clean {
                        let new_bytes = encode_patched_bytes(&res.output, &enc_name, has_bom);
                        let same_path = dst == src;
                        virtual_fs.insert(src.clone(), None);
                        virtual_fs.insert(dst.clone(), Some(new_bytes.clone()));
                        staged_ops.push(StagedFsOp::WriteFile {
                            path: dst,
                            bytes: new_bytes,
                        });
                        if !same_path {
                            staged_ops.push(StagedFsOp::DeleteFile { path: src });
                        }
                        statuses.push(DirectoryPatchFileStatus {
                            path: display_rel,
                            old_path: old_rel_display,
                            action,
                            applied_hunks: res.applied_hunks.len(),
                            rejected_hunks: 0,
                            clean: true,
                            message: None,
                        });
                    } else {
                        all_clean = false;
                        let msg = res
                            .rejected_hunks
                            .first()
                            .map(|r| r.message.clone())
                            .unwrap_or_else(|| "重命名补丁块应用失败".into());
                        statuses.push(DirectoryPatchFileStatus {
                            path: display_rel,
                            old_path: old_rel_display,
                            action,
                            applied_hunks: res.applied_hunks.len(),
                            rejected_hunks: res.rejected_hunks.len(),
                            clean: false,
                            message: Some(msg),
                        });
                    }
                }
            }
            DirectoryPatchAction::Modify => {
                let target = dst_abs.ok_or_else(|| {
                    CoreError::InvalidInput("修改补丁缺少目标路径".into())
                })?;
                let Some(orig_bytes) = read_virtual_file(&target, &virtual_fs)? else {
                    all_clean = false;
                    statuses.push(DirectoryPatchFileStatus {
                        path: display_rel,
                        old_path: None,
                        action,
                        applied_hunks: 0,
                        rejected_hunks: fp.hunks.len().max(1),
                        clean: false,
                        message: Some("目标文件不存在 / Target file does not exist".into()),
                    });
                    continue;
                };
                let (raw_text, enc_name, has_bom, _) = decode_bytes_raw(&orig_bytes, None);
                let res = apply_unified_patch_with(&raw_text, fp, &apply_opts);
                if res.clean {
                    let new_bytes = encode_patched_bytes(&res.output, &enc_name, has_bom);
                    virtual_fs.insert(target.clone(), Some(new_bytes.clone()));
                    staged_ops.push(StagedFsOp::WriteFile {
                        path: target,
                        bytes: new_bytes,
                    });
                    statuses.push(DirectoryPatchFileStatus {
                        path: display_rel,
                        old_path: None,
                        action,
                        applied_hunks: res.applied_hunks.len(),
                        rejected_hunks: 0,
                        clean: true,
                        message: None,
                    });
                } else {
                    all_clean = false;
                    let msg = res
                        .rejected_hunks
                        .first()
                        .map(|r| r.message.clone())
                        .unwrap_or_else(|| "补丁块应用失败".into());
                    statuses.push(DirectoryPatchFileStatus {
                        path: display_rel,
                        old_path: None,
                        action,
                        applied_hunks: res.applied_hunks.len(),
                        rejected_hunks: res.rejected_hunks.len(),
                        clean: false,
                        message: Some(msg),
                    });
                }
            }
        }
    }

    let files_total = statuses.len();
    let files_succeeded = statuses.iter().filter(|s| s.clean).count();
    let files_failed = files_total.saturating_sub(files_succeeded);
    let root_display = clean_display_path(&canonical_root);

    if dry_run || !all_clean {
        return Ok(DirectoryPatchResult {
            root_dir: root_display,
            dry_run,
            reverse,
            clean: all_clean,
            applied: false,
            rolled_back: !dry_run && !all_clean,
            files_total,
            files_succeeded,
            files_failed,
            files: statuses,
        });
    }

    commit_staged_ops_with_hook(&canonical_root, &staged_ops, |_| Ok(()))?;

    Ok(DirectoryPatchResult {
        root_dir: root_display,
        dry_run: false,
        reverse,
        clean: true,
        applied: true,
        rolled_back: false,
        files_total,
        files_succeeded,
        files_failed,
        files: statuses,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchVisualRow {
    pub kind: DiffRowKind,
    pub old_line_no: Option<usize>,
    pub new_line_no: Option<usize>,
    pub old_text: Option<String>,
    pub new_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_spans: Option<Vec<InlineSpan>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_spans: Option<Vec<InlineSpan>>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub old_no_newline: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub new_no_newline: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchVisualHunk {
    pub index: usize,
    pub header: String,
    pub section: String,
    pub old_start: usize,
    pub old_count: usize,
    pub new_start: usize,
    pub new_count: usize,
    pub added_lines: usize,
    pub removed_lines: usize,
    pub rows: Vec<PatchVisualRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchVisualFile {
    pub old_path: String,
    pub new_path: String,
    /// One of `"added"`, `"deleted"`, `"modified"`, or `"renamed"`.
    pub status: String,
    pub is_binary: bool,
    pub added_lines: usize,
    pub removed_lines: usize,
    pub header: Vec<String>,
    pub hunks: Vec<PatchVisualHunk>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchVisualPreview {
    pub total_files: usize,
    pub total_added_lines: usize,
    pub total_removed_lines: usize,
    pub files: Vec<PatchVisualFile>,
}

fn flush_patch_change_block(
    rows: &mut Vec<PatchVisualRow>,
    rem_buf: &mut Vec<(usize, &PatchLine)>,
    add_buf: &mut Vec<(usize, &PatchLine)>,
    inline_budget_used: &mut usize,
) {
    let pair_len = rem_buf.len().max(add_buf.len());
    for k in 0..pair_len {
        match (rem_buf.get(k), add_buf.get(k)) {
            (Some(&(old_ln, rl)), Some(&(new_ln, al))) => {
                let (old_spans, new_spans) = if *inline_budget_used < MAX_PATCH_VISUAL_INLINE_LINES
                    && rl.text.len() <= 4096
                    && al.text.len() <= 4096
                {
                    *inline_budget_used += 1;
                    let (ls, rs) = compute_inline_spans(&rl.text, &al.text);
                    (Some(ls), Some(rs))
                } else {
                    (None, None)
                };
                rows.push(PatchVisualRow {
                    kind: DiffRowKind::Changed,
                    old_line_no: Some(old_ln),
                    new_line_no: Some(new_ln),
                    old_text: Some(rl.text.clone()),
                    new_text: Some(al.text.clone()),
                    old_spans,
                    new_spans,
                    old_no_newline: rl.no_newline,
                    new_no_newline: al.no_newline,
                });
            }
            (Some(&(old_ln, rl)), None) => {
                rows.push(PatchVisualRow {
                    kind: DiffRowKind::LeftOnly,
                    old_line_no: Some(old_ln),
                    new_line_no: None,
                    old_text: Some(rl.text.clone()),
                    new_text: None,
                    old_spans: None,
                    new_spans: None,
                    old_no_newline: rl.no_newline,
                    new_no_newline: false,
                });
            }
            (None, Some(&(new_ln, al))) => {
                rows.push(PatchVisualRow {
                    kind: DiffRowKind::RightOnly,
                    old_line_no: None,
                    new_line_no: Some(new_ln),
                    old_text: None,
                    new_text: Some(al.text.clone()),
                    old_spans: None,
                    new_spans: None,
                    old_no_newline: false,
                    new_no_newline: al.no_newline,
                });
            }
            (None, None) => {}
        }
    }
    rem_buf.clear();
    add_buf.clear();
}

/// Converts any parsed unified / Git `.patch` or `.diff` text directly into a per-file
/// side-by-side visual diff preview (with aligned rows and intra-line character highlights)
/// without needing any original target files on disk.
pub fn build_patch_side_by_side_preview(patch_text: &str) -> CoreResult<PatchVisualPreview> {
    let parsed = parse_unified_patch(patch_text)
        .map_err(|e| CoreError::ParseError(e.to_string()))?;

    let mut files: Vec<PatchVisualFile> = Vec::with_capacity(parsed.files.len());
    let mut total_added_lines = 0usize;
    let mut total_removed_lines = 0usize;
    let mut inline_budget_used = 0usize;

    for fp in &parsed.files {
        let status = if fp.is_new_file || fp.old_path == "/dev/null" {
            "added"
        } else if fp.is_deleted_file || fp.new_path == "/dev/null" {
            "deleted"
        } else if is_rename_patch(fp) {
            "renamed"
        } else {
            "modified"
        }
        .to_string();

        let is_binary = is_binary_patch(fp);
        let mut file_added = 0usize;
        let mut file_removed = 0usize;
        let mut visual_hunks: Vec<PatchVisualHunk> = Vec::with_capacity(fp.hunks.len());

        for (hunk_idx, hunk) in fp.hunks.iter().enumerate() {
            let mut header = format!(
                "@@ -{},{} +{},{} @@",
                hunk.old_start, hunk.old_count, hunk.new_start, hunk.new_count
            );
            if !hunk.section.is_empty() {
                header.push(' ');
                header.push_str(&hunk.section);
            }

            let mut old_ln = hunk.old_start.max(1);
            let mut new_ln = hunk.new_start.max(1);
            let mut hunk_added = 0usize;
            let mut hunk_removed = 0usize;
            let mut rows: Vec<PatchVisualRow> = Vec::with_capacity(hunk.lines.len());
            let mut rem_buf: Vec<(usize, &PatchLine)> = Vec::new();
            let mut add_buf: Vec<(usize, &PatchLine)> = Vec::new();

            for line in &hunk.lines {
                match line.kind {
                    PatchLineKind::Context => {
                        if !rem_buf.is_empty() || !add_buf.is_empty() {
                            flush_patch_change_block(
                                &mut rows,
                                &mut rem_buf,
                                &mut add_buf,
                                &mut inline_budget_used,
                            );
                        }
                        rows.push(PatchVisualRow {
                            kind: DiffRowKind::Equal,
                            old_line_no: Some(old_ln),
                            new_line_no: Some(new_ln),
                            old_text: Some(line.text.clone()),
                            new_text: Some(line.text.clone()),
                            old_spans: None,
                            new_spans: None,
                            old_no_newline: line.no_newline,
                            new_no_newline: line.no_newline,
                        });
                        old_ln += 1;
                        new_ln += 1;
                    }
                    PatchLineKind::Remove => {
                        if !add_buf.is_empty() {
                            flush_patch_change_block(
                                &mut rows,
                                &mut rem_buf,
                                &mut add_buf,
                                &mut inline_budget_used,
                            );
                        }
                        rem_buf.push((old_ln, line));
                        old_ln += 1;
                        hunk_removed += 1;
                    }
                    PatchLineKind::Add => {
                        add_buf.push((new_ln, line));
                        new_ln += 1;
                        hunk_added += 1;
                    }
                }
            }

            if !rem_buf.is_empty() || !add_buf.is_empty() {
                flush_patch_change_block(
                    &mut rows,
                    &mut rem_buf,
                    &mut add_buf,
                    &mut inline_budget_used,
                );
            }

            file_added += hunk_added;
            file_removed += hunk_removed;
            visual_hunks.push(PatchVisualHunk {
                index: hunk_idx,
                header,
                section: hunk.section.clone(),
                old_start: hunk.old_start,
                old_count: hunk.old_count,
                new_start: hunk.new_start,
                new_count: hunk.new_count,
                added_lines: hunk_added,
                removed_lines: hunk_removed,
                rows,
            });
        }

        total_added_lines += file_added;
        total_removed_lines += file_removed;
        files.push(PatchVisualFile {
            old_path: fp.old_path.clone(),
            new_path: fp.new_path.clone(),
            status,
            is_binary,
            added_lines: file_added,
            removed_lines: file_removed,
            header: fp.header.clone(),
            hunks: visual_hunks,
        });
    }

    Ok(PatchVisualPreview {
        total_files: files.len(),
        total_added_lines,
        total_removed_lines,
        files,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::export_unified_patch;

    #[test]
    fn parses_multi_file_git_patch_with_no_newline() {
        let patch = "\
diff --git a/src/foo.rs b/src/foo.rs
index 1111111..2222222 100644
--- a/src/foo.rs\t2026-01-01 00:00:00 +0000
+++ b/src/foo.rs\t2026-01-02 00:00:00 +0000
@@ -1,3 +1,4 @@ fn main()
 fn main() {
-    println!(\"old\");
+    println!(\"new\");
+    println!(\"extra\");
 }
\\ No newline at end of file
diff --git a/src/new.txt b/src/new.txt
new file mode 100644
--- /dev/null
+++ b/src/new.txt
@@ -0,0 +1,2 @@
+hello
+world
";
        let parsed = parse_unified_patch(patch).expect("valid patch");
        assert_eq!(parsed.files.len(), 2);

        let f0 = &parsed.files[0];
        assert_eq!(f0.old_path, "src/foo.rs");
        assert_eq!(f0.new_path, "src/foo.rs");
        assert!(!f0.is_new_file);
        assert!(!f0.is_deleted_file);
        assert_eq!(f0.hunks.len(), 1);
        assert_eq!(f0.hunks[0].section, "fn main()");
        assert_eq!(f0.hunks[0].lines.len(), 5);
        assert!(f0.hunks[0].lines.last().unwrap().no_newline);

        let f1 = &parsed.files[1];
        assert_eq!(f1.old_path, "/dev/null");
        assert_eq!(f1.new_path, "src/new.txt");
        assert!(f1.is_new_file);
        assert_eq!(f1.hunks[0].old_start, 0);
        assert_eq!(f1.hunks[0].old_count, 0);
        assert_eq!(f1.hunks[0].new_count, 2);
    }

    #[test]
    fn round_trips_export_unified_patch_and_handles_no_newline() {
        let orig = "alpha\nbeta\ngamma\ndelta\nepsilon\n";
        let target = "alpha\nbeta_mod\ngamma\ndelta\nepsilon\nzeta\n";
        let patch_str = export_unified_patch("a/demo.txt", "b/demo.txt", orig, target, 2);
        let res = apply_patch_text(orig, &patch_str, 0, &PatchApplyOptions::default()).unwrap();
        assert!(res.clean);
        assert_eq!(res.output, target);
        assert!(res.ends_with_newline);

        // Removing trailing newline via `\ No newline at end of file`
        let patch_no_nl = "\
--- a/f.txt
+++ b/f.txt
@@ -1,2 +1,2 @@
 alpha
-beta
+beta2
\\ No newline at end of file
";
        let res2 = apply_patch_text(
            "alpha\nbeta\n",
            patch_no_nl,
            0,
            &PatchApplyOptions::default(),
        )
        .unwrap();
        assert!(res2.clean);
        assert_eq!(res2.output, "alpha\nbeta2");
        assert!(!res2.ends_with_newline);
    }

    #[test]
    fn applies_hunk_with_positive_and_negative_offset() {
        let original = "intro1\nintro2\nintro3\nline1\nline2\nline3\nline4\nline5\n";
        let patch = "\
--- a/doc.txt
+++ b/doc.txt
@@ -1,5 +1,5 @@
 line1
 line2
-line3
+line3_patched
 line4
 line5
";
        let res = apply_patch_text(original, patch, 0, &PatchApplyOptions::default()).unwrap();
        assert!(res.clean);
        assert_eq!(res.applied_hunks.len(), 1);
        assert_eq!(res.applied_hunks[0].offset, 3);
        assert_eq!(res.applied_hunks[0].applied_at, 4);
        assert_eq!(res.max_offset, 3);
        assert!(res.output.contains("line3_patched"));
    }

    #[test]
    fn applies_hunk_with_fuzz_and_rejects_when_fuzz_zero() {
        let original = "changed_before\nctx1\nold_body\nctx2\nchanged_after\n";
        let patch = "\
--- a/code.rs
+++ b/code.rs
@@ -1,5 +1,5 @@
 orig_before
 ctx1
-old_body
+new_body
 ctx2
 orig_after
";
        let parsed = parse_unified_patch(patch).unwrap();
        let strict = apply_unified_patch_with(
            original,
            &parsed.files[0],
            &PatchApplyOptions {
                fuzz: 0,
                ..Default::default()
            },
        );
        assert!(!strict.clean);
        assert_eq!(strict.rejected_hunks.len(), 1);
        assert_eq!(
            strict.rejected_hunks[0].reason,
            PatchRejectReason::ContextMismatch
        );

        let fuzzy = apply_unified_patch_with(
            original,
            &parsed.files[0],
            &PatchApplyOptions {
                fuzz: 2,
                ..Default::default()
            },
        );
        assert!(fuzzy.clean);
        assert_eq!(fuzzy.max_fuzz, 1);
        assert_eq!(fuzzy.applied_hunks[0].fuzz, 1);
        assert_eq!(
            fuzzy.output,
            "changed_before\nctx1\nnew_body\nctx2\nchanged_after\n"
        );
    }

    #[test]
    fn reports_already_applied_and_supports_partial_apply_and_reverse() {
        let already = "a\nnew_b\nc\n";
        let patch = "\
--- a/f.txt
+++ b/f.txt
@@ -1,3 +1,3 @@
 a
-old_b
+new_b
 c
";
        let res = apply_patch_text(already, patch, 0, &PatchApplyOptions::default()).unwrap();
        assert!(!res.clean);
        assert_eq!(res.rejected_hunks.len(), 1);
        assert_eq!(
            res.rejected_hunks[0].reason,
            PatchRejectReason::AlreadyApplied
        );

        // Reverse apply restores old_b
        let rev = apply_patch_text(
            already,
            patch,
            0,
            &PatchApplyOptions {
                reverse: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(rev.clean);
        assert_eq!(rev.output, "a\nold_b\nc\n");

        // Partial apply: 2 hunks, 1st succeeds, 2nd fails
        let partial_orig = "l1\nl2\nl3\nl4\nl5\nl6\nl7\n";
        let partial_patch = "\
--- a/p.txt
+++ b/p.txt
@@ -1,3 +1,3 @@
 l1
-l2
+l2_ok
 l3
@@ -5,3 +5,3 @@
 l5
-NONEXISTENT
+l6_bad
 l7
";
        let partial = apply_patch_text(
            partial_orig,
            partial_patch,
            0,
            &PatchApplyOptions::default(),
        )
        .unwrap();
        assert!(!partial.clean);
        assert_eq!(partial.applied_hunks.len(), 1);
        assert_eq!(partial.rejected_hunks.len(), 1);
        assert!(partial.output.contains("l2_ok"));
    }

    #[test]
    fn handles_removed_line_starting_with_dashes_inside_hunk() {
        let orig = "title\n-- old divider\nbody\n";
        let patch = "\
--- a/doc.md
+++ b/doc.md
@@ -1,3 +1,3 @@
 title
--- old divider
+++ new divider
 body
";
        let res = apply_patch_text(orig, patch, 0, &PatchApplyOptions::default()).unwrap();
        assert!(res.clean);
        assert_eq!(res.output, "title\n++ new divider\nbody\n");
    }

    #[test]
    fn rejects_crafted_oom_hunk_count_without_allocating() {
        let evil = "--- a/x.txt\n+++ b/x.txt\n@@ -1,9999999999 +1,1 @@\n-a\n+b\n";
        let err = parse_unified_patch(evil).expect_err("must reject impossible hunk line count");
        assert!(
            err.to_string().contains("exceeds remaining"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn directory_batch_patch_create_modify_delete_rename_reverse_and_rollback() {
        let dir = std::env::temp_dir().join(format!(
            "cleardiff-dirpatch-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).unwrap();

        fs::write(dir.join("src/app.rs"), "fn main() {\n    old_call();\n}\n").unwrap();
        fs::write(dir.join("src/obsolete.txt"), "remove line 1\nremove line 2\n").unwrap();
        fs::write(dir.join("src/legacy.rs"), "pub fn work() {\n    v1();\n}\n").unwrap();

        let patch = "\
diff --git a/src/app.rs b/src/app.rs
--- a/src/app.rs
+++ b/src/app.rs
@@ -1,3 +1,3 @@
 fn main() {
-    old_call();
+    new_call();
 }
diff --git a/src/created.txt b/src/created.txt
new file mode 100644
--- /dev/null
+++ b/src/created.txt
@@ -0,0 +1,2 @@
+created line 1
+created line 2
diff --git a/src/obsolete.txt b/src/obsolete.txt
deleted file mode 100644
--- a/src/obsolete.txt
+++ /dev/null
@@ -1,2 +0,0 @@
-remove line 1
-remove line 2
diff --git a/src/legacy.rs b/src/modern.rs
similarity index 80%
rename from src/legacy.rs
rename to src/modern.rs
--- a/src/legacy.rs
+++ b/src/modern.rs
@@ -1,3 +1,3 @@
 pub fn work() {
-    v1();
+    v2();
 }
";

        // 1. Dry-run validates all 4 files cleanly without mutating disk.
        let dry = apply_patch_to_directory(&dir, patch, true, false).unwrap();
        assert!(dry.clean);
        assert!(dry.dry_run);
        assert!(!dry.applied);
        assert_eq!(dry.files_total, 4);
        assert_eq!(dry.files_succeeded, 4);
        assert!(!dir.join("src/created.txt").exists());
        assert!(dir.join("src/obsolete.txt").exists());
        assert!(dir.join("src/legacy.rs").exists());

        // 2. Real apply creates, modifies, deletes, and renames atomically.
        let applied = apply_patch_to_directory(&dir, patch, false, false).unwrap();
        assert!(applied.clean);
        assert!(applied.applied);
        assert!(!applied.rolled_back);
        assert_eq!(
            fs::read_to_string(dir.join("src/app.rs")).unwrap(),
            "fn main() {\n    new_call();\n}\n"
        );
        assert_eq!(
            fs::read_to_string(dir.join("src/created.txt")).unwrap(),
            "created line 1\ncreated line 2\n"
        );
        assert!(!dir.join("src/obsolete.txt").exists());
        assert!(!dir.join("src/legacy.rs").exists());
        assert_eq!(
            fs::read_to_string(dir.join("src/modern.rs")).unwrap(),
            "pub fn work() {\n    v2();\n}\n"
        );

        // 3. Reverse apply restores the exact initial directory state.
        let reversed = apply_patch_to_directory(&dir, patch, false, true).unwrap();
        assert!(reversed.clean);
        assert!(reversed.applied);
        assert_eq!(
            fs::read_to_string(dir.join("src/app.rs")).unwrap(),
            "fn main() {\n    old_call();\n}\n"
        );
        assert!(!dir.join("src/created.txt").exists());
        assert_eq!(
            fs::read_to_string(dir.join("src/obsolete.txt")).unwrap(),
            "remove line 1\nremove line 2\n"
        );
        assert_eq!(
            fs::read_to_string(dir.join("src/legacy.rs")).unwrap(),
            "pub fn work() {\n    v1();\n}\n"
        );
        assert!(!dir.join("src/modern.rs").exists());

        // 4. Atomic preflight abort: when file #2 fails a hunk, file #1 is NOT modified on disk.
        let failing_patch = "\
--- a/src/app.rs
+++ b/src/app.rs
@@ -1,3 +1,3 @@
 fn main() {
-    old_call();
+    should_never_land();
 }
--- a/src/legacy.rs
+++ b/src/legacy.rs
@@ -1,3 +1,3 @@
 pub fn work() {
-    NONEXISTENT_LINE();
+    v3();
 }
";
        let failed = apply_patch_to_directory(&dir, failing_patch, false, false).unwrap();
        assert!(!failed.clean);
        assert!(!failed.applied);
        assert!(failed.rolled_back);
        assert_eq!(failed.files_succeeded, 1);
        assert_eq!(failed.files_failed, 1);
        assert_eq!(
            fs::read_to_string(dir.join("src/app.rs")).unwrap(),
            "fn main() {\n    old_call();\n}\n"
        );

        // 5. Mid-commit I/O failure rolls back earlier writes, deletions, created files & dirs completely.
        let canon_root = fs::canonicalize(&dir).unwrap();
        let staged = vec![
            StagedFsOp::WriteFile {
                path: canon_root.join("src/app.rs"),
                bytes: b"mutated\n".to_vec(),
            },
            StagedFsOp::DeleteFile {
                path: canon_root.join("src/obsolete.txt"),
            },
            StagedFsOp::WriteFile {
                path: canon_root.join("nested_new/file.txt"),
                bytes: b"created\n".to_vec(),
            },
            StagedFsOp::WriteFile {
                path: canon_root.join("src/legacy.rs"),
                bytes: b"never_written\n".to_vec(),
            },
        ];
        let err = commit_staged_ops_with_hook(&canon_root, &staged, |idx| {
            if idx == 3 {
                Err(io::Error::other("simulated disk failure"))
            } else {
                Ok(())
            }
        })
        .expect_err("simulated commit error must fail and trigger rollback");
        assert!(err.to_string().contains("simulated disk failure"));
        assert_eq!(
            fs::read_to_string(dir.join("src/app.rs")).unwrap(),
            "fn main() {\n    old_call();\n}\n"
        );
        assert_eq!(
            fs::read_to_string(dir.join("src/obsolete.txt")).unwrap(),
            "remove line 1\nremove line 2\n"
        );
        assert!(!dir.join("nested_new/file.txt").exists());
        assert!(!dir.join("nested_new").exists());

        // 6. Path traversal rejection.
        let evil_patch = "\
--- /dev/null
+++ b/../escape.txt
@@ -0,0 +1,1 @@
+evil
";
        let sec_err = apply_patch_to_directory(&dir, evil_patch, false, false)
            .expect_err("path traversal must be rejected");
        assert!(matches!(sec_err, CoreError::PermissionDenied(_)));

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn directory_batch_patch_rejects_symlink_escape() {
        use std::os::unix::fs::symlink;

        let base = std::env::temp_dir().join(format!(
            "cleardiff-dirpatch-sym-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        let root = base.join("repo");
        let outside = base.join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("secret.txt"), "safe\n").unwrap();
        symlink(&outside, root.join("linkdir")).unwrap();

        let patch = "\
--- a/linkdir/secret.txt
+++ b/linkdir/secret.txt
@@ -1,1 +1,1 @@
-safe
+pwned
";
        let err = apply_patch_to_directory(&root, patch, false, false)
            .expect_err("symlink escape must be rejected");
        assert!(matches!(err, CoreError::PermissionDenied(_)));
        assert_eq!(fs::read_to_string(outside.join("secret.txt")).unwrap(), "safe\n");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn builds_standalone_side_by_side_visual_preview_for_multi_file_git_patch() {
        let patch = "\
diff --git a/src/lib.rs b/src/lib.rs
index 1111111..2222222 100644
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -10,4 +10,5 @@ pub fn compute()
 let a = 1;
-let b = old_value;
-let dropped = true;
+let b = new_value;
+let added1 = 10;
+let added2 = 20;
 return a + b;
\\ No newline at end of file
diff --git a/src/new_mod.rs b/src/new_mod.rs
new file mode 100644
--- /dev/null
+++ b/src/new_mod.rs
@@ -0,0 +1,2 @@
+pub fn hi() {}
+pub fn bye() {}
diff --git a/src/gone.txt b/src/gone.txt
deleted file mode 100644
--- a/src/gone.txt
+++ /dev/null
@@ -1,1 +0,0 @@
-obsolete
diff --git a/src/old_name.rs b/src/new_name.rs
similarity index 100%
rename from src/old_name.rs
rename to src/new_name.rs
diff --git a/assets/logo.png b/assets/logo.png
index 3333333..4444444 100644
Binary files a/assets/logo.png and b/assets/logo.png differ
";

        let preview = build_patch_side_by_side_preview(patch).expect("valid visual preview");
        assert_eq!(preview.total_files, 5);
        assert_eq!(preview.total_added_lines, 5);
        assert_eq!(preview.total_removed_lines, 3);

        // File 0: modified with paired Changed rows + intra-line spans + trailing RightOnly
        let f0 = &preview.files[0];
        assert_eq!(f0.status, "modified");
        assert!(!f0.is_binary);
        assert_eq!(f0.added_lines, 3);
        assert_eq!(f0.removed_lines, 2);
        assert_eq!(f0.hunks.len(), 1);
        let h0 = &f0.hunks[0];
        assert_eq!(h0.header, "@@ -10,4 +10,5 @@ pub fn compute()");
        assert_eq!(h0.rows.len(), 5);
        assert_eq!(h0.rows[0].kind, DiffRowKind::Equal);
        assert_eq!(h0.rows[0].old_line_no, Some(10));
        assert_eq!(h0.rows[0].new_line_no, Some(10));

        // Row 1 pairs `-let b = old_value;` with `+let b = new_value;` and computes inline spans
        assert_eq!(h0.rows[1].kind, DiffRowKind::Changed);
        assert_eq!(h0.rows[1].old_line_no, Some(11));
        assert_eq!(h0.rows[1].new_line_no, Some(11));
        let old_spans = h0.rows[1].old_spans.as_ref().expect("inline old spans");
        let new_spans = h0.rows[1].new_spans.as_ref().expect("inline new spans");
        assert!(old_spans.iter().any(|s| s.changed && s.text.contains("old")));
        assert!(new_spans.iter().any(|s| s.changed && s.text.contains("new")));

        // Row 2 pairs `-let dropped = true;` with `+let added1 = 10;`
        assert_eq!(h0.rows[2].kind, DiffRowKind::Changed);
        // Row 3 is unmatched `+let added2 = 20;` -> RightOnly
        assert_eq!(h0.rows[3].kind, DiffRowKind::RightOnly);
        assert_eq!(h0.rows[3].old_line_no, None);
        assert_eq!(h0.rows[3].new_line_no, Some(13));
        // Row 4 is context with `\ No newline at end of file`
        assert_eq!(h0.rows[4].kind, DiffRowKind::Equal);
        assert!(h0.rows[4].old_no_newline);
        assert!(h0.rows[4].new_no_newline);

        // File 1: added
        assert_eq!(preview.files[1].status, "added");
        assert_eq!(preview.files[1].added_lines, 2);
        assert_eq!(preview.files[1].hunks[0].rows[0].kind, DiffRowKind::RightOnly);

        // File 2: deleted
        assert_eq!(preview.files[2].status, "deleted");
        assert_eq!(preview.files[2].removed_lines, 1);
        assert_eq!(preview.files[2].hunks[0].rows[0].kind, DiffRowKind::LeftOnly);

        // File 3: pure rename
        assert_eq!(preview.files[3].status, "renamed");
        assert_eq!(preview.files[3].old_path, "src/old_name.rs");
        assert_eq!(preview.files[3].new_path, "src/new_name.rs");
        assert!(preview.files[3].hunks.is_empty());

        // File 4: binary
        assert_eq!(preview.files[4].status, "modified");
        assert!(preview.files[4].is_binary);
        assert!(preview.files[4].hunks.is_empty());

        // Invalid patch returns CoreError::ParseError
        let err = build_patch_side_by_side_preview("not a patch at all")
            .expect_err("invalid patch must error");
        assert!(matches!(err, CoreError::ParseError(_)));

        // Standalone diff -u without `diff --git` + delete-heavy block + standalone binary line
        let plain_diff = "\
--- a/notes.txt
+++ b/notes.txt
@@ -1,4 +1,2 @@
 keep
-del_1
-del_2
-del_3
+rep_1
Binary files a/raw.bin and b/raw.bin differ
";
        let plain_preview =
            build_patch_side_by_side_preview(plain_diff).expect("plain unified diff preview");
        assert_eq!(plain_preview.total_files, 2);
        let rows = &plain_preview.files[0].hunks[0].rows;
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].kind, DiffRowKind::Equal);
        assert_eq!(rows[1].kind, DiffRowKind::Changed);
        assert_eq!(rows[2].kind, DiffRowKind::LeftOnly);
        assert_eq!(rows[3].kind, DiffRowKind::LeftOnly);
        assert!(plain_preview.files[1].is_binary);
        assert_eq!(plain_preview.files[1].old_path, "raw.bin");
    }
}
