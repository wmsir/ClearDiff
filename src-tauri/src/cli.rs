//! Headless command-line automation for CI/CD and batch scripting.
//!
//! ```text
//! ClearDiff --report <out.(html|patch|diff|csv)|-> [--kind text|folder|table|hex|picture|git]
//!           [--rules ignore-case,ignore-ws,...] [--include <globs>] [--exclude <globs>]
//!           [--quiet] [--exit-code] <left> <right>
//! ClearDiff --exit-code [--quiet] <left> <right>
//! ```
//!
//! Exit codes (with `--exit-code`): `0` identical, `1` different, `2` error.
//! Without `--exit-code` a successful run always returns `0` and errors return `2`.
//! When none of the headless flags are present the GUI starts as before.

use std::fmt::Write as _;
use std::io::{Read as _, Write as _};
use std::path::{Component, Path, PathBuf};

use cleardiff_core::encoding::MAX_TEXT_FILE_BYTES;
use cleardiff_core::{
    atomic_write_bytes, clean_display_path, decode_bytes_raw, detect_session_kind,
    document_format_of_path, read_text_file, resolve_user_path, validate_path, SessionKind,
};
use cleardiff_diff::{
    diff_texts, export_text_diff_html, export_unified_patch, DiffAlgorithmKind, DiffRowKind,
    TextDiffOptions, WhitespaceRule,
};
use cleardiff_fs::{
    compare_folders, export_folder_diff_csv, export_folder_diff_html, CompareCriteria,
    FolderCompareOptions, FolderDiffStatus,
};
use cleardiff_git::{
    compare_git_refs, compare_git_refs_merge_base, export_git_diff_html, export_git_diff_patch,
    REF_WORKING_TREE,
};
use cleardiff_hex::scan_hex_diff;
use cleardiff_media::compare_images;
use cleardiff_table::{
    compare_table_files, export_table_diff_csv, export_table_diff_html, TableCompareOptions,
};

pub const EXIT_IDENTICAL: i32 = 0;
pub const EXIT_DIFFERENT: i32 = 1;
pub const EXIT_ERROR: i32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CliKind {
    Text,
    Folder,
    Table,
    Hex,
    Picture,
    Git,
}

impl CliKind {
    fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "text" | "txt" => Ok(Self::Text),
            "folder" | "dir" | "directory" => Ok(Self::Folder),
            "table" | "csv" | "excel" => Ok(Self::Table),
            "hex" | "binary" | "bin" => Ok(Self::Hex),
            "picture" | "image" | "img" => Ok(Self::Picture),
            "git" => Ok(Self::Git),
            other => Err(format!(
                "unknown --kind '{other}' (expected text|folder|table|hex|picture|git)"
            )),
        }
    }

    fn from_session(kind: SessionKind) -> Self {
        match kind {
            SessionKind::FolderCompare | SessionKind::FolderSync | SessionKind::FolderMerge => {
                Self::Folder
            }
            SessionKind::TextCompare | SessionKind::TextMerge | SessionKind::PatchApply => {
                Self::Text
            }
            SessionKind::TableCompare => Self::Table,
            SessionKind::HexCompare => Self::Hex,
            SessionKind::PictureCompare => Self::Picture,
            SessionKind::GitCompare => Self::Git,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Folder => "folder",
            Self::Table => "table",
            Self::Hex => "hex",
            Self::Picture => "picture",
            Self::Git => "git",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportFormat {
    Html,
    Patch,
    Csv,
}

impl ReportFormat {
    fn from_path(path: &str) -> Result<Self, String> {
        if path == "-" {
            return Ok(Self::Patch);
        }
        let ext = Path::new(path)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        match ext.as_str() {
            "html" | "htm" => Ok(Self::Html),
            "patch" | "diff" | "txt" => Ok(Self::Patch),
            "csv" => Ok(Self::Csv),
            other => Err(format!(
                "unsupported report extension '.{other}' (expected .html, .patch/.diff or .csv)"
            )),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CliOptions {
    pub report: Option<String>,
    pub format: Option<String>,
    pub kind: Option<String>,
    pub rules: Vec<String>,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub quiet: bool,
    pub exit_code: bool,
    pub help: bool,
    pub version: bool,
    pub positional: Vec<String>,
}

const HEADLESS_FLAGS: &[&str] = &[
    "--report",
    "-o",
    "--quiet",
    "-q",
    "--exit-code",
    "--help",
    "-h",
    "/?",
    "--version",
    "-V",
];

/// Returns true when the raw process arguments request headless mode.
/// Stops scanning flags after `--` so filenames starting with `--` never trigger headless mode.
pub fn wants_headless(args: &[String]) -> bool {
    for a in args {
        if a == "--" {
            break;
        }
        let key = a.split_once('=').map(|(k, _)| k).unwrap_or(a.as_str());
        if HEADLESS_FLAGS.contains(&key) {
            return true;
        }
    }
    false
}

fn split_list(raw: &str) -> Vec<String> {
    raw.split([',', ';'])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Parses headless arguments (excluding argv[0]).
pub fn parse_args(args: &[String]) -> Result<CliOptions, String> {
    let mut opts = CliOptions::default();
    let mut after_double_dash = false;
    let mut i = 0;
    while i < args.len() {
        let raw = &args[i];
        if after_double_dash {
            opts.positional.push(raw.clone());
            i += 1;
            continue;
        }
        if raw == "--" {
            after_double_dash = true;
            i += 1;
            continue;
        }
        let (key, inline_val) = match raw.split_once('=') {
            Some((k, v)) if k.starts_with("--") => (k.to_string(), Some(v.to_string())),
            _ => (raw.clone(), None),
        };
        let mut take_value = |name: &str| -> Result<String, String> {
            if let Some(v) = inline_val.clone() {
                return Ok(v);
            }
            i += 1;
            args.get(i)
                .cloned()
                .ok_or_else(|| format!("missing value for {name}"))
        };
        match key.as_str() {
            "--report" | "-o" => opts.report = Some(take_value("--report")?),
            "--format" => opts.format = Some(take_value("--format")?),
            "--kind" | "-k" => opts.kind = Some(take_value("--kind")?),
            "--rules" | "-r" => opts.rules.extend(split_list(&take_value("--rules")?)),
            "--include" => opts.include.extend(split_list(&take_value("--include")?)),
            "--exclude" => opts.exclude.extend(split_list(&take_value("--exclude")?)),
            "--quiet" | "-q" => opts.quiet = true,
            "--exit-code" => opts.exit_code = true,
            "--help" | "-h" | "/?" => opts.help = true,
            "--version" | "-V" => opts.version = true,
            _ if key.starts_with("--") => return Err(format!("unknown option '{key}'")),
            _ if key.starts_with("-psn_") => {}
            _ => opts.positional.push(raw.clone()),
        }
        i += 1;
    }
    Ok(opts)
}

/// Result of one headless comparison.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadlessOutcome {
    pub identical: bool,
    pub summary: String,
    pub report: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct Rules {
    text: TextDiffOptions,
    criteria: Option<CompareCriteria>,
    tolerance: Option<f64>,
    ignore_alpha: bool,
    key_columns: Vec<usize>,
}

fn parse_rules(raw: &[String]) -> Result<Rules, String> {
    let mut rules = Rules::default();
    for rule in raw {
        let norm = rule.trim().to_ascii_lowercase().replace('_', "-");
        let (name, value) = match norm.split_once('=') {
            Some((n, v)) => (n.to_string(), Some(v.to_string())),
            None => (norm.clone(), None),
        };
        match name.as_str() {
            "ignore-case" | "case" => rules.text.ignore_case = true,
            "ignore-ws" | "ignore-whitespace" | "ignore-all-ws" => {
                rules.text.whitespace = WhitespaceRule::IgnoreAll
            }
            "ignore-ws-change" | "ignore-ws-changes" => {
                rules.text.whitespace = WhitespaceRule::IgnoreChanges
            }
            "ignore-leading-ws" => rules.text.whitespace = WhitespaceRule::IgnoreLeading,
            "ignore-trailing-ws" => rules.text.whitespace = WhitespaceRule::IgnoreTrailing,
            "ignore-blank-lines" | "ignore-blank" => rules.text.ignore_blank_lines = true,
            "ignore-eol" | "ignore-line-endings" => rules.text.ignore_line_endings = true,
            "strict-eol" => rules.text.ignore_line_endings = false,
            "ignore-comments" => rules.text.ignore_comments = true,
            "ignore-numbers" => rules.text.ignore_numbers = true,
            "patience" => rules.text.algorithm = DiffAlgorithmKind::Patience,
            "myers" => rules.text.algorithm = DiffAlgorithmKind::Myers,
            "unimportant" | "regex" => {
                let v = value.clone().ok_or("rule 'unimportant=<regex>' needs a value")?;
                // keep the original casing of the regex
                let original = rule.split_once('=').map(|(_, v)| v).unwrap_or(&v);
                rules.text.unimportant_regexes.push(original.to_string());
            }
            "timestamp" | "timestamp-size" => rules.criteria = Some(CompareCriteria::TimestampSize),
            "binary" | "content" => rules.criteria = Some(CompareCriteria::Binary),
            "crc32" | "crc" => rules.criteria = Some(CompareCriteria::Crc32),
            "sha256" | "sha" => rules.criteria = Some(CompareCriteria::Sha256),
            "rules" | "rules-based" => rules.criteria = Some(CompareCriteria::RulesBased),
            "tolerance" => {
                let v = value.clone().ok_or("rule 'tolerance=<number>' needs a value")?;
                rules.tolerance = Some(
                    v.parse::<f64>()
                        .map_err(|_| format!("invalid tolerance '{v}'"))?,
                );
            }
            "ignore-alpha" => rules.ignore_alpha = true,
            "key" | "keys" => {
                let v = value.clone().ok_or("rule 'key=<col>[+<col>]' needs a value")?;
                for part in v.split('+') {
                    let col = part
                        .trim()
                        .parse::<usize>()
                        .map_err(|_| format!("invalid key column '{part}'"))?;
                    rules.key_columns.push(col);
                }
            }
            "" => {}
            other => return Err(format!("unknown rule '{other}'")),
        }
    }
    Ok(rules)
}

fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn is_plain_negative_number(s: &str) -> bool {
    let Some(rest) = s.strip_prefix('-') else {
        return false;
    };
    !rest.is_empty()
        && rest.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && rest.bytes().filter(|&b| b == b'.').count() <= 1
        && rest.bytes().any(|b| b.is_ascii_digit())
}

fn csv_cell(s: &str) -> String {
    let trimmed = s.trim_start_matches(' ');
    let needs_formula_guard = !is_plain_negative_number(trimmed)
        && trimmed
            .chars()
            .next()
            .is_some_and(|c| matches!(c, '=' | '+' | '-' | '@' | '\t' | '\r' | '\n'));
    let guarded: std::borrow::Cow<'_, str> = if needs_formula_guard {
        std::borrow::Cow::Owned(format!("'{s}"))
    } else {
        std::borrow::Cow::Borrowed(s)
    };
    if guarded.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", guarded.replace('"', "\"\""))
    } else {
        guarded.into_owned()
    }
}

fn csv_row(cells: &[String]) -> String {
    let mut line = cells.iter().map(|c| csv_cell(c)).collect::<Vec<_>>().join(",");
    line.push_str("\r\n");
    line
}

fn simple_html(title: &str, summary: &str, head: &[&str], rows: &[Vec<String>]) -> String {
    let mut html = String::new();
    let _ = write!(
        html,
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"UTF-8\"><title>{t}</title><style>\
body{{font-family:-apple-system,'Segoe UI',sans-serif;background:#f7f8fa;color:#1f2329;margin:0;padding:20px}}\
h2{{margin:0 0 6px}}p{{color:#5c6370;margin:0 0 14px}}table{{border-collapse:collapse;width:100%;background:#fff}}\
th,td{{border-bottom:1px solid #e5e7eb;padding:6px 10px;text-align:left;font-size:12.5px;vertical-align:top}}\
th{{background:#f0f2f5}}td.mono{{font-family:ui-monospace,Consolas,monospace}}tr.d td{{background:#fff7e6}}\
</style></head><body><h2>{t}</h2><p>{s}</p><table><thead><tr>",
        t = esc(title),
        s = esc(summary)
    );
    for h in head {
        let _ = write!(html, "<th>{}</th>", esc(h));
    }
    html.push_str("</tr></thead><tbody>");
    for row in rows {
        html.push_str("<tr>");
        for cell in row {
            let _ = write!(html, "<td class=\"mono\">{}</td>", esc(cell));
        }
        html.push_str("</tr>");
    }
    html.push_str("</tbody></table><p style=\"margin-top:14px;font-size:11px\">Generated by ClearDiff CLI</p></body></html>");
    html
}

fn read_text(path: &Path) -> Result<String, String> {
    let doc = read_text_file(path, None).map_err(|e| format!("{}: {e}", clean_display_path(path)))?;
    Ok(doc.content)
}

fn read_text_strict_eol(path: &Path) -> Result<String, String> {
    if document_format_of_path(path).is_some() {
        return read_text(path);
    }
    validate_path(path).map_err(|e| format!("{}: {e}", clean_display_path(path)))?;
    if !path.is_file() {
        return Err(format!("file not found: {}", clean_display_path(path)));
    }
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", clean_display_path(path)))?;
    if meta.len() > MAX_TEXT_FILE_BYTES {
        return Err(format!(
            "{}: exceeds 64 MB text limit",
            clean_display_path(path)
        ));
    }
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", clean_display_path(path)))?;
    let mut raw = Vec::with_capacity((meta.len() as usize).min(4 * 1024 * 1024));
    file.take(MAX_TEXT_FILE_BYTES.saturating_add(1))
        .read_to_end(&mut raw)
        .map_err(|e| format!("{}: {e}", clean_display_path(path)))?;
    if raw.len() as u64 > MAX_TEXT_FILE_BYTES {
        return Err(format!(
            "{}: exceeds 64 MB text limit",
            clean_display_path(path)
        ));
    }
    let (content, _, _, _) = decode_bytes_raw(&raw, None);
    Ok(content)
}

/// Normalizes a CLI path argument against the current working directory (collapsing `.` and `..`
/// components) before passing through `resolve_user_path`.
fn resolve_cli_path(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        return Err("路径不能为空 / Path cannot be empty".into());
    }
    if trimmed == "~" || trimmed.starts_with("~/") || trimmed.starts_with("~\\") {
        return resolve_user_path(trimmed).map_err(|e| e.to_string());
    }
    let p = Path::new(trimmed);
    let joined = if p.is_absolute() {
        p.to_path_buf()
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(p)
    } else {
        p.to_path_buf()
    };
    let mut normalized = PathBuf::new();
    for comp in joined.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    normalized.push(comp.as_os_str());
                }
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    let clean = clean_display_path(&normalized);
    resolve_user_path(&clean).map_err(|e| e.to_string())
}

fn display(path: &Path) -> String {
    clean_display_path(path)
}

fn run_text(left: &Path, right: &Path, rules: &Rules, format: Option<ReportFormat>) -> Result<(bool, String, Option<String>), String> {
    let (l, r) = if rules.text.ignore_line_endings {
        (read_text(left)?, read_text(right)?)
    } else {
        (read_text_strict_eol(left)?, read_text_strict_eol(right)?)
    };
    let diff = diff_texts(&l, &r, &rules.text);
    let s = &diff.stats;
    let identical = s.changed_lines + s.left_only_lines + s.right_only_lines == 0;
    let summary = format!(
        "{} hunk(s): {} changed, {} left-only, {} right-only, {} same line(s)",
        s.total_hunks, s.changed_lines, s.left_only_lines, s.right_only_lines, s.same_lines
    );
    let report = format.map(|f| match f {
        ReportFormat::Html => export_text_diff_html(
            &format!("ClearDiff Text Report: {} ⇄ {}", display(left), display(right)),
            &display(left),
            &display(right),
            &diff,
        ),
        ReportFormat::Patch => export_unified_patch(&display(left), &display(right), &l, &r, 3),
        ReportFormat::Csv => {
            let mut out = csv_row(&[
                "kind".into(),
                "left_line".into(),
                "right_line".into(),
                "left_text".into(),
                "right_text".into(),
            ]);
            for row in diff.rows.iter().filter(|r| r.kind != DiffRowKind::Equal) {
                let kind = match row.kind {
                    DiffRowKind::Equal => "equal",
                    DiffRowKind::Unimportant => "unimportant",
                    DiffRowKind::Changed => "changed",
                    DiffRowKind::LeftOnly => "leftOnly",
                    DiffRowKind::RightOnly => "rightOnly",
                };
                out.push_str(&csv_row(&[
                    kind.into(),
                    row.left_line_no.map(|n| n.to_string()).unwrap_or_default(),
                    row.right_line_no.map(|n| n.to_string()).unwrap_or_default(),
                    row.left_text.clone().unwrap_or_default(),
                    row.right_text.clone().unwrap_or_default(),
                ]));
            }
            out
        }
    });
    Ok((identical, summary, report))
}

fn run_folder(
    left: &Path,
    right: &Path,
    rules: &Rules,
    include: &[String],
    exclude: &[String],
    format: Option<ReportFormat>,
) -> Result<(bool, String, Option<String>), String> {
    let mut opts = FolderCompareOptions {
        text_rules: rules.text.clone(),
        ..Default::default()
    };
    if let Some(c) = rules.criteria {
        opts.criteria = c;
    }
    if !include.is_empty() {
        opts.include_masks = include.to_vec();
    }
    if !exclude.is_empty() {
        opts.exclude_masks.extend(exclude.iter().cloned());
    }
    let result = compare_folders(left, right, &opts).map_err(|e| e.to_string())?;
    let st = &result.stats;
    let errors = result
        .entries
        .iter()
        .filter(|e| e.status == FolderDiffStatus::Error)
        .count();
    let differing = st.diff_files
        + st.left_newer_files
        + st.right_newer_files
        + st.left_orphan_files
        + st.right_orphan_files
        + st.renamed_files;
    let identical = differing == 0 && errors == 0;
    let summary = format!(
        "{} item(s): {} same, {} different, {} left-newer, {} right-newer, {} left-only, {} right-only, {} error(s)",
        st.total_items,
        st.same_files,
        st.diff_files,
        st.left_newer_files,
        st.right_newer_files,
        st.left_orphan_files,
        st.right_orphan_files,
        errors
    );
    let report = match format {
        None => None,
        Some(ReportFormat::Html) => Some(export_folder_diff_html(
            &format!("ClearDiff Folder Report: {} ⇄ {}", display(left), display(right)),
            &result,
        )),
        Some(ReportFormat::Csv) => Some(export_folder_diff_csv(&result)),
        Some(ReportFormat::Patch) => {
            let mut out = String::new();
            let load_patch_side =
                |meta: &Option<cleardiff_fs::SideFileMeta>| -> Option<String> {
                    let Some(m) = meta.as_ref() else {
                        return Some(String::new());
                    };
                    if m.is_archive_entry {
                        return None;
                    }
                    let path = Path::new(&m.full_path);
                    if document_format_of_path(path).is_some() {
                        return None;
                    }
                    let doc = read_text_file(path, None).ok()?;
                    if doc.is_binary || !doc.source_format.is_empty() {
                        return None;
                    }
                    Some(doc.content)
                };
            for e in result.entries.iter().filter(|e| !e.is_dir) {
                if matches!(e.status, FolderDiffStatus::Same | FolderDiffStatus::Error) {
                    continue;
                }
                let (Some(l), Some(r)) = (load_patch_side(&e.left), load_patch_side(&e.right))
                else {
                    let _ = writeln!(out, "Binary files a/{0} and b/{0} differ", e.rel_path);
                    continue;
                };
                let l_label = if e.left.is_some() {
                    format!("a/{}", e.rel_path)
                } else {
                    "/dev/null".to_string()
                };
                let r_label = if e.right.is_some() {
                    format!("b/{}", e.rel_path)
                } else {
                    "/dev/null".to_string()
                };
                let patch = export_unified_patch(&l_label, &r_label, &l, &r, 3);
                if !patch.trim().is_empty() {
                    let _ = writeln!(out, "diff --cleardiff a/{0} b/{0}", e.rel_path);
                    out.push_str(&patch);
                    if !out.ends_with('\n') {
                        out.push('\n');
                    }
                }
            }
            Some(out)
        }
    };
    Ok((identical, summary, report))
}

fn is_binary_spreadsheet(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .is_some_and(|e| matches!(e.as_str(), "xlsx" | "xls" | "xlsm" | "xlsb" | "ods"))
}

fn run_table(left: &Path, right: &Path, rules: &Rules, format: Option<ReportFormat>) -> Result<(bool, String, Option<String>), String> {
    let opts = TableCompareOptions {
        ignore_case: rules.text.ignore_case,
        ignore_whitespace: rules.text.whitespace != WhitespaceRule::Exact,
        numeric_tolerance: rules.tolerance,
        key_columns: rules.key_columns.clone(),
        ..Default::default()
    };
    let result = compare_table_files(left, right, &opts).map_err(|e| e.to_string())?;
    let st = &result.stats;
    let identical = st.diff_rows + st.left_only_rows + st.right_only_rows == 0;
    let summary = format!(
        "{} row(s): {} same, {} different ({} cell(s)), {} left-only, {} right-only",
        st.total_rows, st.same_rows, st.diff_rows, st.diff_cells, st.left_only_rows, st.right_only_rows
    );
    let report = match format {
        None => None,
        Some(ReportFormat::Csv) => Some(export_table_diff_csv(&result, true)),
        Some(ReportFormat::Html) => Some(export_table_diff_html(
            &result,
            &display(left),
            &display(right),
            true,
        )),
        Some(ReportFormat::Patch) => {
            if is_binary_spreadsheet(left) || is_binary_spreadsheet(right) {
                return Err(
                    "table compare cannot produce a .patch report for binary spreadsheets (.xlsx/.xls/.xlsb/.ods); use .html or .csv".into(),
                );
            }
            let l = read_text(left)?;
            let r = read_text(right)?;
            Some(export_unified_patch(&display(left), &display(right), &l, &r, 3))
        }
    };
    Ok((identical, summary, report))
}

fn run_hex(left: &Path, right: &Path, format: Option<ReportFormat>) -> Result<(bool, String, Option<String>), String> {
    let s = scan_hex_diff(left, right).map_err(|e| e.to_string())?;
    let identical = s.diff_bytes == 0 && s.left_size == s.right_size;
    let summary = format!(
        "{} differing byte(s) in {} range(s){}; sizes {} / {}",
        s.diff_bytes,
        s.diff_ranges.len(),
        if s.truncated_ranges { " (truncated)" } else { "" },
        s.left_size,
        s.right_size
    );
    let rows: Vec<Vec<String>> = s
        .diff_ranges
        .iter()
        .map(|r| {
            vec![
                format!("0x{:08X}", r.start_offset),
                r.start_offset.to_string(),
                r.length.to_string(),
            ]
        })
        .collect();
    let report = match format {
        None => None,
        Some(ReportFormat::Csv) => {
            let mut out = csv_row(&["offset_hex".into(), "offset".into(), "length".into()]);
            for r in &rows {
                out.push_str(&csv_row(r));
            }
            Some(out)
        }
        Some(ReportFormat::Html) => Some(simple_html(
            &format!("ClearDiff Hex Report: {} ⇄ {}", display(left), display(right)),
            &summary,
            &["Offset (hex)", "Offset", "Length"],
            &rows,
        )),
        Some(ReportFormat::Patch) => {
            let mut out = format!("--- {}\n+++ {}\n", display(left), display(right));
            if identical {
                return Ok((identical, summary, Some(String::new())));
            }
            let _ = writeln!(out, "Binary files differ: {summary}");
            for r in &rows {
                let _ = writeln!(out, "@ {} +{}", r[0], r[2]);
            }
            Some(out)
        }
    };
    Ok((identical, summary, report))
}

fn run_picture(left: &Path, right: &Path, rules: &Rules, format: Option<ReportFormat>) -> Result<(bool, String, Option<String>), String> {
    let tol = rules.tolerance.unwrap_or(0.0).clamp(0.0, 255.0) as u8;
    let res = compare_images(left, right, tol, rules.ignore_alpha).map_err(|e| e.to_string())?;
    let st = &res.stats;
    let identical = st.identical;
    let summary = format!(
        "{}x{} vs {}x{}: {} of {} pixel(s) differ ({:.3}%), max channel delta {}",
        res.left.width,
        res.left.height,
        res.right.width,
        res.right.height,
        st.mismatched_pixels,
        st.total_pixels,
        st.mismatch_percent,
        st.max_channel_delta
    );
    let report = match format {
        None => None,
        Some(ReportFormat::Csv) => {
            let mut out = csv_row(&[
                "left".into(),
                "right".into(),
                "left_size".into(),
                "right_size".into(),
                "mismatched_pixels".into(),
                "total_pixels".into(),
                "mismatch_percent".into(),
                "identical".into(),
            ]);
            out.push_str(&csv_row(&[
                display(left),
                display(right),
                format!("{}x{}", res.left.width, res.left.height),
                format!("{}x{}", res.right.width, res.right.height),
                st.mismatched_pixels.to_string(),
                st.total_pixels.to_string(),
                format!("{:.4}", st.mismatch_percent),
                st.identical.to_string(),
            ]));
            Some(out)
        }
        Some(ReportFormat::Html) => {
            let mut html = simple_html(
                &format!("ClearDiff Picture Report: {} ⇄ {}", display(left), display(right)),
                &summary,
                &["Left", "Right"],
                &[vec![res.left.sha256.clone(), res.right.sha256.clone()]],
            );
            let imgs = format!(
                "<div style=\"display:flex;gap:12px;margin-top:14px\"><img alt=\"left\" style=\"max-width:32%\" src=\"{}\"><img alt=\"right\" style=\"max-width:32%\" src=\"{}\"><img alt=\"diff\" style=\"max-width:32%\" src=\"{}\"></div></body>",
                esc(&res.left.data_url),
                esc(&res.right.data_url),
                esc(&res.diff_data_url)
            );
            html = html.replacen("</body>", &imgs, 1);
            Some(html)
        }
        Some(ReportFormat::Patch) => {
            return Err("picture compare cannot produce a .patch report (use .html or .csv)".into())
        }
    };
    Ok((identical, summary, report))
}

fn run_git(
    repo: &Path,
    refs: &str,
    right_ref_arg: Option<&str>,
    format: Option<ReportFormat>,
) -> Result<(bool, String, Option<String>), String> {
    let (left_ref, right_ref, three_dot) = if let Some(rr) = right_ref_arg {
        (refs.trim().to_string(), rr.trim().to_string(), false)
    } else if let Some((l, r)) = refs.split_once("...") {
        (
            if l.trim().is_empty() { "HEAD" } else { l.trim() }.to_string(),
            if r.trim().is_empty() { REF_WORKING_TREE } else { r.trim() }.to_string(),
            true,
        )
    } else if let Some((l, r)) = refs.split_once("..") {
        (
            if l.trim().is_empty() { "HEAD" } else { l.trim() }.to_string(),
            if r.trim().is_empty() { REF_WORKING_TREE } else { r.trim() }.to_string(),
            false,
        )
    } else {
        (refs.trim().to_string(), REF_WORKING_TREE.to_string(), false)
    };
    let result = if three_dot {
        compare_git_refs_merge_base(repo, &left_ref, &right_ref).map_err(|e| e.to_string())?
    } else {
        compare_git_refs(repo, &left_ref, &right_ref).map_err(|e| e.to_string())?
    };
    let st = &result.stats;
    let identical = result.files.is_empty();
    let sep = if three_dot { "..." } else { ".." };
    let summary = format!(
        "{left_ref}{sep}{right_ref}: {} file(s) changed (+{} / -{}), {} added, {} modified, {} deleted, {} renamed",
        st.total_files, st.total_additions, st.total_deletions, st.added, st.modified, st.deleted, st.renamed
    );
    let report = match format {
        None => None,
        Some(ReportFormat::Html) => Some(export_git_diff_html(repo, &result)),
        Some(ReportFormat::Patch) => Some(
            export_git_diff_patch(repo, &result.left_ref, &result.right_ref)
                .map_err(|e| e.to_string())?,
        ),
        Some(ReportFormat::Csv) => {
            let mut out = csv_row(&[
                "status".into(),
                "path".into(),
                "old_path".into(),
                "additions".into(),
                "deletions".into(),
                "binary".into(),
            ]);
            for f in &result.files {
                let status = serde_json::to_value(f.status)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_string))
                    .unwrap_or_default();
                out.push_str(&csv_row(&[
                    status,
                    f.path.clone(),
                    f.old_path.clone().unwrap_or_default(),
                    f.additions.to_string(),
                    f.deletions.to_string(),
                    f.is_binary.to_string(),
                ]));
            }
            Some(out)
        }
    };
    Ok((identical, summary, report))
}

/// Runs one headless comparison and writes the report (if requested).
pub fn run_compare(opts: &CliOptions) -> Result<HeadlessOutcome, String> {
    if opts.positional.len() < 2 {
        return Err("expected <left> <right> paths".into());
    }
    let left_raw = &opts.positional[0];
    let right_raw = &opts.positional[1];
    let rules = parse_rules(&opts.rules)?;

    let format = match (&opts.format, &opts.report) {
        (Some(f), _) => Some(ReportFormat::from_path(&format!("x.{f}"))?),
        (None, Some(path)) => Some(ReportFormat::from_path(path)?),
        (None, None) => None,
    };

    let left: PathBuf = resolve_cli_path(left_raw)?;
    let kind = match &opts.kind {
        Some(k) => CliKind::parse(k)?,
        None => {
            let r = resolve_cli_path(right_raw)?;
            CliKind::from_session(detect_session_kind(&left, &r, None))
        }
    };

    if !left.exists() {
        return Err(format!("left path not found: {left_raw}"));
    }
    let (identical, summary, report) = if kind == CliKind::Git {
        let extra_ref = opts.positional.get(2).map(String::as_str);
        run_git(&left, right_raw, extra_ref, format)?
    } else {
        let right: PathBuf = resolve_cli_path(right_raw)?;
        if !right.exists() {
            return Err(format!("right path not found: {right_raw}"));
        }
        match kind {
            CliKind::Text => run_text(&left, &right, &rules, format)?,
            CliKind::Folder => {
                run_folder(&left, &right, &rules, &opts.include, &opts.exclude, format)?
            }
            CliKind::Table => run_table(&left, &right, &rules, format)?,
            CliKind::Hex => run_hex(&left, &right, format)?,
            CliKind::Picture => run_picture(&left, &right, &rules, format)?,
            CliKind::Git => unreachable!(),
        }
    };

    let mut written = None;
    if let (Some(path), Some(content)) = (&opts.report, report) {
        if path == "-" {
            let mut out = std::io::stdout().lock();
            let _ = out.write_all(content.as_bytes());
            let _ = out.flush();
            written = Some("-".to_string());
        } else {
            let p = resolve_cli_path(path)?;
            atomic_write_bytes(&p, content.as_bytes()).map_err(|e| format!("{path}: {e}"))?;
            written = Some(clean_display_path(&p));
        }
    }

    Ok(HeadlessOutcome {
        identical,
        summary: format!("[{}] {summary}", kind.label()),
        report: written,
    })
}

pub const HELP_TEXT: &str = "ClearDiff command line

GUI:
  ClearDiff <left> <right> [base] [output]     open a compare (or 3-way merge) window

Headless (no window, for CI):
  ClearDiff --report <out.html|out.patch|out.csv|-> [options] <left> <right>
  ClearDiff --exit-code [--quiet] [options] <left> <right>

Options:
  --kind <text|folder|table|hex|picture|git>   force the compare type (default: auto-detect)
  --rules <r1,r2,...>     ignore-case, ignore-ws, ignore-ws-change, ignore-leading-ws,
                          ignore-trailing-ws, ignore-blank-lines, ignore-comments,
                          ignore-numbers, strict-eol, patience, unimportant=<regex>,
                          folder criteria: timestamp|binary|crc32|sha256|rules,
                          table: key=<col>[+<col>], tolerance=<n>; picture: tolerance=<0-255>, ignore-alpha
  --include <globs>       folder compare include masks (comma separated)
  --exclude <globs>       folder compare extra exclude masks (comma separated)
  --format <html|patch|csv>  override the report format inferred from the extension
  --quiet, -q             print nothing (except a report written to '-')
  --exit-code             exit 0 = identical, 1 = different, 2 = error
  --version, -V           print the version
  --help, -h              show this help

Git: ClearDiff --kind git --report out.patch <repo> <leftRef>..<rightRef>
     (omit '..<rightRef>' to compare against the working tree)
";

#[cfg(windows)]
fn attach_parent_console() {
    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(process_id: u32) -> i32;
    }
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    // SAFETY: AttachConsole has no memory-safety preconditions; failure is harmless.
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

#[cfg(not(windows))]
fn attach_parent_console() {}

/// Entry point used by `run()`: returns `Some(exit_code)` when the process
/// should exit without starting the GUI.
pub fn try_run_headless() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !wants_headless(&args) {
        return None;
    }
    attach_parent_console();
    let opts = match parse_args(&args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("ClearDiff: {e}\n\n{HELP_TEXT}");
            return Some(EXIT_ERROR);
        }
    };
    if opts.help {
        println!("{HELP_TEXT}");
        return Some(0);
    }
    if opts.version {
        println!("ClearDiff {}", env!("CARGO_PKG_VERSION"));
        return Some(0);
    }
    match run_compare(&opts) {
        Ok(outcome) => {
            let to_stdout = outcome.report.as_deref() == Some("-");
            if !opts.quiet {
                let verdict = if outcome.identical { "identical" } else { "different" };
                let line = match &outcome.report {
                    Some(r) if r != "-" => format!("ClearDiff: {verdict} {} -> {r}", outcome.summary),
                    _ => format!("ClearDiff: {verdict} {}", outcome.summary),
                };
                if to_stdout {
                    eprintln!("{line}");
                } else {
                    println!("{line}");
                }
            }
            if opts.exit_code {
                Some(if outcome.identical { EXIT_IDENTICAL } else { EXIT_DIFFERENT })
            } else {
                Some(0)
            }
        }
        Err(e) => {
            if !opts.quiet {
                eprintln!("ClearDiff error: {e}");
            }
            Some(EXIT_ERROR)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn detects_headless_flags() {
        assert!(wants_headless(&s(&["--report", "a.html", "l", "r"])));
        assert!(wants_headless(&s(&["--report=a.html", "l", "r"])));
        assert!(wants_headless(&s(&["--exit-code", "l", "r"])));
        assert!(!wants_headless(&s(&["l", "r"])));
        assert!(!wants_headless(&s(&["l", "r", "b", "o"])));
    }

    #[test]
    fn parses_options() {
        let o = parse_args(&s(&[
            "--report", "out.csv", "--kind=folder", "--rules", "ignore-case,crc32", "-q",
            "--exit-code", "L", "R",
        ]))
        .unwrap();
        assert_eq!(o.report.as_deref(), Some("out.csv"));
        assert_eq!(o.kind.as_deref(), Some("folder"));
        assert_eq!(o.rules, vec!["ignore-case", "crc32"]);
        assert!(o.quiet && o.exit_code);
        assert_eq!(o.positional, vec!["L", "R"]);
        assert!(parse_args(&s(&["--bogus"])).is_err());
        assert!(parse_args(&s(&["--report"])).is_err());
    }

    #[test]
    fn parses_rules() {
        let r = parse_rules(&s(&["ignore-ws", "ignore-case", "sha256", "tolerance=0.5", "key=0+2"])).unwrap();
        assert_eq!(r.text.whitespace, WhitespaceRule::IgnoreAll);
        assert!(r.text.ignore_case);
        assert_eq!(r.criteria, Some(CompareCriteria::Sha256));
        assert_eq!(r.tolerance, Some(0.5));
        assert_eq!(r.key_columns, vec![0, 2]);
        assert!(parse_rules(&s(&["nope"])).is_err());
    }

    #[test]
    fn report_format_from_extension() {
        assert_eq!(ReportFormat::from_path("a.HTML").unwrap(), ReportFormat::Html);
        assert_eq!(ReportFormat::from_path("a.diff").unwrap(), ReportFormat::Patch);
        assert_eq!(ReportFormat::from_path("a.csv").unwrap(), ReportFormat::Csv);
        assert!(ReportFormat::from_path("a.pdf").is_err());
    }

    #[test]
    fn text_compare_end_to_end() {
        let dir = std::env::temp_dir().join(format!("cleardiff_cli_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let l = dir.join("l.txt");
        let r = dir.join("r.txt");
        let same = dir.join("same.txt");
        std::fs::write(&l, "alpha\nbeta\n").unwrap();
        std::fs::write(&r, "alpha\nBETA\n").unwrap();
        std::fs::write(&same, "alpha\nbeta\n").unwrap();
        let out = dir.join("out.patch");
        let opts = CliOptions {
            report: Some(out.to_string_lossy().into_owned()),
            positional: vec![l.to_string_lossy().into_owned(), r.to_string_lossy().into_owned()],
            ..Default::default()
        };
        let res = run_compare(&opts).unwrap();
        assert!(!res.identical);
        let patch = std::fs::read_to_string(&out).unwrap();
        assert!(patch.contains("-beta") && patch.contains("+BETA"));

        let ci = CliOptions {
            rules: vec!["ignore-case".into()],
            positional: opts.positional.clone(),
            ..Default::default()
        };
        assert!(run_compare(&ci).unwrap().identical);

        let eq = CliOptions {
            positional: vec![l.to_string_lossy().into_owned(), same.to_string_lossy().into_owned()],
            ..Default::default()
        };
        assert!(run_compare(&eq).unwrap().identical);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn double_dash_stops_flag_parsing_and_csv_neutralizes_formulas() {
        assert!(!wants_headless(&s(&["--", "--report=evil.html", "a.txt"])));
        let parsed = parse_args(&s(&["--", "--report=literal.txt", "-q"])).unwrap();
        assert_eq!(parsed.report, None);
        assert!(!parsed.quiet);
        assert_eq!(parsed.positional, vec!["--report=literal.txt", "-q"]);

        assert_eq!(csv_cell("=CMD|' /C calc'!A0"), "'=CMD|' /C calc'!A0");
        assert_eq!(csv_cell("+1+1"), "'+1+1");
        assert_eq!(csv_cell("-42.5"), "-42.5");
    }

    #[test]
    fn strict_eol_detects_crlf_vs_lf_and_rejects_binary_sheet_patch() {
        let dir = std::env::temp_dir().join(format!(
            "cleardiff_cli_eol_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let lf = dir.join("lf.txt");
        let crlf = dir.join("crlf.txt");
        std::fs::write(&lf, b"alpha\nbeta\n").unwrap();
        std::fs::write(&crlf, b"alpha\r\nbeta\r\n").unwrap();

        let default_opts = CliOptions {
            positional: vec![
                lf.to_string_lossy().into_owned(),
                crlf.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        };
        assert!(run_compare(&default_opts).unwrap().identical);

        let strict_opts = CliOptions {
            rules: vec!["strict-eol".into()],
            positional: default_opts.positional.clone(),
            ..Default::default()
        };
        assert!(!run_compare(&strict_opts).unwrap().identical);
        assert!(is_binary_spreadsheet(Path::new("sheet.xlsx")));
        assert!(is_binary_spreadsheet(Path::new("sheet.XLSB")));
        assert!(!is_binary_spreadsheet(Path::new("sheet.csv")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn folder_patch_export_treats_documents_as_binary_and_diffs_text() {
        let dir = std::env::temp_dir().join(format!(
            "cleardiff_cli_folder_patch_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let left = dir.join("left");
        let right = dir.join("right");
        std::fs::create_dir_all(&left).unwrap();
        std::fs::create_dir_all(&right).unwrap();
        std::fs::write(left.join("note.txt"), "old\n").unwrap();
        std::fs::write(right.join("note.txt"), "new\n").unwrap();
        std::fs::write(left.join("memo.rtf"), "{\\rtf1 Hello}").unwrap();
        std::fs::write(right.join("memo.rtf"), "{\\rtf1 World}").unwrap();

        let out = dir.join("folder.patch");
        let opts = CliOptions {
            report: Some(out.to_string_lossy().into_owned()),
            positional: vec![
                left.to_string_lossy().into_owned(),
                right.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        };
        let res = run_compare(&opts).unwrap();
        assert!(!res.identical);
        let patch = std::fs::read_to_string(&out).unwrap();
        assert!(patch.contains("Binary files a/memo.rtf and b/memo.rtf differ"), "{patch}");
        assert!(!patch.contains("+++ b/memo.rtf"), "{patch}");
        assert!(patch.contains("-old") && patch.contains("+new"), "{patch}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
