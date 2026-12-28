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
    apply_document_extraction_with_options, atomic_write_bytes, clean_display_path,
    decode_bytes_raw, detect_language_from_path, detect_session_kind, document_format_of_path,
    install_license, load_enterprise_policy, load_license_status, read_text_file,
    read_text_file_with_options, resolve_user_path, run_local_ocr_on_image, run_local_ocr_on_pdf,
    validate_path, DocumentExtractOptions, LineEnding, OcrOptions, SessionKind, SessionStoreData,
    TextFileDocument, TextReadOptions,
};
use cleardiff_diff::{
    apply_patch_text, compare_semantic, diff_texts, export_text_diff_html, export_unified_patch,
    merge_three_way, DiffAlgorithmKind, DiffRowKind, MergeHunkKind, PatchApplyOptions,
    SemanticChangeKind, TextDiffOptions, WhitespaceRule,
};
use cleardiff_fs::{
    compare_folders, compare_folders_three_way, execute_folder_merge_with_options,
    execute_folder_sync_with_options, export_folder_diff_csv, export_folder_diff_html,
    list_portable_devices, plan_folder_sync, save_folder_snapshot, CompareCriteria,
    FolderCompareOptions, FolderDiffStatus, FolderMergeAction, SyncPreset,
};
use cleardiff_git::{
    compare_git_refs, compare_git_refs_merge_base, export_git_diff_html, export_git_diff_patch,
    REF_WORKING_TREE,
};
use cleardiff_hex::scan_hex_diff;
use cleardiff_media::{compare_file_info, compare_images, is_version_or_audio_path};
use cleardiff_table::{
    compare_table_files, export_table_diff_csv, export_table_diff_html, TableCompareOptions,
};

pub const EXIT_IDENTICAL: i32 = 0;
pub const EXIT_DIFFERENT: i32 = 1;
pub const EXIT_ERROR: i32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CliKind {
    Text,
    Document,
    Semantic,
    Folder,
    Table,
    Hex,
    Picture,
    Git,
    Info,
}

impl CliKind {
    fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "text" | "txt" => Ok(Self::Text),
            "document" | "doc" | "office" | "pdf" => Ok(Self::Document),
            "semantic" | "ast" => Ok(Self::Semantic),
            "folder" | "dir" | "directory" => Ok(Self::Folder),
            "table" | "csv" | "excel" => Ok(Self::Table),
            "hex" | "binary" | "bin" => Ok(Self::Hex),
            "picture" | "image" | "img" => Ok(Self::Picture),
            "git" => Ok(Self::Git),
            "version" | "audio" | "mp3" | "info" | "metadata" => Ok(Self::Info),
            other => Err(format!(
                "unknown --kind '{other}' (expected text|document|semantic|folder|table|hex|picture|git|version|audio)"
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
            Self::Document => "document",
            Self::Semantic => "semantic",
            Self::Folder => "folder",
            Self::Table => "table",
            Self::Hex => "hex",
            Self::Picture => "picture",
            Self::Git => "git",
            Self::Info => "info",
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
    pub pdf_password: Option<String>,
    /// Headless folder sync preset (`update-lr|update-rl|mirror-lr|mirror-rl|two-way`).
    pub sync_preset: Option<String>,
    /// Headless 3-way merge (`<left> <base> <right>` -> `--output <path>`).
    pub merge: bool,
    /// Conflict resolution strategy for headless `--merge` (`markers|ours|theirs|fail`).
    pub conflict_policy: Option<String>,
    /// Headless patch apply (`--apply-patch` `<patchFile>` `<targetFile>`).
    pub apply_patch: bool,
    pub output: Option<String>,
    pub fuzz: Option<usize>,
    pub reverse: bool,
    pub dry_run: bool,
    pub permanent_delete: bool,
    /// Batch script path (`--script <file>` or `@<file>`).
    pub script: Option<String>,
    /// Saved session name from `sessions.json` (`--session <name>`).
    pub session: Option<String>,
    /// Create a portable `.cdsnap` folder snapshot (`--snapshot <dir> --output <out.cdsnap>`).
    pub snapshot: Option<String>,
    /// Run structural semantic code diff (`--semantic`).
    pub semantic: bool,
    /// Enable rich Office document extraction (styles, merged cells, media manifest) (`--rich-doc`).
    pub rich_doc: bool,
    /// Enable local offline OCR fallback for scanned PDFs / images (`--ocr`).
    pub ocr: bool,
    /// List attached MTP / PTP / removable portable devices as JSON (`--list-mtp`).
    pub list_mtp: bool,
    pub license_status: bool,
    pub activate_license: Option<String>,
    pub quiet: bool,
    pub exit_code: bool,
    pub help: bool,
    pub version: bool,
    pub positional: Vec<String>,
}

const HEADLESS_FLAGS: &[&str] = &[
    "--report",
    "-o",
    "--sync",
    "--merge",
    "--apply-patch",
    "--script",
    "--session",
    "--snapshot",
    "--semantic",
    "--rich-doc",
    "--ocr",
    "--list-mtp",
    "--license-status",
    "--activate-license",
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
        if a.starts_with('@') && a.len() > 1 {
            return true;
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
            "--pdf-password" => opts.pdf_password = Some(take_value("--pdf-password")?),
            "--sync" => opts.sync_preset = Some(take_value("--sync")?),
            "--merge" => opts.merge = true,
            "--conflict-policy" => opts.conflict_policy = Some(take_value("--conflict-policy")?),
            "--apply-patch" => opts.apply_patch = true,
            "--output" => opts.output = Some(take_value("--output")?),
            "--fuzz" => {
                let raw_fuzz = take_value("--fuzz")?;
                opts.fuzz = Some(
                    raw_fuzz
                        .parse::<usize>()
                        .map_err(|_| format!("invalid --fuzz '{raw_fuzz}'"))?,
                );
            }
            "--reverse" => opts.reverse = true,
            "--dry-run" => opts.dry_run = true,
            "--permanent-delete" => opts.permanent_delete = true,
            "--script" => opts.script = Some(take_value("--script")?),
            "--session" => opts.session = Some(take_value("--session")?),
            "--snapshot" => opts.snapshot = Some(take_value("--snapshot")?),
            "--semantic" => opts.semantic = true,
            "--rich-doc" => opts.rich_doc = true,
            "--ocr" => opts.ocr = true,
            "--list-mtp" => opts.list_mtp = true,
            "--license-status" => opts.license_status = true,
            "--activate-license" => opts.activate_license = Some(take_value("--activate-license")?),
            "--quiet" | "-q" => opts.quiet = true,
            "--exit-code" => opts.exit_code = true,
            "--help" | "-h" | "/?" => opts.help = true,
            "--version" | "-V" => opts.version = true,
            _ if key.starts_with('@') && key.len() > 1 && opts.script.is_none() => {
                opts.script = Some(key[1..].to_string());
            }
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
                let v = value
                    .clone()
                    .ok_or("rule 'unimportant=<regex>' needs a value")?;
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
                let v = value
                    .clone()
                    .ok_or("rule 'tolerance=<number>' needs a value")?;
                rules.tolerance = Some(
                    v.parse::<f64>()
                        .map_err(|_| format!("invalid tolerance '{v}'"))?,
                );
            }
            "ignore-alpha" => rules.ignore_alpha = true,
            "key" | "keys" => {
                let v = value
                    .clone()
                    .ok_or("rule 'key=<col>[+<col>]' needs a value")?;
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
    let mut line = cells
        .iter()
        .map(|c| csv_cell(c))
        .collect::<Vec<_>>()
        .join(",");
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
    read_text_with_password(path, None)
}

fn read_text_with_password(path: &Path, pdf_password: Option<&str>) -> Result<String, String> {
    read_text_with_doc_options(path, pdf_password, false, false)
}

fn is_ocr_image_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .is_some_and(|e| {
            matches!(
                e.as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "tif" | "tiff"
            )
        })
}

fn read_text_with_doc_options(
    path: &Path,
    pdf_password: Option<&str>,
    rich_doc: bool,
    enable_ocr: bool,
) -> Result<String, String> {
    if enable_ocr && is_ocr_image_path(path) {
        let ocr_opts = OcrOptions::default();
        let res = run_local_ocr_on_image(path, &ocr_opts)
            .map_err(|e| format!("{}: {e}", clean_display_path(path)))?;
        return Ok(res.text);
    }
    if (rich_doc || enable_ocr) && document_format_of_path(path).is_some() {
        validate_path(path).map_err(|e| format!("{}: {e}", clean_display_path(path)))?;
        if !path.is_file() {
            return Err(format!("file not found: {}", clean_display_path(path)));
        }
        let meta =
            std::fs::metadata(path).map_err(|e| format!("{}: {e}", clean_display_path(path)))?;
        if meta.len() > MAX_TEXT_FILE_BYTES {
            return Err(format!(
                "{}: exceeds 64 MB text limit",
                clean_display_path(path)
            ));
        }
        let file =
            std::fs::File::open(path).map_err(|e| format!("{}: {e}", clean_display_path(path)))?;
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
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        let mut doc = TextFileDocument {
            language: "plaintext".to_string(),
            path: clean_display_path(path),
            file_name,
            content: String::new(),
            encoding: "UTF-8".to_string(),
            has_bom: false,
            line_ending: LineEnding::Lf.as_str().to_string(),
            byte_size: raw.len() as u64,
            line_count: 0,
            is_binary: false,
            read_only: true,
            modified_ms: None,
            source_format: String::new(),
            extraction_note: String::new(),
        };
        let doc_opts = DocumentExtractOptions {
            pdf_password: pdf_password.map(str::to_string),
            include_formatting: rich_doc,
            include_media_manifest: rich_doc,
            enable_ocr_fallback: enable_ocr,
            ..Default::default()
        };
        apply_document_extraction_with_options(&mut doc, &raw, &doc_opts)
            .map_err(|e| format!("{}: {e}", clean_display_path(path)))?;
        return Ok(doc.content);
    }
    let opts = TextReadOptions {
        encoding_override: None,
        max_bytes: None,
        pdf_password: pdf_password.map(str::to_string),
    };
    let doc = read_text_file_with_options(path, &opts)
        .map_err(|e| format!("{}: {e}", clean_display_path(path)))?;
    Ok(doc.content)
}

fn read_text_strict_eol(path: &Path, pdf_password: Option<&str>) -> Result<String, String> {
    if document_format_of_path(path).is_some() {
        return read_text_with_password(path, pdf_password);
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
    let file =
        std::fs::File::open(path).map_err(|e| format!("{}: {e}", clean_display_path(path)))?;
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

#[allow(clippy::too_many_arguments)]
fn run_text_or_document(
    left: &Path,
    right: &Path,
    rules: &Rules,
    format: Option<ReportFormat>,
    pdf_password: Option<&str>,
    is_document: bool,
    rich_doc: bool,
    enable_ocr: bool,
) -> Result<(bool, String, Option<String>), String> {
    if is_document
        && document_format_of_path(left).is_none()
        && document_format_of_path(right).is_none()
        && !(enable_ocr && (is_ocr_image_path(left) || is_ocr_image_path(right)))
    {
        return Err(
            "--kind document requires at least one office/PDF document (.docx/.doc/.odt/.rtf/.pptx/.ppt/.odp/.pdf)"
                .into(),
        );
    }
    let (l, r) = if is_document || rich_doc || enable_ocr || rules.text.ignore_line_endings {
        (
            read_text_with_doc_options(left, pdf_password, rich_doc, enable_ocr)?,
            read_text_with_doc_options(right, pdf_password, rich_doc, enable_ocr)?,
        )
    } else {
        (
            read_text_strict_eol(left, pdf_password)?,
            read_text_strict_eol(right, pdf_password)?,
        )
    };
    let diff = diff_texts(&l, &r, &rules.text);
    let s = &diff.stats;
    let identical = s.changed_lines + s.left_only_lines + s.right_only_lines == 0;
    let title_kind = if is_document { "Document" } else { "Text" };
    let summary = format!(
        "{} hunk(s): {} changed, {} left-only, {} right-only, {} same line(s)",
        s.total_hunks, s.changed_lines, s.left_only_lines, s.right_only_lines, s.same_lines
    );
    let report = format.map(|f| match f {
        ReportFormat::Html => export_text_diff_html(
            &format!(
                "ClearDiff {title_kind} Report: {} ⇄ {}",
                display(left),
                display(right)
            ),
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
            &format!(
                "ClearDiff Folder Report: {} ⇄ {}",
                display(left),
                display(right)
            ),
            &result,
        )),
        Some(ReportFormat::Csv) => Some(export_folder_diff_csv(&result)),
        Some(ReportFormat::Patch) => {
            let mut out = String::new();
            let load_patch_side = |meta: &Option<cleardiff_fs::SideFileMeta>| -> Option<String> {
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

fn run_table(
    left: &Path,
    right: &Path,
    rules: &Rules,
    format: Option<ReportFormat>,
) -> Result<(bool, String, Option<String>), String> {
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
        st.total_rows,
        st.same_rows,
        st.diff_rows,
        st.diff_cells,
        st.left_only_rows,
        st.right_only_rows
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
            Some(export_unified_patch(
                &display(left),
                &display(right),
                &l,
                &r,
                3,
            ))
        }
    };
    Ok((identical, summary, report))
}

fn run_hex(
    left: &Path,
    right: &Path,
    format: Option<ReportFormat>,
) -> Result<(bool, String, Option<String>), String> {
    let s = scan_hex_diff(left, right).map_err(|e| e.to_string())?;
    let identical = s.diff_bytes == 0 && s.left_size == s.right_size;
    let summary = format!(
        "{} differing byte(s) in {} range(s){}; sizes {} / {}",
        s.diff_bytes,
        s.diff_ranges.len(),
        if s.truncated_ranges {
            " (truncated)"
        } else {
            ""
        },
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
            &format!(
                "ClearDiff Hex Report: {} ⇄ {}",
                display(left),
                display(right)
            ),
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

fn run_picture(
    left: &Path,
    right: &Path,
    rules: &Rules,
    format: Option<ReportFormat>,
) -> Result<(bool, String, Option<String>), String> {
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
                &format!(
                    "ClearDiff Picture Report: {} ⇄ {}",
                    display(left),
                    display(right)
                ),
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
            if l.trim().is_empty() {
                "HEAD"
            } else {
                l.trim()
            }
            .to_string(),
            if r.trim().is_empty() {
                REF_WORKING_TREE
            } else {
                r.trim()
            }
            .to_string(),
            true,
        )
    } else if let Some((l, r)) = refs.split_once("..") {
        (
            if l.trim().is_empty() {
                "HEAD"
            } else {
                l.trim()
            }
            .to_string(),
            if r.trim().is_empty() {
                REF_WORKING_TREE
            } else {
                r.trim()
            }
            .to_string(),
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

fn parse_sync_preset(raw: &str) -> Result<SyncPreset, String> {
    match raw.trim().to_ascii_lowercase().replace('_', "-").as_str() {
        "update-lr" | "update-left-to-right" | "lr" => Ok(SyncPreset::UpdateLeftToRight),
        "update-rl" | "update-right-to-left" | "rl" => Ok(SyncPreset::UpdateRightToLeft),
        "mirror-lr" | "mirror-left-to-right" => Ok(SyncPreset::MirrorLeftToRight),
        "mirror-rl" | "mirror-right-to-left" => Ok(SyncPreset::MirrorRightToLeft),
        "two-way" | "twoway" | "two-way-update" => Ok(SyncPreset::TwoWayUpdate),
        other => Err(format!(
            "unknown --sync preset '{other}' (expected update-lr|update-rl|mirror-lr|mirror-rl|two-way)"
        )),
    }
}

/// Executes headless folder synchronization (`--sync <preset> [--dry-run] <leftDir> <rightDir>`).
pub fn run_headless_sync(opts: &CliOptions) -> Result<HeadlessOutcome, String> {
    if opts.positional.len() < 2 {
        return Err("--sync expects <leftDir> <rightDir>".into());
    }
    let preset_raw = opts.sync_preset.as_deref().unwrap_or("update-lr");
    let preset = parse_sync_preset(preset_raw)?;
    let rules = parse_rules(&opts.rules)?;
    let left = resolve_cli_path(&opts.positional[0])?;
    let right = resolve_cli_path(&opts.positional[1])?;
    if !left.is_dir() || !right.is_dir() {
        return Err("--sync requires two existing directory paths".into());
    }
    let mut cmp_opts = FolderCompareOptions {
        text_rules: rules.text.clone(),
        ..Default::default()
    };
    if let Some(c) = rules.criteria {
        cmp_opts.criteria = c;
    }
    if !opts.include.is_empty() {
        cmp_opts.include_masks = opts.include.clone();
    }
    if !opts.exclude.is_empty() {
        cmp_opts.exclude_masks.extend(opts.exclude.iter().cloned());
    }
    let cmp = compare_folders(&left, &right, &cmp_opts).map_err(|e| e.to_string())?;
    let plan = plan_folder_sync(&cmp, preset);
    let actionable = plan.items.iter().filter(|i| i.enabled).count();
    if opts.dry_run {
        let summary = format!(
            "[sync dry-run] {} planned action(s): {} copy L->R, {} copy R->L, {} del L, {} del R, {} conflict(s)",
            actionable,
            plan.copy_to_right_count,
            plan.copy_to_left_count,
            plan.delete_left_count,
            plan.delete_right_count,
            plan.conflict_count
        );
        return Ok(HeadlessOutcome {
            identical: actionable == 0 && plan.conflict_count == 0,
            summary,
            report: None,
        });
    }
    let policy = load_enterprise_policy();
    let perm = opts.permanent_delete && !policy.disable_permanent_delete;
    let exec = execute_folder_sync_with_options(&left, &right, &plan.items, perm)
        .map_err(|e| e.to_string())?;
    if !exec.errors.is_empty() {
        return Err(format!(
            "sync completed with errors: {}",
            exec.errors.join("; ")
        ));
    }
    let summary = format!(
        "[sync] copied {} file(s) ({} bytes), deleted {} item(s), skipped {}, conflicts {}",
        exec.copied_files,
        exec.bytes_transferred,
        exec.deleted_items,
        exec.skipped_items,
        plan.conflict_count
    );
    Ok(HeadlessOutcome {
        identical: plan.conflict_count == 0,
        summary,
        report: None,
    })
}

/// Executes headless 3-way merge for either text files or directories
/// (`--merge <left> <base> <right> --output <out> [--conflict-policy markers|ours|theirs|fail]`).
pub fn run_headless_merge(opts: &CliOptions) -> Result<HeadlessOutcome, String> {
    if opts.positional.len() < 3 {
        return Err("--merge expects <left> <base> <right> (plus --output <path>)".into());
    }
    let out_raw = opts
        .output
        .as_deref()
        .or_else(|| opts.positional.get(3).map(String::as_str))
        .ok_or("--merge requires --output <path> (or a 4th positional output path)")?;
    let left = resolve_cli_path(&opts.positional[0])?;
    let base = resolve_cli_path(&opts.positional[1])?;
    let right = resolve_cli_path(&opts.positional[2])?;
    let out = resolve_cli_path(out_raw)?;
    let policy_mode = opts
        .conflict_policy
        .as_deref()
        .unwrap_or("markers")
        .trim()
        .to_ascii_lowercase();
    if !matches!(policy_mode.as_str(), "markers" | "ours" | "theirs" | "fail") {
        return Err(format!(
            "unknown --conflict-policy '{policy_mode}' (expected markers|ours|theirs|fail)"
        ));
    }

    if left.is_dir() && base.is_dir() && right.is_dir() {
        let rules = parse_rules(&opts.rules)?;
        let mut cmp_opts = FolderCompareOptions {
            text_rules: rules.text.clone(),
            ..Default::default()
        };
        if let Some(c) = rules.criteria {
            cmp_opts.criteria = c;
        }
        if !opts.include.is_empty() {
            cmp_opts.include_masks = opts.include.clone();
        }
        if !opts.exclude.is_empty() {
            cmp_opts.exclude_masks.extend(opts.exclude.iter().cloned());
        }
        let mut plan = compare_folders_three_way(&left, &base, &right, &cmp_opts)
            .map_err(|e| e.to_string())?;
        for entry in &mut plan.entries {
            if entry.action == FolderMergeAction::Unresolved {
                match policy_mode.as_str() {
                    "ours" => entry.action = FolderMergeAction::TakeLeft,
                    "theirs" => entry.action = FolderMergeAction::TakeRight,
                    _ => {}
                }
            }
        }
        let unresolved = plan
            .entries
            .iter()
            .filter(|e| e.action == FolderMergeAction::Unresolved)
            .count();
        if policy_mode == "fail" && unresolved > 0 {
            return Err(format!(
                "folder merge aborted: {unresolved} unresolved conflict(s)"
            ));
        }
        if opts.dry_run {
            return Ok(HeadlessOutcome {
                identical: unresolved == 0,
                summary: format!(
                    "[merge-folder dry-run] {} file(s), {} unresolved conflict(s)",
                    plan.stats.total_files, unresolved
                ),
                report: None,
            });
        }
        let ent_policy = load_enterprise_policy();
        let perm = opts.permanent_delete && !ent_policy.disable_permanent_delete;
        let rep =
            execute_folder_merge_with_options(&plan, &out, perm).map_err(|e| e.to_string())?;
        if !rep.errors.is_empty() {
            return Err(format!("folder merge errors: {}", rep.errors.join("; ")));
        }
        return Ok(HeadlessOutcome {
            identical: rep.conflicts.is_empty(),
            summary: format!(
                "[merge-folder] written {}, auto-merged {}, deleted {}, conflicts {} -> {}",
                rep.written_files,
                rep.auto_merged_files,
                rep.deleted_items,
                rep.conflicts.len(),
                display(&out)
            ),
            report: Some(display(&out)),
        });
    }

    // 3-way text file merge
    let l_txt = read_text(&left)?;
    let b_txt = read_text(&base)?;
    let r_txt = read_text(&right)?;
    let merged = merge_three_way(&l_txt, &b_txt, &r_txt);
    let mut conflicts = 0usize;
    let mut out_lines: Vec<String> = Vec::new();
    for h in &merged.hunks {
        match h.kind {
            MergeHunkKind::Conflict => {
                conflicts += 1;
                match policy_mode.as_str() {
                    "ours" => out_lines.extend(h.left_lines.iter().cloned()),
                    "theirs" => out_lines.extend(h.right_lines.iter().cloned()),
                    "fail" => {
                        return Err(format!(
                            "text merge aborted: {} conflict hunk(s) found",
                            merged.conflict_count
                        ));
                    }
                    _ => {
                        out_lines.push("<<<<<<< OURS".into());
                        out_lines.extend(h.left_lines.iter().cloned());
                        out_lines.push("=======".into());
                        out_lines.extend(h.right_lines.iter().cloned());
                        out_lines.push(">>>>>>> THEIRS".into());
                    }
                }
            }
            _ => out_lines.extend(h.merged_lines.iter().cloned()),
        }
    }
    let final_text = out_lines.join("\n");
    if !opts.dry_run {
        if out_raw == "-" {
            let mut stdout = std::io::stdout().lock();
            let _ = stdout.write_all(final_text.as_bytes());
            let _ = stdout.flush();
        } else {
            atomic_write_bytes(&out, final_text.as_bytes())
                .map_err(|e| format!("{out_raw}: {e}"))?;
        }
    }
    let clean = conflicts == 0 || matches!(policy_mode.as_str(), "ours" | "theirs");
    Ok(HeadlessOutcome {
        identical: clean,
        summary: format!(
            "[merge-text] {} hunk(s), {} conflict(s) (policy={policy_mode})",
            merged.hunks.len(),
            conflicts
        ),
        report: Some(if out_raw == "-" {
            "-".into()
        } else {
            display(&out)
        }),
    })
}

/// Executes headless unified patch application (`--apply-patch <patchFile> <targetFile> [--output <out>]`).
pub fn run_headless_patch(opts: &CliOptions) -> Result<HeadlessOutcome, String> {
    if opts.positional.len() < 2 {
        return Err("--apply-patch expects <patchFile> <targetFile>".into());
    }
    let patch_path = resolve_cli_path(&opts.positional[0])?;
    let target_path = resolve_cli_path(&opts.positional[1])?;
    let patch_raw = read_text(&patch_path)?;
    let target_raw = read_text(&target_path)?;
    let apply_opts = PatchApplyOptions {
        fuzz: opts.fuzz.unwrap_or(2),
        max_offset: None,
        ignore_whitespace: opts
            .rules
            .iter()
            .any(|r| r.eq_ignore_ascii_case("ignore-ws")),
        reverse: opts.reverse,
    };
    let res = apply_patch_text(&target_raw, &patch_raw, 0, &apply_opts)
        .map_err(|e| format!("failed to parse/apply unified patch: {e}"))?;
    if !opts.dry_run && res.clean {
        let out_raw = opts.output.as_deref();
        if out_raw == Some("-") {
            let mut stdout = std::io::stdout().lock();
            let _ = stdout.write_all(res.output.as_bytes());
            let _ = stdout.flush();
        } else {
            let dest = match out_raw {
                Some(p) => resolve_cli_path(p)?,
                None => target_path.clone(),
            };
            atomic_write_bytes(&dest, res.output.as_bytes())
                .map_err(|e| format!("{}: {e}", display(&dest)))?;
        }
    }
    Ok(HeadlessOutcome {
        identical: res.clean,
        summary: format!(
            "[apply-patch] {}/{} hunk(s) applied, {} rejected (max offset={}, max fuzz={})",
            res.applied_hunks.len(),
            res.total_hunks,
            res.rejected_hunks.len(),
            res.max_offset,
            res.max_fuzz
        ),
        report: opts.output.clone(),
    })
}

fn default_cli_workspace_dir() -> PathBuf {
    let exe = std::env::current_exe().ok();
    #[cfg(target_os = "windows")]
    let fallback = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("cn.fwpt.cleardiff");
    #[cfg(target_os = "macos")]
    let fallback = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("Library")
        .join("Application Support")
        .join("cn.fwpt.cleardiff");
    #[cfg(all(unix, not(target_os = "macos")))]
    let fallback = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(std::env::temp_dir)
        .join("cn.fwpt.cleardiff");
    crate::resolve_workspace_dir_for_exe(exe.as_deref(), &fallback, cfg!(target_os = "macos")).0
}

/// Runs headless file version / audio metadata comparison.
fn run_file_info(
    left: &Path,
    right: &Path,
    format: Option<ReportFormat>,
) -> Result<(bool, String, Option<String>), String> {
    let cmp = compare_file_info(left, right).map_err(|e| e.to_string())?;
    let identical = cmp.differing_rows == 0;
    let summary = format!(
        "{} vs {} ({} fields, {} differing)",
        cmp.left.format,
        cmp.right.format,
        cmp.rows.len(),
        cmp.differing_rows
    );
    let report = match format {
        None => None,
        Some(ReportFormat::Csv) => {
            let mut csv = String::from("Group,Field,Status,Left,Right\n");
            for r in &cmp.rows {
                let st = if r.differs { "diff" } else { "same" };
                let _ = writeln!(
                    csv,
                    "{},{},{},{},{}",
                    csv_cell(&r.group),
                    csv_cell(&r.label),
                    st,
                    csv_cell(r.left.as_deref().unwrap_or("")),
                    csv_cell(r.right.as_deref().unwrap_or("")),
                );
            }
            Some(csv)
        }
        Some(ReportFormat::Patch) => {
            let mut txt = format!(
                "ClearDiff Version / Audio Metadata Report\nLeft:  {}\nRight: {}\nDiffs: {}\n\n",
                display(left),
                display(right),
                cmp.differing_rows
            );
            for r in &cmp.rows {
                let mark = if r.differs { "!=" } else { "==" };
                let _ = writeln!(
                    txt,
                    "[{mark}] {}: {} | {}",
                    r.label,
                    r.left.as_deref().unwrap_or("-"),
                    r.right.as_deref().unwrap_or("-")
                );
            }
            Some(txt)
        }
        Some(ReportFormat::Html) => {
            let mut rows_html = String::new();
            for r in &cmp.rows {
                let cls = if r.differs { "diff" } else { "same" };
                let _ = writeln!(
                    rows_html,
                    "<tr class=\"{cls}\"><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                    esc(&r.group),
                    esc(&r.label),
                    esc(r.left.as_deref().unwrap_or("—")),
                    esc(r.right.as_deref().unwrap_or("—")),
                );
            }
            Some(format!(
                "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>ClearDiff Metadata Compare</title>\
                 <style>body{{font-family:system-ui,sans-serif;background:#1e1f22;color:#dfe1e5;margin:0;padding:16px}}\
                 table{{width:100%;border-collapse:collapse;font-size:13px}}th,td{{padding:6px 10px;border-bottom:1px solid #323438;text-align:left}}\
                 th{{background:#25272b}}tr.diff{{background:rgba(239,68,68,.16)}}</style></head>\
                 <body><h2>ClearDiff Version / Audio Metadata Report</h2><p>{}</p>\
                 <table><thead><tr><th>Group</th><th>Field</th><th>{}</th><th>{}</th></tr></thead><tbody>{rows_html}</tbody></table></body></html>",
                esc(&summary),
                esc(&display(left)),
                esc(&display(right)),
            ))
        }
    };
    Ok((identical, summary, report))
}

/// Executes headless folder snapshot creation (`--snapshot <dir> --output <out.cdsnap>`).
pub fn run_headless_snapshot(opts: &CliOptions) -> Result<HeadlessOutcome, String> {
    let dir_raw = opts
        .snapshot
        .as_deref()
        .ok_or("missing --snapshot directory")?;
    let out_raw = opts
        .output
        .as_deref()
        .or(opts.report.as_deref())
        .ok_or("--snapshot requires --output <file.cdsnap>")?;
    let dir = resolve_cli_path(dir_raw)?;
    let out = resolve_cli_path(out_raw)?;
    let snap = save_folder_snapshot(&dir, &out, true, &FolderCompareOptions::default())
        .map_err(|e| e.to_string())?;
    let total_files = snap.entries.iter().filter(|e| !e.is_dir).count();
    let total_bytes: u64 = snap
        .entries
        .iter()
        .filter(|e| !e.is_dir)
        .map(|e| e.size)
        .sum();
    Ok(HeadlessOutcome {
        identical: true,
        summary: format!(
            "[snapshot] {} entries ({} B) -> {}",
            total_files,
            total_bytes,
            display(&out)
        ),
        report: Some(display(&out)),
    })
}

fn tokenize_script_line(line: &str, script_args: &[String]) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if let Some(q) = quote {
            if ch == '\\' && chars.peek() == Some(&q) {
                if let Some(next) = chars.next() {
                    cur.push(next);
                }
            } else if ch == q {
                quote = None;
            } else {
                cur.push(ch);
            }
        } else if ch == '#' && cur.is_empty() {
            break;
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
        } else if ch.is_whitespace() {
            if !cur.is_empty() {
                tokens.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    // Substitute %1..%9 placeholders after tokenizing so Windows backslashes & spaces stay intact.
    for tok in &mut tokens {
        for (idx, val) in script_args.iter().take(9).enumerate() {
            let needle = format!("%{}", idx + 1);
            if tok.contains(&needle) {
                *tok = tok.replace(&needle, val);
            }
        }
    }
    tokens
}

/// Runs a ClearDiff automation batch script (`--script <file>` or `@<file> [args...]`).
///
/// Supported directives (one per line, `#` comments, `%1`..`%9` argument substitution):
/// - `criteria <binary|timestamp|crc32|sha256|rules>`
/// - `filter "<include/exclude masks separated by ; or ,; prefix - to exclude>"`
/// - `rules <r1,r2,...>`
/// - `load "<left>" "<right>"` or `load "<left>" "<base>" "<right>"`
/// - `sync <update-lr|update-rl|mirror-lr|mirror-rl|two-way> [dry-run]`
/// - `merge "<output>" [conflict=<markers|ours|theirs|fail>] [dry-run]`
/// - `report "<output.(html|patch|csv)>" [kind=<text|folder|table|hex|picture|document|version>]`
/// - `snapshot <left|right> "<output.cdsnap>"`
/// - `log "<logfile>"`
pub fn run_batch_script(
    script_path: &Path,
    script_args: &[String],
    global_dry_run: bool,
) -> Result<HeadlessOutcome, String> {
    let raw = read_text(script_path)?;
    let mut left_path: Option<String> = None;
    let mut base_path: Option<String> = None;
    let mut right_path: Option<String> = None;
    let mut rules: Vec<String> = Vec::new();
    let mut include: Vec<String> = Vec::new();
    let mut exclude: Vec<String> = Vec::new();
    let mut log_file: Option<PathBuf> = None;
    let mut logs: Vec<String> = Vec::new();
    let mut all_identical = true;
    let mut executed_ops = 0usize;
    let mut last_report: Option<String> = None;

    for (line_idx, raw_line) in raw.lines().enumerate() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
            continue;
        }
        let tokens = tokenize_script_line(trimmed, script_args);
        if tokens.is_empty() {
            continue;
        }
        let cmd = tokens[0].to_ascii_lowercase();
        let line_no = line_idx + 1;
        match cmd.as_str() {
            "log" => {
                let p = tokens
                    .get(1)
                    .ok_or_else(|| format!("script line {line_no}: log requires <path>"))?;
                log_file = Some(resolve_cli_path(p)?);
            }
            "criteria" => {
                let c = tokens
                    .get(1)
                    .ok_or_else(|| format!("script line {line_no}: criteria requires a mode"))?;
                rules.push(c.clone());
                logs.push(format!("line {line_no}: criteria {c}"));
            }
            "rules" => {
                for tok in &tokens[1..] {
                    rules.extend(split_list(tok));
                }
                logs.push(format!("line {line_no}: rules updated"));
            }
            "filter" => {
                include.clear();
                exclude.clear();
                for tok in &tokens[1..] {
                    for part in split_list(tok) {
                        if let Some(ex) = part.strip_prefix('-') {
                            if !ex.trim().is_empty() {
                                exclude.push(ex.trim().to_string());
                            }
                        } else if !part.is_empty() {
                            include.push(part);
                        }
                    }
                }
                logs.push(format!(
                    "line {line_no}: filter include={:?} exclude={:?}",
                    include, exclude
                ));
            }
            "load" => {
                if tokens.len() == 3 {
                    left_path = Some(tokens[1].clone());
                    base_path = None;
                    right_path = Some(tokens[2].clone());
                } else if tokens.len() >= 4 {
                    left_path = Some(tokens[1].clone());
                    base_path = Some(tokens[2].clone());
                    right_path = Some(tokens[3].clone());
                } else {
                    return Err(format!(
                        "script line {line_no}: load expects <left> <right> or <left> <base> <right>"
                    ));
                }
                logs.push(format!("line {line_no}: load {:?}", &tokens[1..]));
            }
            "sync" => {
                let preset = tokens
                    .get(1)
                    .ok_or_else(|| format!("script line {line_no}: sync requires preset"))?;
                let (Some(l), Some(r)) = (&left_path, &right_path) else {
                    return Err(format!("script line {line_no}: sync called before load"));
                };
                let dry = global_dry_run
                    || tokens[2..]
                        .iter()
                        .any(|t| t.eq_ignore_ascii_case("dry-run") || t == "--dry-run");
                let out = run_headless_sync(&CliOptions {
                    sync_preset: Some(preset.clone()),
                    rules: rules.clone(),
                    include: include.clone(),
                    exclude: exclude.clone(),
                    dry_run: dry,
                    positional: vec![l.clone(), r.clone()],
                    ..Default::default()
                })?;
                if !out.identical {
                    all_identical = false;
                }
                executed_ops += 1;
                logs.push(format!("line {line_no}: {}", out.summary));
            }
            "merge" => {
                let output = tokens
                    .get(1)
                    .ok_or_else(|| format!("script line {line_no}: merge requires <output>"))?;
                let (Some(l), Some(b), Some(r)) = (&left_path, &base_path, &right_path) else {
                    return Err(format!(
                        "script line {line_no}: merge requires 3-way load <left> <base> <right>"
                    ));
                };
                let mut policy = None;
                let mut dry = global_dry_run;
                for t in &tokens[2..] {
                    if let Some(p) = t.strip_prefix("conflict=") {
                        policy = Some(p.to_string());
                    } else if t.eq_ignore_ascii_case("dry-run") || t == "--dry-run" {
                        dry = true;
                    }
                }
                let out = run_headless_merge(&CliOptions {
                    merge: true,
                    output: Some(output.clone()),
                    conflict_policy: policy,
                    rules: rules.clone(),
                    include: include.clone(),
                    exclude: exclude.clone(),
                    dry_run: dry,
                    positional: vec![l.clone(), b.clone(), r.clone()],
                    ..Default::default()
                })?;
                if !out.identical {
                    all_identical = false;
                }
                last_report = out.report.clone();
                executed_ops += 1;
                logs.push(format!("line {line_no}: {}", out.summary));
            }
            "report" => {
                let output = tokens
                    .get(1)
                    .ok_or_else(|| format!("script line {line_no}: report requires <output>"))?;
                let (Some(l), Some(r)) = (&left_path, &right_path) else {
                    return Err(format!("script line {line_no}: report called before load"));
                };
                let kind = tokens[2..]
                    .iter()
                    .find_map(|t| t.strip_prefix("kind=").map(String::from));
                let out = run_compare(&CliOptions {
                    report: Some(output.clone()),
                    kind,
                    rules: rules.clone(),
                    include: include.clone(),
                    exclude: exclude.clone(),
                    positional: vec![l.clone(), r.clone()],
                    ..Default::default()
                })?;
                if !out.identical {
                    all_identical = false;
                }
                last_report = out.report.clone();
                executed_ops += 1;
                logs.push(format!("line {line_no}: {}", out.summary));
            }
            "snapshot" => {
                let side = tokens
                    .get(1)
                    .ok_or_else(|| format!("script line {line_no}: snapshot requires <left|right> <out.cdsnap>"))?;
                let output = tokens
                    .get(2)
                    .ok_or_else(|| format!("script line {line_no}: snapshot requires <out.cdsnap>"))?;
                let dir = if side.eq_ignore_ascii_case("right") {
                    right_path.as_ref()
                } else {
                    left_path.as_ref()
                }
                .ok_or_else(|| format!("script line {line_no}: snapshot called before load"))?;
                let out = run_headless_snapshot(&CliOptions {
                    snapshot: Some(dir.clone()),
                    output: Some(output.clone()),
                    ..Default::default()
                })?;
                last_report = out.report.clone();
                executed_ops += 1;
                logs.push(format!("line {line_no}: {}", out.summary));
            }
            other => {
                return Err(format!(
                    "script line {line_no}: unknown script directive '{other}'"
                ));
            }
        }
    }

    if let Some(lp) = log_file {
        let content = format!("{}\n", logs.join("\n"));
        atomic_write_bytes(&lp, content.as_bytes())
            .map_err(|e| format!("failed to write script log {}: {e}", display(&lp)))?;
    }

    Ok(HeadlessOutcome {
        identical: all_identical,
        summary: format!(
            "[script] executed {executed_ops} operation(s) from {}",
            display(script_path)
        ),
        report: last_report,
    })
}

fn semantic_change_label(change: SemanticChangeKind) -> &'static str {
    match change {
        SemanticChangeKind::Unchanged => "unchanged",
        SemanticChangeKind::CosmeticOnly => "cosmeticOnly",
        SemanticChangeKind::Modified => "modified",
        SemanticChangeKind::Moved => "moved",
        SemanticChangeKind::MovedAndModified => "movedAndModified",
        SemanticChangeKind::Renamed => "renamed",
        SemanticChangeKind::Added => "added",
        SemanticChangeKind::Deleted => "deleted",
    }
}

fn run_semantic(
    left: &Path,
    right: &Path,
    format: Option<ReportFormat>,
) -> Result<(bool, String, Option<String>), String> {
    let l = read_text(left)?;
    let r = read_text(right)?;
    let mut lang = detect_language_from_path(&display(left));
    if lang == "plaintext" {
        lang = detect_language_from_path(&display(right));
    }
    let sem = compare_semantic(&l, &r, &lang);
    let st = &sem.summary;
    let identical = st.meaningful_changes == 0;
    let summary = format!(
        "{} ({} symbol(s): {} meaningful, {} modified, {} moved, {} moved+modified, {} renamed, {} added, {} deleted, {} cosmetic-only)",
        sem.language,
        st.total_symbols,
        st.meaningful_changes,
        st.modified,
        st.moved,
        st.moved_and_modified,
        st.renamed,
        st.added,
        st.deleted,
        st.cosmetic_only,
    );
    let rows: Vec<Vec<String>> = sem
        .flat_entries
        .iter()
        .filter(|e| e.change != SemanticChangeKind::Unchanged)
        .map(|e| {
            let l_span = e
                .left_range
                .map(|r| format!("L{}-{}", r.start_line, r.end_line))
                .unwrap_or_else(|| "-".into());
            let r_span = e
                .right_range
                .map(|r| format!("R{}-{}", r.start_line, r.end_line))
                .unwrap_or_else(|| "-".into());
            vec![
                semantic_change_label(e.change).into(),
                format!("{:?}", e.kind),
                e.qualified_name.clone(),
                l_span,
                r_span,
            ]
        })
        .collect();
    let report = match format {
        None => None,
        Some(ReportFormat::Html) => Some(simple_html(
            &format!(
                "ClearDiff Semantic Report: {} ⇄ {}",
                display(left),
                display(right)
            ),
            &summary,
            &["Change", "Kind", "Symbol", "Left Lines", "Right Lines"],
            &rows,
        )),
        Some(ReportFormat::Csv) => {
            let mut out = csv_row(&[
                "change".into(),
                "kind".into(),
                "symbol".into(),
                "left_lines".into(),
                "right_lines".into(),
            ]);
            for row in &rows {
                out.push_str(&csv_row(row));
            }
            Some(out)
        }
        Some(ReportFormat::Patch) => {
            let mut out = format!(
                "# ClearDiff Semantic Diff ({})\n# Left:  {}\n# Right: {}\n# Summary: {}\n",
                sem.language,
                display(left),
                display(right),
                summary
            );
            for row in &rows {
                let _ = writeln!(
                    out,
                    "[{}] {} {} ({} -> {})",
                    row[0], row[1], row[2], row[3], row[4]
                );
            }
            Some(out)
        }
    };
    Ok((identical, summary, report))
}

fn run_single_file_ocr(opts: &CliOptions) -> Result<HeadlessOutcome, String> {
    if load_enterprise_policy().disable_ocr {
        return Err("local OCR is disabled by enterprise policy".into());
    }
    let path = resolve_cli_path(&opts.positional[0])?;
    if !path.is_file() {
        return Err(format!("file not found: {}", opts.positional[0]));
    }
    let ocr_opts = OcrOptions {
        pdf_password: opts.pdf_password.clone(),
        ..Default::default()
    };
    let res = if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
    {
        run_local_ocr_on_pdf(&path, &ocr_opts).map_err(|e| e.to_string())?
    } else {
        run_local_ocr_on_image(&path, &ocr_opts).map_err(|e| e.to_string())?
    };
    let out_target = opts.output.as_deref().or(opts.report.as_deref());
    let written = match out_target {
        Some("-") | None => {
            let mut out = std::io::stdout().lock();
            let _ = out.write_all(res.text.as_bytes());
            if !res.text.ends_with('\n') {
                let _ = out.write_all(b"\n");
            }
            let _ = out.flush();
            Some("-".to_string())
        }
        Some(p) => {
            let dest = resolve_cli_path(p)?;
            atomic_write_bytes(&dest, res.text.as_bytes()).map_err(|e| format!("{p}: {e}"))?;
            Some(clean_display_path(&dest))
        }
    };
    Ok(HeadlessOutcome {
        identical: true,
        summary: format!(
            "[ocr] {} page(s), {} char(s) in {}ms via {}",
            res.total_pages,
            res.text.chars().count(),
            res.elapsed_ms,
            res.engine.engine_name
        ),
        report: written,
    })
}

/// Runs one headless comparison and writes the report (if requested).
pub fn run_compare(opts: &CliOptions) -> Result<HeadlessOutcome, String> {
    if opts.list_mtp {
        let devices = list_portable_devices();
        let json = serde_json::to_string_pretty(&devices).map_err(|e| e.to_string())?;
        return Ok(HeadlessOutcome {
            identical: true,
            summary: format!("[mtp] {} portable device(s) detected", devices.len()),
            report: Some(json),
        });
    }
    if opts.ocr && load_enterprise_policy().disable_ocr {
        return Err("local OCR is disabled by enterprise policy".into());
    }
    if let Some(ref script_raw) = opts.script {
        let sp = resolve_cli_path(script_raw)?;
        return run_batch_script(&sp, &opts.positional, opts.dry_run);
    }
    if opts.snapshot.is_some() {
        return run_headless_snapshot(opts);
    }
    if opts.ocr && opts.positional.len() == 1 && opts.session.is_none() {
        return run_single_file_ocr(opts);
    }

    // Resolve `--session <name>` from workspace `sessions.json` if provided.
    let mut effective_opts = opts.clone();
    if let Some(ref sess_name) = opts.session {
        let ws = default_cli_workspace_dir();
        let store = SessionStoreData::load(&ws);
        let found = store
            .sessions
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(sess_name.trim()))
            .ok_or_else(|| format!("saved session not found: '{sess_name}'"))?;
        if effective_opts.positional.is_empty() {
            if let Some(ref base) = found.base_path {
                effective_opts.positional =
                    vec![found.left_path.clone(), base.clone(), found.right_path.clone()];
            } else {
                effective_opts.positional = vec![found.left_path.clone(), found.right_path.clone()];
            }
        }
        if effective_opts.kind.is_none() {
            effective_opts.kind = Some(CliKind::from_session(found.kind).label().to_string());
        }
        if effective_opts.output.is_none() {
            effective_opts.output = found.output_path.clone();
        }
    }
    let opts = &effective_opts;

    if opts.sync_preset.is_some() {
        return run_headless_sync(opts);
    }
    if opts.merge {
        return run_headless_merge(opts);
    }
    if opts.apply_patch {
        return run_headless_patch(opts);
    }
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
    let kind = if opts.semantic {
        CliKind::Semantic
    } else {
        match &opts.kind {
            Some(k) => CliKind::parse(k)?,
            None => {
                let r = resolve_cli_path(right_raw)?;
                if opts.rich_doc
                    || document_format_of_path(&left).is_some()
                    || document_format_of_path(&r).is_some()
                {
                    CliKind::Document
                } else if is_version_or_audio_path(&left) && is_version_or_audio_path(&r) {
                    CliKind::Info
                } else {
                    CliKind::from_session(detect_session_kind(&left, &r, None))
                }
            }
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
            CliKind::Text => run_text_or_document(
                &left,
                &right,
                &rules,
                format,
                opts.pdf_password.as_deref(),
                false,
                opts.rich_doc,
                opts.ocr,
            )?,
            CliKind::Document => run_text_or_document(
                &left,
                &right,
                &rules,
                format,
                opts.pdf_password.as_deref(),
                true,
                opts.rich_doc,
                opts.ocr,
            )?,
            CliKind::Semantic => run_semantic(&left, &right, format)?,
            CliKind::Folder => {
                run_folder(&left, &right, &rules, &opts.include, &opts.exclude, format)?
            }
            CliKind::Table => run_table(&left, &right, &rules, format)?,
            CliKind::Hex => run_hex(&left, &right, format)?,
            CliKind::Picture => run_picture(&left, &right, &rules, format)?,
            CliKind::Info => run_file_info(&left, &right, format)?,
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

Headless Compare (no window, for CI):
  ClearDiff --report <out.html|out.patch|out.csv|-> [options] <left> <right>
  ClearDiff --exit-code [--quiet] [options] <left> <right>

Headless Sync / 3-Way Merge / Patch Apply / Batch Script / Snapshot:
  ClearDiff --sync <update-lr|update-rl|mirror-lr|mirror-rl|two-way> [--dry-run] <leftDir> <rightDir>
  ClearDiff --merge <left> <base> <right> --output <out> [--conflict-policy markers|ours|theirs|fail]
  ClearDiff --apply-patch <patchFile> <targetFile> [--output <out>] [--fuzz N] [--reverse] [--dry-run]
  ClearDiff --script <script.cdscript> [arg1 arg2 ...]   (or: ClearDiff @script.cdscript [args...])
  ClearDiff --session \"<savedSessionName>\" [--report <out.html|csv|patch>] [--exit-code]
  ClearDiff --snapshot <folder> --output <baseline.cdsnap>

License Management (Offline Ed25519):
  ClearDiff --license-status
  ClearDiff --activate-license <certificate.cdlic|CLEARDIFF1...>

Options:
  --kind <text|document|semantic|folder|table|hex|picture|git|version|audio>   force compare type (default: auto-detect)
  --semantic              compare source files structurally by symbols (ignores cosmetic-only edits)
  --rich-doc              include Office headings, styles, merged table spans & embedded media manifest
  --ocr                   enable local offline OCR fallback for scanned PDFs/images (or OCR a single file)
  --list-mtp              list attached portable / MTP / USB storage devices as JSON and exit
  --pdf-password <pwd>    password for decrypting encrypted PDF documents
  --rules <r1,r2,...>     ignore-case, ignore-ws, ignore-ws-change, ignore-leading-ws,
                          ignore-trailing-ws, ignore-blank-lines, ignore-comments,
                          ignore-numbers, strict-eol, patience, unimportant=<regex>,
                          folder criteria: timestamp|binary|crc32|sha256|rules,
                          table: key=<col>[+<col>], tolerance=<n>; picture: tolerance=<0-255>, ignore-alpha
  --include <globs>       folder compare/sync include masks (comma separated)
  --exclude <globs>       folder compare/sync extra exclude masks (comma separated)
  --format <html|patch|csv>  override the report format inferred from the extension
  --dry-run               simulate sync/merge/patch without modifying files on disk
  --permanent-delete      bypass Recycle Bin during --sync/--merge (blocked if enterprise policy locks it)
  --quiet, -q             print nothing (except output written to '-')
  --exit-code             exit 0 = identical/clean, 1 = different/conflicts, 2 = error
  --version, -V           print the version
  --help, -h              show this help

Examples:
  ClearDiff --kind document --report diff.html old.docx new.docx
  ClearDiff --kind git --report out.patch <repo> <leftRef>..<rightRef>
  ClearDiff --sync update-lr --exclude \"node_modules,target\" src/ dst/
  ClearDiff --merge ours.rs base.rs theirs.rs --output merged.rs --conflict-policy fail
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
    if let Some(ref raw_lic) = opts.activate_license {
        let ws = default_cli_workspace_dir();
        let content = if Path::new(raw_lic).is_file() {
            const MAX_CLI_LICENSE_BYTES: u64 = 64 * 1024;
            let read_res: Result<String, String> = (|| {
                use std::io::Read as _;
                let f = std::fs::File::open(raw_lic).map_err(|e| e.to_string())?;
                let mut buf = Vec::new();
                f.take(MAX_CLI_LICENSE_BYTES + 1)
                    .read_to_end(&mut buf)
                    .map_err(|e| e.to_string())?;
                if buf.len() as u64 > MAX_CLI_LICENSE_BYTES {
                    return Err("license file exceeds 64 KB limit".to_string());
                }
                String::from_utf8(buf).map_err(|e| e.to_string())
            })();
            match read_res {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("ClearDiff license error: {e}");
                    return Some(EXIT_ERROR);
                }
            }
        } else {
            raw_lic.clone()
        };
        return match install_license(&ws, &content) {
            Ok(st) => {
                if !opts.quiet {
                    println!(
                        "ClearDiff license activated: {} ({:?}, licensee={}, seats={})",
                        st.license_id.as_deref().unwrap_or("-"),
                        st.edition,
                        st.licensee.as_deref().unwrap_or("-"),
                        st.seats
                    );
                }
                Some(0)
            }
            Err(e) => {
                eprintln!("ClearDiff license error: {e}");
                Some(EXIT_ERROR)
            }
        };
    }
    if opts.license_status {
        let ws = default_cli_workspace_dir();
        let st = load_license_status(&ws);
        if let Ok(json) = serde_json::to_string_pretty(&st) {
            println!("{json}");
        }
        return Some(0);
    }
    if opts.list_mtp {
        let devices = list_portable_devices();
        if let Ok(json) = serde_json::to_string_pretty(&devices) {
            println!("{json}");
        }
        return Some(0);
    }
    match run_compare(&opts) {
        Ok(outcome) => {
            let to_stdout = outcome.report.as_deref() == Some("-");
            if !opts.quiet {
                let verdict = if outcome.identical {
                    "identical"
                } else {
                    "different"
                };
                let line = match &outcome.report {
                    Some(r) if r != "-" => {
                        format!("ClearDiff: {verdict} {} -> {r}", outcome.summary)
                    }
                    _ => format!("ClearDiff: {verdict} {}", outcome.summary),
                };
                if to_stdout {
                    eprintln!("{line}");
                } else {
                    println!("{line}");
                }
            }
            if opts.exit_code {
                Some(if outcome.identical {
                    EXIT_IDENTICAL
                } else {
                    EXIT_DIFFERENT
                })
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
            "--report",
            "out.csv",
            "--kind=folder",
            "--rules",
            "ignore-case,crc32",
            "-q",
            "--exit-code",
            "L",
            "R",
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
        let r = parse_rules(&s(&[
            "ignore-ws",
            "ignore-case",
            "sha256",
            "tolerance=0.5",
            "key=0+2",
        ]))
        .unwrap();
        assert_eq!(r.text.whitespace, WhitespaceRule::IgnoreAll);
        assert!(r.text.ignore_case);
        assert_eq!(r.criteria, Some(CompareCriteria::Sha256));
        assert_eq!(r.tolerance, Some(0.5));
        assert_eq!(r.key_columns, vec![0, 2]);
        assert!(parse_rules(&s(&["nope"])).is_err());
    }

    #[test]
    fn report_format_from_extension() {
        assert_eq!(
            ReportFormat::from_path("a.HTML").unwrap(),
            ReportFormat::Html
        );
        assert_eq!(
            ReportFormat::from_path("a.diff").unwrap(),
            ReportFormat::Patch
        );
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
            positional: vec![
                l.to_string_lossy().into_owned(),
                r.to_string_lossy().into_owned(),
            ],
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
            positional: vec![
                l.to_string_lossy().into_owned(),
                same.to_string_lossy().into_owned(),
            ],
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
        let dir =
            std::env::temp_dir().join(format!("cleardiff_cli_eol_test_{}", std::process::id()));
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
        let dir =
            std::env::temp_dir().join(format!("cleardiff_cli_folder_patch_{}", std::process::id()));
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
        assert!(
            patch.contains("Binary files a/memo.rtf and b/memo.rtf differ"),
            "{patch}"
        );
        assert!(!patch.contains("+++ b/memo.rtf"), "{patch}");
        assert!(patch.contains("-old") && patch.contains("+new"), "{patch}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn headless_document_sync_merge_and_patch_work_end_to_end() {
        let dir = std::env::temp_dir().join(format!("cleardiff_cli_v13_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        // 1. --kind document on RTF files
        let d1 = dir.join("a.rtf");
        let d2 = dir.join("b.rtf");
        std::fs::write(&d1, r"{\rtf1 SharedHeader\par OldClause}").unwrap();
        std::fs::write(&d2, r"{\rtf1 SharedHeader\par NewClause}").unwrap();
        let doc_html = dir.join("doc.html");
        let doc_res = run_compare(&CliOptions {
            kind: Some("document".into()),
            report: Some(doc_html.to_string_lossy().into_owned()),
            positional: vec![
                d1.to_string_lossy().into_owned(),
                d2.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(!doc_res.identical);
        let rendered = std::fs::read_to_string(&doc_html).unwrap();
        assert!(rendered.contains("SharedHeader"), "{rendered}");
        assert!(
            rendered.contains("New") && rendered.contains("Clause"),
            "{rendered}"
        );

        // 2. --sync update-lr
        let sl = dir.join("sync_l");
        let sr = dir.join("sync_r");
        std::fs::create_dir_all(&sl).unwrap();
        std::fs::create_dir_all(&sr).unwrap();
        std::fs::write(sl.join("fresh.txt"), "hello sync").unwrap();
        let sync_res = run_compare(&CliOptions {
            sync_preset: Some("update-lr".into()),
            positional: vec![
                sl.to_string_lossy().into_owned(),
                sr.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(sync_res.identical);
        assert_eq!(
            std::fs::read_to_string(sr.join("fresh.txt")).unwrap(),
            "hello sync"
        );

        // 3. --merge 3-way text
        let ml = dir.join("ours.txt");
        let mb = dir.join("base.txt");
        let mr = dir.join("theirs.txt");
        let mo = dir.join("merged.txt");
        std::fs::write(&mb, "line1\nline2\nline3\n").unwrap();
        std::fs::write(&ml, "LINE1\nline2\nline3\n").unwrap();
        std::fs::write(&mr, "line1\nline2\nLINE3\n").unwrap();
        let merge_res = run_compare(&CliOptions {
            merge: true,
            output: Some(mo.to_string_lossy().into_owned()),
            positional: vec![
                ml.to_string_lossy().into_owned(),
                mb.to_string_lossy().into_owned(),
                mr.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(merge_res.identical);
        assert_eq!(
            std::fs::read_to_string(&mo).unwrap(),
            "LINE1\nline2\nLINE3\n"
        );

        // 4. --apply-patch
        let ptgt = dir.join("target.txt");
        let pout = dir.join("patched.txt");
        let pfile = dir.join("fix.patch");
        std::fs::write(&ptgt, "alpha\nbeta\ngamma\n").unwrap();
        std::fs::write(
            &pfile,
            "--- target.txt\n+++ target.txt\n@@ -1,3 +1,3 @@\n alpha\n-beta\n+BETA\n gamma\n",
        )
        .unwrap();
        let patch_res = run_compare(&CliOptions {
            apply_patch: true,
            output: Some(pout.to_string_lossy().into_owned()),
            positional: vec![
                pfile.to_string_lossy().into_owned(),
                ptgt.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(patch_res.identical);
        assert_eq!(
            std::fs::read_to_string(&pout).unwrap(),
            "alpha\nBETA\ngamma\n"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn batch_script_snapshot_and_version_info_work_end_to_end() {
        let dir =
            std::env::temp_dir().join(format!("cleardiff_cli_script_{}", uuid::Uuid::new_v4()));
        let left = dir.join("left");
        let right = dir.join("right");
        std::fs::create_dir_all(&left).unwrap();
        std::fs::create_dir_all(&right).unwrap();
        std::fs::write(left.join("cfg.txt"), "host=prod\n").unwrap();
        std::fs::write(right.join("cfg.txt"), "host=stage\n").unwrap();

        let report_html = dir.join("diff.html");
        let snap_file = dir.join("base.cdsnap");
        let log_file = dir.join("run.log");
        let script_file = dir.join("auto.cdscript");
        let script_body = format!(
            "# ClearDiff batch automation\n\
             log \"{}\"\n\
             criteria binary\n\
             filter \"*.txt;-*.tmp\"\n\
             load \"%1\" \"%2\"\n\
             snapshot left \"{}\"\n\
             report \"{}\" kind=folder\n",
            log_file.display().to_string().replace('\\', "/"),
            snap_file.display().to_string().replace('\\', "/"),
            report_html.display().to_string().replace('\\', "/"),
        );
        std::fs::write(&script_file, script_body).unwrap();

        let at_arg = format!("@{}", script_file.display());
        let left_arg = left.display().to_string();
        let right_arg = right.display().to_string();
        assert!(wants_headless(&s(&[&at_arg])));
        let parsed = parse_args(&s(&[&at_arg, &left_arg, &right_arg])).unwrap();
        let outcome = run_compare(&parsed).unwrap();
        assert!(!outcome.identical);
        assert!(report_html.is_file());
        assert!(snap_file.is_file());
        assert!(log_file.is_file());

        // --kind version on synthetic ELF binaries
        let mut elf1 = vec![0u8; 64];
        elf1[0..4].copy_from_slice(b"\x7fELF");
        elf1[4] = 2;
        elf1[5] = 1;
        elf1[18..20].copy_from_slice(&0x3Eu16.to_le_bytes());
        let mut elf2 = elf1.clone();
        elf2[18..20].copy_from_slice(&0xB7u16.to_le_bytes());
        let e1 = dir.join("a.so");
        let e2 = dir.join("b.so");
        std::fs::write(&e1, &elf1).unwrap();
        std::fs::write(&e2, &elf2).unwrap();
        let info_csv = dir.join("info.csv");
        let info_res = run_compare(&CliOptions {
            kind: Some("version".into()),
            report: Some(info_csv.display().to_string()),
            positional: vec![e1.display().to_string(), e2.display().to_string()],
            ..Default::default()
        })
        .unwrap();
        assert!(!info_res.identical);
        let csv_txt = std::fs::read_to_string(&info_csv).unwrap();
        assert!(csv_txt.contains("x86_64") && csv_txt.contains("AArch64"), "{csv_txt}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_new_v17_flags_and_runs_semantic_diff() {
        assert!(wants_headless(&s(&["--semantic", "a.ts", "b.ts"])));
        assert!(wants_headless(&s(&["--rich-doc", "a.docx", "b.docx"])));
        assert!(wants_headless(&s(&["--ocr", "scan.pdf"])));
        assert!(wants_headless(&s(&["--list-mtp"])));

        let parsed = parse_args(&s(&[
            "--semantic",
            "--rich-doc",
            "--ocr",
            "--list-mtp",
            "a.ts",
            "b.ts",
        ]))
        .unwrap();
        assert!(parsed.semantic && parsed.rich_doc && parsed.ocr && parsed.list_mtp);

        let dir =
            std::env::temp_dir().join(format!("cleardiff_cli_sem_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.ts");
        let b = dir.join("b.ts");
        let c = dir.join("c.ts");
        std::fs::write(&a, "export function add(x: number, y: number) {\n  return x + y;\n}\n")
            .unwrap();
        // Cosmetic-only formatting change
        std::fs::write(&b, "export function add(x: number, y: number) {\n  // sum\n  return x + y;\n}\n")
            .unwrap();
        // Meaningful logic change
        std::fs::write(&c, "export function add(x: number, y: number) {\n  return x * y;\n}\n")
            .unwrap();

        let cosmetic_res = run_compare(&CliOptions {
            semantic: true,
            positional: vec![a.display().to_string(), b.display().to_string()],
            ..Default::default()
        })
        .unwrap();
        assert!(cosmetic_res.identical, "{}", cosmetic_res.summary);

        let changed_csv = dir.join("sem.csv");
        let changed_res = run_compare(&CliOptions {
            semantic: true,
            report: Some(changed_csv.display().to_string()),
            positional: vec![a.display().to_string(), c.display().to_string()],
            ..Default::default()
        })
        .unwrap();
        assert!(!changed_res.identical, "{}", changed_res.summary);
        let csv_body = std::fs::read_to_string(&changed_csv).unwrap();
        assert!(csv_body.contains("modified") && csv_body.contains("add"), "{csv_body}");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
