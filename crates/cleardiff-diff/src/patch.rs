use std::fmt;

use serde::{Deserialize, Serialize};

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
        if let Some(fp) = current.as_mut() {
            if fp.hunks.is_empty() && is_git_metadata_line(line) {
                if line.starts_with("new file mode") {
                    fp.is_new_file = true;
                } else if line.starts_with("deleted file mode") {
                    fp.is_deleted_file = true;
                }
                fp.header.push(line.to_string());
                i += 1;
                continue;
            }
        } else if line.starts_with("Index: ") || line.starts_with("====") {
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
}
