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
    compare_document_structures, compare_registry_sources, decode_bytes_raw,
    detect_language_from_path, detect_session_kind, document_format_of_path,
    export_docx_redline_file, install_license, is_live_registry_path, load_enterprise_policy,
    load_license_status, read_text_file, read_text_file_with_options, resolve_user_path,
    run_local_ocr_on_image, run_local_ocr_on_pdf, validate_path, DocumentExtractOptions,
    EffectivePolicyDto, LineEnding, OcrOptions, RegDiffStatus, SessionKind, SessionStoreData,
    TextFileDocument, TextReadOptions,
};
use cleardiff_diff::{
    apply_patch_text, apply_patch_to_directory, compare_cross_format_configs, compare_semantic,
    diff_texts, export_document_redline_html_localized, export_text_diff_html,
    export_unified_patch, merge_three_way_structured, merge_three_way_with_options,
    CrossFormatChangeKind, DiffAlgorithmKind, DiffRowKind, DirectoryPatchAction, MergeHunkKind,
    MergeOptions, PatchApplyOptions, SemanticChangeKind, StructuredFormat, TextDiffOptions,
    WhitespaceRule,
};
use cleardiff_fs::{
    build_sync_state_db_from_compare, compare_folders, compare_folders_three_way,
    default_sync_state_db_path, execute_folder_merge_with_options,
    execute_folder_sync_with_config, export_folder_diff_csv, export_folder_diff_html,
    export_linked_folder_html_report, export_sync_plan_html_localized, generate_checksum_manifest,
    list_portable_devices, load_sync_state_db, plan_folder_sync, plan_stateful_two_way_sync,
    save_folder_snapshot, save_sync_state_db, verify_checksum_manifest, AlignmentOverrideRule,
    CompareCriteria, FolderCompareOptions, FolderCompareResult, FolderDiffStatus,
    FolderMergeAction, SyncActionKind, SyncConflictPolicy, SyncExecutionReport, SyncOptions,
    SyncPlan, SyncPreset,
};
use cleardiff_git::{
    compare_git_refs, compare_git_refs_merge_base, export_git_diff_html, export_git_diff_patch,
    REF_WORKING_TREE,
};
use cleardiff_hex::{apply_binary_patch, export_binary_patch, scan_hex_diff};
use cleardiff_media::{
    compare_file_info, compare_image_folders_gallery, compare_image_metadata, compare_images,
    export_image_diff_html_localized, export_image_gallery_html_localized, is_version_or_audio_path,
};
use cleardiff_remote::{
    compare_sides_with_remote_cancellable, execute_remote_folder_sync, is_remote_uri,
    parse_remote_uri, plan_remote_folder_sync, read_remote_file, RemoteFolderSyncOptions,
    SideSource, MAX_REMOTE_FILE_BYTES,
};
use cleardiff_table::{
    compare_sqlite_schemas, compare_table_files, export_table_diff_csv, export_table_diff_html,
    SqliteSchemaDiffKind, TableCompareOptions,
};
use serde::{Deserialize, Serialize};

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
    Registry,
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
            "registry" | "reg" => Ok(Self::Registry),
            "version" | "audio" | "mp3" | "info" | "metadata" => Ok(Self::Info),
            other => Err(format!(
                "unknown --kind '{other}' (expected text|document|semantic|folder|table|hex|picture|git|registry|version|audio)"
            )),
        }
    }

    fn from_session(kind: SessionKind) -> Self {
        match kind {
            SessionKind::FolderCompare | SessionKind::FolderSync | SessionKind::FolderMerge => {
                Self::Folder
            }
            SessionKind::TextCompare
            | SessionKind::TextMerge
            | SessionKind::PatchApply
            | SessionKind::TextEdit => Self::Text,
            SessionKind::RegistryCompare => Self::Registry,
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
            Self::Registry => "registry",
            Self::Info => "info",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportFormat {
    Html,
    Redline,
    Patch,
    Csv,
    Json,
    Junit,
    Sarif,
}

impl ReportFormat {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "html" | "htm" => Ok(Self::Html),
            "redline" | "redline-html" => Ok(Self::Redline),
            "patch" | "diff" | "txt" => Ok(Self::Patch),
            "csv" => Ok(Self::Csv),
            "json" => Ok(Self::Json),
            "junit" | "junit-xml" | "xml" => Ok(Self::Junit),
            "sarif" | "sarif-json" => Ok(Self::Sarif),
            other => Err(format!(
                "unsupported --format '{other}' (expected html|redline|patch|csv|json|junit|sarif)"
            )),
        }
    }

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
            "json" => Ok(Self::Json),
            "xml" | "junit" => Ok(Self::Junit),
            "sarif" => Ok(Self::Sarif),
            other => Err(format!(
                "unsupported report extension '.{other}' (expected .html, .patch/.diff, .csv, .json, .xml/.junit, or .sarif)"
            )),
        }
    }

    fn is_structured(self) -> bool {
        matches!(self, Self::Json | Self::Junit | Self::Sarif)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CliFinding {
    pub rule_id: String,
    pub level: String,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CliStructuredSummary {
    pub tool: String,
    pub version: String,
    pub kind: String,
    pub left: String,
    pub right: String,
    pub identical: bool,
    pub summary: String,
    pub finding_count: usize,
    pub findings: Vec<CliFinding>,
}

struct CompareRunOutput {
    identical: bool,
    summary: String,
    report: Option<String>,
    findings: Vec<CliFinding>,
}

const MAX_STRUCTURED_FINDINGS: usize = 2_000;

fn esc_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' | '\n' | '\r' => out.push(ch),
            c if (c as u32) < 0x20 => {}
            _ => out.push(ch),
        }
    }
    out
}

/// Renders a machine-readable CI/CD report in JSON, JUnit XML, or SARIF v2.1.0 format.
pub fn render_structured_report(
    format: ReportFormat,
    summary: &CliStructuredSummary,
) -> Result<String, String> {
    match format {
        ReportFormat::Json => {
            let mut s = serde_json::to_string_pretty(summary).map_err(|e| e.to_string())?;
            s.push('\n');
            Ok(s)
        }
        ReportFormat::Junit => {
            let suite_name = format!("cleardiff.{}", summary.kind);
            let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
            if summary.identical && summary.findings.is_empty() {
                let case_name = format!("{} vs {}", summary.left, summary.right);
                let _ = writeln!(
                    out,
                    "<testsuites name=\"ClearDiff\" tests=\"1\" failures=\"0\">"
                );
                let _ = writeln!(
                    out,
                    "  <testsuite name=\"{}\" tests=\"1\" failures=\"0\">",
                    esc_xml(&suite_name)
                );
                let _ = writeln!(
                    out,
                    "    <testcase classname=\"{}\" name=\"{}\"/>",
                    esc_xml(&suite_name),
                    esc_xml(&case_name)
                );
                out.push_str("  </testsuite>\n</testsuites>\n");
                return Ok(out);
            }
            if summary.findings.is_empty() {
                let case_name = format!("{} vs {}", summary.left, summary.right);
                let _ = writeln!(
                    out,
                    "<testsuites name=\"ClearDiff\" tests=\"1\" failures=\"1\">"
                );
                let _ = writeln!(
                    out,
                    "  <testsuite name=\"{}\" tests=\"1\" failures=\"1\">",
                    esc_xml(&suite_name)
                );
                let _ = writeln!(
                    out,
                    "    <testcase classname=\"{}\" name=\"{}\">",
                    esc_xml(&suite_name),
                    esc_xml(&case_name)
                );
                let _ = writeln!(
                    out,
                    "      <failure message=\"{}\" type=\"cleardiff.{}.diff\">{}</failure>",
                    esc_xml(&summary.summary),
                    esc_xml(&summary.kind),
                    esc_xml(&summary.summary)
                );
                out.push_str("    </testcase>\n  </testsuite>\n</testsuites>\n");
                return Ok(out);
            }
            let total = summary.findings.len();
            let _ = writeln!(
                out,
                "<testsuites name=\"ClearDiff\" tests=\"{total}\" failures=\"{total}\">"
            );
            let _ = writeln!(
                out,
                "  <testsuite name=\"{}\" tests=\"{total}\" failures=\"{total}\">",
                esc_xml(&suite_name)
            );
            for f in &summary.findings {
                let case_name = match f.line {
                    Some(ln) if ln > 0 => format!("{}:{ln}", f.path),
                    _ => f.path.clone(),
                };
                let _ = writeln!(
                    out,
                    "    <testcase classname=\"{}\" name=\"{}\">",
                    esc_xml(&suite_name),
                    esc_xml(&case_name)
                );
                let _ = writeln!(
                    out,
                    "      <failure message=\"{}\" type=\"{}\">{}</failure>",
                    esc_xml(&f.message),
                    esc_xml(&f.rule_id),
                    esc_xml(&format!("[{}] {}: {}", f.level, case_name, f.message))
                );
                out.push_str("    </testcase>\n");
            }
            out.push_str("  </testsuite>\n</testsuites>\n");
            Ok(out)
        }
        ReportFormat::Sarif => {
            let mut seen_rules = std::collections::BTreeSet::new();
            let mut rules_json = Vec::new();
            let mut results_json = Vec::new();

            for f in &summary.findings {
                if seen_rules.insert(f.rule_id.clone()) {
                    rules_json.push(serde_json::json!({
                        "id": f.rule_id,
                        "shortDescription": { "text": format!("ClearDiff {} finding ({})", summary.kind, f.rule_id) }
                    }));
                }
                let norm_uri = f.path.replace('\\', "/");
                let phys_loc = if let Some(ln) = f.line.filter(|&n| n >= 1) {
                    serde_json::json!({
                        "artifactLocation": { "uri": norm_uri },
                        "region": { "startLine": ln }
                    })
                } else {
                    serde_json::json!({
                        "artifactLocation": { "uri": norm_uri }
                    })
                };
                results_json.push(serde_json::json!({
                    "ruleId": f.rule_id,
                    "level": f.level,
                    "message": { "text": f.message },
                    "locations": [{ "physicalLocation": phys_loc }]
                }));
            }

            if !summary.identical && results_json.is_empty() {
                let rule_id = format!("cleardiff.{}.diff", summary.kind);
                rules_json.push(serde_json::json!({
                    "id": rule_id,
                    "shortDescription": { "text": format!("ClearDiff {} difference detected", summary.kind) }
                }));
                results_json.push(serde_json::json!({
                    "ruleId": rule_id,
                    "level": "warning",
                    "message": { "text": summary.summary },
                    "locations": [{
                        "physicalLocation": {
                            "artifactLocation": { "uri": summary.right.replace('\\', "/") }
                        }
                    }]
                }));
            }

            let sarif = serde_json::json!({
                "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
                "version": "2.1.0",
                "runs": [{
                    "tool": {
                        "driver": {
                            "name": summary.tool,
                            "version": summary.version,
                            "informationUri": "https://fwpt.cn/cleardiff.html",
                            "rules": rules_json
                        }
                    },
                    "results": results_json
                }]
            });
            let mut s = serde_json::to_string_pretty(&sarif).map_err(|e| e.to_string())?;
            s.push('\n');
            Ok(s)
        }
        _ => Err("render_structured_report requires json, junit, or sarif format".into()),
    }
}

fn resolve_report_format(opts: &CliOptions) -> Result<Option<ReportFormat>, String> {
    match (&opts.format, &opts.report) {
        (Some(f), _) => Ok(Some(ReportFormat::parse(f)?)),
        (None, Some(path)) => Ok(Some(ReportFormat::from_path(path)?)),
        (None, None) => Ok(None),
    }
}

fn write_cli_report_output(
    opts: &CliOptions,
    content: &str,
) -> Result<Option<String>, String> {
    if let Some(ref path) = opts.report {
        if path == "-" {
            let mut out = std::io::stdout().lock();
            let _ = out.write_all(content.as_bytes());
            let _ = out.flush();
            return Ok(Some("-".to_string()));
        }
        let p = resolve_cli_path(path)?;
        atomic_write_bytes(&p, content.as_bytes()).map_err(|e| format!("{path}: {e}"))?;
        return Ok(Some(clean_display_path(&p)));
    }
    if opts.format.is_some() {
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(content.as_bytes());
        let _ = out.flush();
        return Ok(Some("-".to_string()));
    }
    Ok(None)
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
    /// Use tree-aware structured 3-way semantic merge (JSON/YAML/XML/TOML) with `--merge`.
    pub semantic_merge: bool,
    /// Enable intra-line word-level auto-merge for non-overlapping 3-way line conflicts (`--word-merge`).
    pub word_merge: bool,
    /// Export native Word `.docx` tracked-changes redline report (`--docx-redline <out.docx>`).
    pub docx_redline: Option<String>,
    /// Use stateful `.cdsyncdb` deletion-tracking database during two-way sync (`--stateful-sync`).
    pub stateful_sync: bool,
    /// Compare and sync Windows RHSA file attributes (`--win-attrs`).
    pub win_attrs: bool,
    /// Cap folder sync copy throughput in bytes/second (`--max-bps <bytes_per_sec>`).
    pub max_bps: Option<u64>,
    /// Generate a folder checksum manifest (`--generate-manifest <sha256|md5|crc32>`).
    pub generate_manifest: Option<String>,
    /// Verify a folder against a checksum manifest file (`--verify-manifest <file>`).
    pub verify_manifest: Option<String>,
    /// Compare two SQLite database schemas and emit DDL diff / migration SQL (`--schema-diff`).
    pub schema_diff: bool,
    /// Generate or apply an IPS/BPS binary patch (`--binary-patch <ips|bps>`).
    pub binary_patch: Option<String>,
    /// Respect root and nested `.gitignore` files during folder compare and sync (`--respect-gitignore`).
    pub respect_gitignore: bool,
    /// Bidirectional folder sync conflict auto-resolution policy (`--sync-conflict <skip|keep-newer|keep-larger|rename-both>`).
    pub sync_conflict: Option<SyncConflictPolicy>,
    /// Compare structured configuration files across JSON, YAML, TOML, and INI formats (`--cross-format`).
    pub cross_format: bool,
    /// Compare two image folders and export a visual regression gallery HTML report (`--image-gallery <out.html>`).
    pub image_gallery: Option<String>,
    /// Compare structural metadata between two documents (`--doc-struct`).
    pub doc_struct: bool,
    /// Conflict resolution strategy for headless `--merge` (`markers|ours|theirs|fail`).
    pub conflict_policy: Option<String>,
    /// 1-based inclusive text column ranges to ignore (`--ignore-columns 1-23,80-100`).
    pub ignore_columns: Vec<(usize, usize)>,
    /// Folder alignment rewrite rules (`--alignment-override <left=>right>`, repeatable).
    pub alignment_overrides: Vec<AlignmentOverrideRule>,
    /// Flatten directory hierarchy during folder compare (`--ignore-folder-structure`).
    pub ignore_folder_structure: bool,
    /// Compare file extended attributes / NTFS ADS during folder compare (`--compare-xattr`).
    pub compare_xattr: bool,
    /// Ignore ±1 hour DST timestamp shifts during folder compare (`--ignore-dst`).
    pub ignore_dst_one_hour: bool,
    /// Timezone hour offset applied to left folder timestamps (`--tz-offset <hours>`, `-24..=24`).
    pub timezone_offset_hours: i32,
    /// Compute post-copy SHA-256 verification during folder sync (`--verify-copy`).
    pub verify_after_copy: bool,
    /// Sort table rows deterministically before diffing (`--sort-before-compare`).
    pub sort_before_compare: bool,
    /// Fixed column character widths for table compare (`--fixed-widths <w1,w2,...>`).
    pub fixed_widths: Vec<usize>,
    /// Export linked drill-down HTML report bundle for folder compare (`--linked-html <out.html>`).
    pub linked_html: Option<String>,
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
    "--format",
    "--linked-html",
    "--docx-redline",
    "--sync",
    "--merge",
    "--semantic-merge",
    "--word-merge",
    "--apply-patch",
    "--generate-manifest",
    "--verify-manifest",
    "--schema-diff",
    "--binary-patch",
    "--cross-format",
    "--image-gallery",
    "--doc-struct",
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

fn parse_ignore_columns(raw: &str) -> Result<Vec<(usize, usize)>, String> {
    let mut out = Vec::new();
    for part in split_list(raw) {
        if let Some((a_raw, b_raw)) = part.split_once('-') {
            let start = a_raw
                .trim()
                .parse::<usize>()
                .map_err(|_| format!("invalid --ignore-columns range '{part}'"))?;
            let end = b_raw
                .trim()
                .parse::<usize>()
                .map_err(|_| format!("invalid --ignore-columns range '{part}'"))?;
            if start == 0 || end < start {
                return Err(format!(
                    "invalid --ignore-columns range '{part}' (expected 1-based start-end with start <= end)"
                ));
            }
            out.push((start, end));
        } else {
            let col = part
                .trim()
                .parse::<usize>()
                .map_err(|_| format!("invalid --ignore-columns value '{part}'"))?;
            if col == 0 {
                return Err(format!(
                    "invalid --ignore-columns value '{part}' (columns are 1-based)"
                ));
            }
            out.push((col, col));
        }
    }
    if out.is_empty() {
        return Err("--ignore-columns requires at least one range (e.g. 1-23,80-100)".into());
    }
    Ok(out)
}

fn parse_alignment_override(raw: &str) -> Result<AlignmentOverrideRule, String> {
    let Some((left_raw, right_raw)) = raw.split_once("=>") else {
        return Err(format!(
            "invalid --alignment-override '{raw}' (expected <leftPattern>=><rightPattern>)"
        ));
    };
    let left_pattern = left_raw.trim().to_string();
    let right_pattern = right_raw.trim().to_string();
    if left_pattern.is_empty() || right_pattern.is_empty() {
        return Err(format!(
            "invalid --alignment-override '{raw}' (both left and right patterns are required)"
        ));
    }
    Ok(AlignmentOverrideRule {
        left_pattern,
        right_pattern,
        enabled: true,
    })
}

fn parse_tz_offset_hours(raw: &str) -> Result<i32, String> {
    let hours = raw
        .trim()
        .parse::<i32>()
        .map_err(|_| format!("invalid --tz-offset '{raw}' (expected integer hours -24..=24)"))?;
    if !(-24..=24).contains(&hours) {
        return Err(format!(
            "invalid --tz-offset '{raw}' (expected integer hours in -24..=24)"
        ));
    }
    Ok(hours)
}

fn parse_fixed_widths(raw: &str) -> Result<Vec<usize>, String> {
    let mut out = Vec::new();
    for part in split_list(raw) {
        let w = part
            .trim()
            .parse::<usize>()
            .map_err(|_| format!("invalid --fixed-widths value '{part}'"))?;
        if w == 0 {
            return Err(format!(
                "invalid --fixed-widths value '{part}' (widths must be positive integers)"
            ));
        }
        out.push(w);
    }
    if out.is_empty() {
        return Err("--fixed-widths requires at least one positive width (e.g. 10,20,15)".into());
    }
    Ok(out)
}

fn parse_sync_conflict_policy(raw: &str) -> Result<SyncConflictPolicy, String> {
    match raw.trim().to_ascii_lowercase().replace('_', "-").as_str() {
        "skip" => Ok(SyncConflictPolicy::Skip),
        "keep-newer" | "keepnewer" => Ok(SyncConflictPolicy::KeepNewer),
        "keep-larger" | "keeplarger" => Ok(SyncConflictPolicy::KeepLarger),
        "rename-both" | "renameboth" => Ok(SyncConflictPolicy::RenameBoth),
        other => Err(format!(
            "unsupported --sync-conflict '{other}' (expected skip|keep-newer|keep-larger|rename-both)"
        )),
    }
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
            "--semantic-merge" => opts.semantic_merge = true,
            "--word-merge" => opts.word_merge = true,
            "--docx-redline" => opts.docx_redline = Some(take_value("--docx-redline")?),
            "--stateful-sync" => opts.stateful_sync = true,
            "--win-attrs" => opts.win_attrs = true,
            "--max-bps" => {
                let raw_bps = take_value("--max-bps")?;
                let bps = raw_bps.trim().parse::<u64>().map_err(|_| {
                    format!("invalid --max-bps '{raw_bps}' (expected positive integer bytes/sec)")
                })?;
                if bps == 0 {
                    return Err("--max-bps must be greater than 0".into());
                }
                opts.max_bps = Some(bps);
            }
            "--generate-manifest" => {
                let algo = take_value("--generate-manifest")?;
                let norm = algo.trim().to_ascii_lowercase();
                if !matches!(norm.as_str(), "sha256" | "sha-256" | "md5" | "crc32" | "crc-32") {
                    return Err(format!(
                        "unsupported --generate-manifest algorithm '{algo}' (expected sha256|md5|crc32)"
                    ));
                }
                opts.generate_manifest = Some(norm);
            }
            "--verify-manifest" => opts.verify_manifest = Some(take_value("--verify-manifest")?),
            "--schema-diff" => opts.schema_diff = true,
            "--binary-patch" => {
                let fmt = take_value("--binary-patch")?;
                let norm = fmt.trim().to_ascii_lowercase();
                if norm != "ips" && norm != "bps" {
                    return Err(format!(
                        "unsupported --binary-patch format '{fmt}' (expected ips|bps)"
                    ));
                }
                opts.binary_patch = Some(norm);
            }
            "--respect-gitignore" => opts.respect_gitignore = true,
            "--sync-conflict" => {
                let raw_pol = take_value("--sync-conflict")?;
                opts.sync_conflict = Some(parse_sync_conflict_policy(&raw_pol)?);
            }
            "--cross-format" => opts.cross_format = true,
            "--image-gallery" => opts.image_gallery = Some(take_value("--image-gallery")?),
            "--doc-struct" => opts.doc_struct = true,
            "--conflict-policy" => opts.conflict_policy = Some(take_value("--conflict-policy")?),
            "--ignore-columns" => {
                let raw_cols = take_value("--ignore-columns")?;
                opts.ignore_columns.extend(parse_ignore_columns(&raw_cols)?);
            }
            "--alignment-override" => {
                let raw_ovr = take_value("--alignment-override")?;
                opts.alignment_overrides
                    .push(parse_alignment_override(&raw_ovr)?);
            }
            "--ignore-folder-structure" => opts.ignore_folder_structure = true,
            "--compare-xattr" => opts.compare_xattr = true,
            "--ignore-dst" => opts.ignore_dst_one_hour = true,
            "--tz-offset" => {
                let raw_tz = take_value("--tz-offset")?;
                opts.timezone_offset_hours = parse_tz_offset_hours(&raw_tz)?;
            }
            "--verify-copy" => opts.verify_after_copy = true,
            "--sort-before-compare" => opts.sort_before_compare = true,
            "--fixed-widths" => {
                let raw_fw = take_value("--fixed-widths")?;
                opts.fixed_widths.extend(parse_fixed_widths(&raw_fw)?);
            }
            "--linked-html" => opts.linked_html = Some(take_value("--linked-html")?),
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
            "ignore-strings" => rules.text.ignore_strings = true,
            "ignore-keywords" => rules.text.ignore_keywords = true,
            "ignore-identifiers" => rules.text.ignore_identifiers = true,
            "patience" => rules.text.algorithm = DiffAlgorithmKind::Patience,
            "histogram" => rules.text.algorithm = DiffAlgorithmKind::Histogram,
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
    left_label: &str,
    right_label: &str,
    rules: &Rules,
    format: Option<ReportFormat>,
    pdf_password: Option<&str>,
    is_document: bool,
    rich_doc: bool,
    enable_ocr: bool,
    docx_redline_out: Option<&Path>,
) -> Result<CompareRunOutput, String> {
    if is_document
        && document_format_of_path(left).is_none()
        && document_format_of_path(right).is_none()
        && !(enable_ocr && (is_ocr_image_path(left) || is_ocr_image_path(right)))
    {
        return Err(
            "--kind document requires at least one office/PDF/OFD/EPUB document (.docx/.doc/.odt/.rtf/.pptx/.ppt/.odp/.pdf/.ofd/.epub)"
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
    let mut diff_opts = rules.text.clone();
    if docx_redline_out.is_some() {
        diff_opts.compute_inline = true;
    }
    let diff = diff_texts(&l, &r, &diff_opts);
    if let Some(docx_path) = docx_redline_out {
        let paragraphs = crate::commands::diff_result_to_docx_redline_paragraphs(&diff);
        let title = format!("ClearDiff Redline: {left_label} -> {right_label}");
        export_docx_redline_file(
            &clean_display_path(docx_path),
            &title,
            "ClearDiff",
            &paragraphs,
            &[],
        )
        .map_err(|e| e.to_string())?;
    }
    let s = &diff.stats;
    let identical = s.changed_lines + s.left_only_lines + s.right_only_lines == 0;
    let title_kind = if is_document { "Document" } else { "Text" };
    let rule_prefix = if is_document {
        "cleardiff.document"
    } else {
        "cleardiff.text"
    };
    let summary = format!(
        "{} hunk(s): {} changed, {} left-only, {} right-only, {} same line(s)",
        s.total_hunks, s.changed_lines, s.left_only_lines, s.right_only_lines, s.same_lines
    );
    let mut findings = Vec::new();
    if format.is_some_and(ReportFormat::is_structured) {
        for h in diff.hunks.iter().take(MAX_STRUCTURED_FINDINGS) {
            if matches!(h.kind, DiffRowKind::Equal | DiffRowKind::Unimportant) {
                continue;
            }
            let kind_str = match h.kind {
                DiffRowKind::Changed => "changed",
                DiffRowKind::LeftOnly => "leftOnly",
                DiffRowKind::RightOnly => "rightOnly",
                DiffRowKind::Equal => "equal",
                DiffRowKind::Unimportant => "unimportant",
            };
            findings.push(CliFinding {
                rule_id: format!("{rule_prefix}.{kind_str}"),
                level: "warning".into(),
                path: right_label.to_string(),
                line: Some(h.right_start_line.max(1)),
                message: format!(
                    "Hunk #{} ({kind_str}): left L{}+{} vs right L{}+{}",
                    h.id + 1,
                    h.left_start_line,
                    h.left_line_count,
                    h.right_start_line,
                    h.right_line_count
                ),
            });
        }
    }
    let report = match format {
        None | Some(ReportFormat::Json | ReportFormat::Junit | ReportFormat::Sarif) => None,
        Some(ReportFormat::Html) => Some(export_text_diff_html(
            &format!("ClearDiff {title_kind} Report: {left_label} ⇄ {right_label}"),
            left_label,
            right_label,
            &diff,
        )),
        Some(ReportFormat::Redline) => Some(export_document_redline_html_localized(
            left_label,
            right_label,
            &diff,
            "en",
        )),
        Some(ReportFormat::Patch) => Some(export_unified_patch(left_label, right_label, &l, &r, 3)),
        Some(ReportFormat::Csv) => {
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
            Some(out)
        }
    };
    Ok(CompareRunOutput {
        identical,
        summary,
        report,
        findings,
    })
}

fn folder_status_label(status: FolderDiffStatus) -> &'static str {
    match status {
        FolderDiffStatus::Same => "same",
        FolderDiffStatus::Diff => "diff",
        FolderDiffStatus::LeftNewer => "leftNewer",
        FolderDiffStatus::RightNewer => "rightNewer",
        FolderDiffStatus::LeftOrphan => "leftOrphan",
        FolderDiffStatus::RightOrphan => "rightOrphan",
        FolderDiffStatus::Renamed => "renamed",
        FolderDiffStatus::Error => "error",
    }
}

fn format_folder_compare_outcome(
    left_label: &str,
    right_label: &str,
    result: &FolderCompareResult,
    format: Option<ReportFormat>,
) -> CompareRunOutput {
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
    let mut findings = Vec::new();
    if format.is_some_and(ReportFormat::is_structured) {
        for e in result
            .entries
            .iter()
            .filter(|e| !e.is_dir && e.status != FolderDiffStatus::Same)
            .take(MAX_STRUCTURED_FINDINGS)
        {
            let st_label = folder_status_label(e.status);
            let level = if e.status == FolderDiffStatus::Error {
                "error"
            } else {
                "warning"
            };
            let msg = match e.detail.as_deref() {
                Some(d) if !d.trim().is_empty() => format!("{st_label}: {d}"),
                _ => format!("Folder entry differs ({st_label}): {}", e.rel_path),
            };
            findings.push(CliFinding {
                rule_id: format!("cleardiff.folder.{st_label}"),
                level: level.into(),
                path: e.rel_path.clone(),
                line: None,
                message: msg,
            });
        }
    }
    let report = match format {
        None
        | Some(ReportFormat::Redline | ReportFormat::Json | ReportFormat::Junit | ReportFormat::Sarif) => {
            None
        }
        Some(ReportFormat::Html) => Some(export_folder_diff_html(
            &format!("ClearDiff Folder Report: {left_label} ⇄ {right_label}"),
            result,
        )),
        Some(ReportFormat::Csv) => Some(export_folder_diff_csv(result)),
        Some(ReportFormat::Patch) => {
            let mut out = String::new();
            let load_patch_side = |meta: &Option<cleardiff_fs::SideFileMeta>| -> Option<String> {
                let Some(m) = meta.as_ref() else {
                    return Some(String::new());
                };
                if m.is_archive_entry || is_remote_uri(&m.full_path) {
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
    CompareRunOutput {
        identical,
        summary,
        report,
        findings,
    }
}

fn build_folder_compare_options(
    rules: &Rules,
    opts_cli: &CliOptions,
) -> FolderCompareOptions {
    let mut opts = FolderCompareOptions {
        text_rules: rules.text.clone(),
        alignment_overrides: opts_cli.alignment_overrides.clone(),
        ignore_folder_structure: opts_cli.ignore_folder_structure,
        compare_extended_attrs: opts_cli.compare_xattr,
        compare_win_attributes: opts_cli.win_attrs,
        ignore_dst_one_hour: opts_cli.ignore_dst_one_hour,
        timezone_offset_hours: opts_cli.timezone_offset_hours,
        respect_gitignore: opts_cli.respect_gitignore,
        ..Default::default()
    };
    if let Some(c) = rules.criteria {
        opts.criteria = c;
    }
    if !opts_cli.include.is_empty() {
        opts.include_masks = opts_cli.include.clone();
    }
    if !opts_cli.exclude.is_empty() {
        opts.exclude_masks.extend(opts_cli.exclude.iter().cloned());
    }
    opts
}

fn run_folder(
    left: &Path,
    right: &Path,
    rules: &Rules,
    cli_opts: &CliOptions,
    format: Option<ReportFormat>,
) -> Result<(CompareRunOutput, FolderCompareResult), String> {
    let opts = build_folder_compare_options(rules, cli_opts);
    let result = compare_folders(left, right, &opts).map_err(|e| e.to_string())?;
    let outcome = format_folder_compare_outcome(&display(left), &display(right), &result, format);
    Ok((outcome, result))
}

fn is_binary_spreadsheet(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .is_some_and(|e| matches!(e.as_str(), "xlsx" | "xls" | "xlsm" | "xlsb" | "ods"))
}

#[allow(clippy::too_many_arguments)]
fn run_table(
    left: &Path,
    right: &Path,
    left_label: &str,
    right_label: &str,
    rules: &Rules,
    sort_before_compare: bool,
    fixed_widths: &[usize],
    format: Option<ReportFormat>,
) -> Result<CompareRunOutput, String> {
    let opts = TableCompareOptions {
        ignore_case: rules.text.ignore_case,
        ignore_whitespace: rules.text.whitespace != WhitespaceRule::Exact,
        numeric_tolerance: rules.tolerance,
        key_columns: rules.key_columns.clone(),
        sort_before_compare,
        fixed_widths: fixed_widths.to_vec(),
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
    let mut findings = Vec::new();
    if format.is_some_and(ReportFormat::is_structured) {
        for row in result
            .rows
            .iter()
            .filter(|r| r.status != cleardiff_table::TableRowStatus::Same)
            .take(MAX_STRUCTURED_FINDINGS)
        {
            let status_str = match row.status {
                cleardiff_table::TableRowStatus::Same => "same",
                cleardiff_table::TableRowStatus::Diff => "diff",
                cleardiff_table::TableRowStatus::LeftOnly => "leftOnly",
                cleardiff_table::TableRowStatus::RightOnly => "rightOnly",
            };
            findings.push(CliFinding {
                rule_id: format!("cleardiff.table.{status_str}"),
                level: "warning".into(),
                path: right_label.to_string(),
                line: row.right_row_no.or(row.left_row_no),
                message: format!(
                    "Row {} ({status_str}) differs",
                    row.right_row_no
                        .or(row.left_row_no)
                        .unwrap_or(row.row_index + 1)
                ),
            });
        }
    }
    let report = match format {
        None | Some(ReportFormat::Json | ReportFormat::Junit | ReportFormat::Sarif) => None,
        Some(ReportFormat::Redline) => {
            return Err("--format redline is only supported for text and document comparisons".into());
        }
        Some(ReportFormat::Csv) => Some(export_table_diff_csv(&result, true)),
        Some(ReportFormat::Html) => {
            Some(export_table_diff_html(&result, left_label, right_label, true))
        }
        Some(ReportFormat::Patch) => {
            if is_binary_spreadsheet(left) || is_binary_spreadsheet(right) {
                return Err(
                    "table compare cannot produce a .patch report for binary spreadsheets (.xlsx/.xls/.xlsb/.ods); use .html, .csv, .json, .xml, or .sarif".into(),
                );
            }
            let l = read_text(left)?;
            let r = read_text(right)?;
            Some(export_unified_patch(left_label, right_label, &l, &r, 3))
        }
    };
    Ok(CompareRunOutput {
        identical,
        summary,
        report,
        findings,
    })
}

fn run_hex(
    left: &Path,
    right: &Path,
    left_label: &str,
    right_label: &str,
    format: Option<ReportFormat>,
) -> Result<CompareRunOutput, String> {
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
    let mut findings = Vec::new();
    if format.is_some_and(ReportFormat::is_structured) {
        for r in s.diff_ranges.iter().take(MAX_STRUCTURED_FINDINGS) {
            findings.push(CliFinding {
                rule_id: "cleardiff.hex.diff".into(),
                level: "warning".into(),
                path: right_label.to_string(),
                line: None,
                message: format!(
                    "Binary difference at offset 0x{:08X} ({} byte(s))",
                    r.start_offset, r.length
                ),
            });
        }
    }
    let report = match format {
        None | Some(ReportFormat::Json | ReportFormat::Junit | ReportFormat::Sarif) => None,
        Some(ReportFormat::Redline) => {
            return Err("--format redline is only supported for text and document comparisons".into());
        }
        Some(ReportFormat::Csv) => {
            let mut out = csv_row(&["offset_hex".into(), "offset".into(), "length".into()]);
            for r in &rows {
                out.push_str(&csv_row(r));
            }
            Some(out)
        }
        Some(ReportFormat::Html) => Some(simple_html(
            &format!("ClearDiff Hex Report: {left_label} ⇄ {right_label}"),
            &summary,
            &["Offset (hex)", "Offset", "Length"],
            &rows,
        )),
        Some(ReportFormat::Patch) => {
            let mut out = format!("--- {left_label}\n+++ {right_label}\n");
            if identical {
                return Ok(CompareRunOutput {
                    identical,
                    summary,
                    report: Some(String::new()),
                    findings,
                });
            }
            let _ = writeln!(out, "Binary files differ: {summary}");
            for r in &rows {
                let _ = writeln!(out, "@ {} +{}", r[0], r[2]);
            }
            Some(out)
        }
    };
    Ok(CompareRunOutput {
        identical,
        summary,
        report,
        findings,
    })
}

fn run_picture(
    left: &Path,
    right: &Path,
    left_label: &str,
    right_label: &str,
    rules: &Rules,
    format: Option<ReportFormat>,
) -> Result<CompareRunOutput, String> {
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
    let mut findings = Vec::new();
    if format.is_some_and(ReportFormat::is_structured) && !identical {
        findings.push(CliFinding {
            rule_id: "cleardiff.picture.diff".into(),
            level: "warning".into(),
            path: right_label.to_string(),
            line: None,
            message: summary.clone(),
        });
    }
    let report = match format {
        None | Some(ReportFormat::Json | ReportFormat::Junit | ReportFormat::Sarif) => None,
        Some(ReportFormat::Redline) => {
            return Err("--format redline is only supported for text and document comparisons".into());
        }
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
                left_label.to_string(),
                right_label.to_string(),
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
            let metadata = compare_image_metadata(left, right).ok();
            Some(export_image_diff_html_localized(
                &res,
                metadata.as_ref(),
                "en",
            ))
        }
        Some(ReportFormat::Patch) => {
            return Err(
                "picture compare cannot produce a .patch report (use .html, .csv, .json, .xml, or .sarif)".into(),
            )
        }
    };
    Ok(CompareRunOutput {
        identical,
        summary,
        report,
        findings,
    })
}

fn run_git(
    repo: &Path,
    refs: &str,
    right_ref_arg: Option<&str>,
    format: Option<ReportFormat>,
) -> Result<CompareRunOutput, String> {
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
    let mut findings = Vec::new();
    if format.is_some_and(ReportFormat::is_structured) {
        for f in result.files.iter().take(MAX_STRUCTURED_FINDINGS) {
            let status = serde_json::to_value(f.status)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_else(|| "modified".into());
            findings.push(CliFinding {
                rule_id: format!("cleardiff.git.{status}"),
                level: "warning".into(),
                path: f.path.clone(),
                line: None,
                message: format!("{status}: +{} / -{}", f.additions, f.deletions),
            });
        }
    }
    let report = match format {
        None | Some(ReportFormat::Json | ReportFormat::Junit | ReportFormat::Sarif) => None,
        Some(ReportFormat::Redline) => {
            return Err("--format redline is only supported for text and document comparisons".into());
        }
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
    Ok(CompareRunOutput {
        identical,
        summary,
        report,
        findings,
    })
}

fn reg_diff_status_label(status: RegDiffStatus) -> &'static str {
    match status {
        RegDiffStatus::Equal => "equal",
        RegDiffStatus::Modified => "modified",
        RegDiffStatus::LeftOnly => "leftOnly",
        RegDiffStatus::RightOnly => "rightOnly",
    }
}

fn run_registry(
    left_source: &str,
    right_source: &str,
    left_label: &str,
    right_label: &str,
    format: Option<ReportFormat>,
) -> Result<CompareRunOutput, String> {
    let res = compare_registry_sources(left_source, right_source, 4).map_err(|e| e.to_string())?;
    let identical = res.modified_values + res.left_only_values + res.right_only_values == 0;
    let summary = format!(
        "{} key(s) ({} differing): {} equal, {} modified, {} left-only, {} right-only value(s)",
        res.total_keys,
        res.diff_keys,
        res.equal_values,
        res.modified_values,
        res.left_only_values,
        res.right_only_values
    );
    let mut findings = Vec::new();
    if format.is_some_and(ReportFormat::is_structured) {
        for row in res
            .rows
            .iter()
            .filter(|r| r.status != RegDiffStatus::Equal)
            .take(MAX_STRUCTURED_FINDINGS)
        {
            let st = reg_diff_status_label(row.status);
            let l_disp = row
                .left
                .as_ref()
                .map(|v| format!("{}:{}", v.value_type.reg_type_name(), v.data_display))
                .unwrap_or_else(|| "-".into());
            let r_disp = row
                .right
                .as_ref()
                .map(|v| format!("{}:{}", v.value_type.reg_type_name(), v.data_display))
                .unwrap_or_else(|| "-".into());
            findings.push(CliFinding {
                rule_id: format!("cleardiff.registry.{st}"),
                level: "warning".into(),
                path: row.key_path.clone(),
                line: None,
                message: format!("\"{}\" ({st}): {l_disp} -> {r_disp}", row.value_name),
            });
        }
    }
    let diff_rows: Vec<Vec<String>> = res
        .rows
        .iter()
        .filter(|r| r.status != RegDiffStatus::Equal)
        .map(|row| {
            let l_type = row
                .left
                .as_ref()
                .map(|v| v.value_type.reg_type_name().to_string())
                .unwrap_or_default();
            let l_data = row
                .left
                .as_ref()
                .map(|v| v.data_display.clone())
                .unwrap_or_default();
            let r_type = row
                .right
                .as_ref()
                .map(|v| v.value_type.reg_type_name().to_string())
                .unwrap_or_default();
            let r_data = row
                .right
                .as_ref()
                .map(|v| v.data_display.clone())
                .unwrap_or_default();
            vec![
                reg_diff_status_label(row.status).into(),
                row.key_path.clone(),
                row.value_name.clone(),
                if l_type.is_empty() {
                    String::new()
                } else {
                    format!("{l_type}: {l_data}")
                },
                if r_type.is_empty() {
                    String::new()
                } else {
                    format!("{r_type}: {r_data}")
                },
            ]
        })
        .collect();
    let report = match format {
        None | Some(ReportFormat::Json | ReportFormat::Junit | ReportFormat::Sarif) => None,
        Some(ReportFormat::Redline) => {
            return Err("--format redline is only supported for text and document comparisons".into());
        }
        Some(ReportFormat::Html) => Some(simple_html(
            &format!("ClearDiff Registry Report: {left_label} ⇄ {right_label}"),
            &summary,
            &["Status", "Key Path", "Value Name", "Left", "Right"],
            &diff_rows,
        )),
        Some(ReportFormat::Csv) => {
            let mut out = csv_row(&[
                "status".into(),
                "key_path".into(),
                "value_name".into(),
                "left_type".into(),
                "left_data".into(),
                "right_type".into(),
                "right_data".into(),
            ]);
            for row in res.rows.iter().filter(|r| r.status != RegDiffStatus::Equal) {
                out.push_str(&csv_row(&[
                    reg_diff_status_label(row.status).into(),
                    row.key_path.clone(),
                    row.value_name.clone(),
                    row.left
                        .as_ref()
                        .map(|v| v.value_type.reg_type_name().into())
                        .unwrap_or_default(),
                    row.left
                        .as_ref()
                        .map(|v| v.data_display.clone())
                        .unwrap_or_default(),
                    row.right
                        .as_ref()
                        .map(|v| v.value_type.reg_type_name().into())
                        .unwrap_or_default(),
                    row.right
                        .as_ref()
                        .map(|v| v.data_display.clone())
                        .unwrap_or_default(),
                ]));
            }
            Some(out)
        }
        Some(ReportFormat::Patch) => {
            let mut out = format!(
                "# ClearDiff Registry Diff\n# Left:  {left_label}\n# Right: {right_label}\n# Summary: {summary}\n"
            );
            for row in &diff_rows {
                let _ = writeln!(
                    out,
                    "[{}] [{}] \"{}\" | {} -> {}",
                    row[0], row[1], row[2], row[3], row[4]
                );
            }
            Some(out)
        }
    };
    Ok(CompareRunOutput {
        identical,
        summary,
        report,
        findings,
    })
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

/// Executes headless folder synchronization (`--sync <preset> [--dry-run] <leftDir> <rightDir>`),
/// supporting both local directories and saved `remote://<profile_id>/<subpath>` URIs.
pub fn run_headless_sync(opts: &CliOptions) -> Result<HeadlessOutcome, String> {
    if opts.positional.len() < 2 {
        return Err("--sync expects <leftDir> <rightDir>".into());
    }
    let preset_raw = opts.sync_preset.as_deref().unwrap_or("update-lr");
    let preset = parse_sync_preset(preset_raw)?;
    let mut rules = parse_rules(&opts.rules)?;
    if !opts.ignore_columns.is_empty() {
        rules.text.ignore_columns.extend(opts.ignore_columns.iter().copied());
    }
    let cmp_opts = build_folder_compare_options(&rules, opts);
    let left_raw = &opts.positional[0];
    let right_raw = &opts.positional[1];
    let policy = load_enterprise_policy();
    let perm = opts.permanent_delete && !policy.disable_permanent_delete;

    if is_remote_uri(left_raw) || is_remote_uri(right_raw) {
        let (ws, portable) = default_cli_workspace_info();
        let left_src = resolve_cli_side_source(left_raw, &ws, portable, &policy)?;
        let right_src = resolve_cli_side_source(right_raw, &ws, portable, &policy)?;
        let cmp = compare_sides_with_remote_cancellable(
            left_src.clone(),
            right_src.clone(),
            &cmp_opts,
            None,
            None,
        )?;
        let plan = plan_remote_folder_sync(&cmp, preset);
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
        if policy.disable_permanent_delete {
            let left_remote = is_remote_uri(left_raw);
            let right_remote = is_remote_uri(right_raw);
            let has_remote_delete = plan.items.iter().any(|item| {
                item.enabled
                    && ((left_remote && item.action == SyncActionKind::DeleteLeft)
                        || (right_remote && item.action == SyncActionKind::DeleteRight))
            });
            if has_remote_delete {
                return Err(
                    "enterprise policy blocks permanent/remote deletion during --sync".into(),
                );
            }
        }
        let remote_opts = RemoteFolderSyncOptions {
            preset,
            dry_run: false,
            backup_dir: None,
            permanent_delete: perm,
            preserve_mtime: true,
        };
        let exec = execute_remote_folder_sync(
            &left_src,
            &right_src,
            &plan.items,
            &remote_opts,
            None,
            None,
        )?;
        if !exec.errors.is_empty() {
            return Err(format!(
                "remote sync completed with errors: {}",
                exec.errors.join("; ")
            ));
        }
        let summary = format!(
            "[sync-remote] copied {} file(s) ({} bytes), deleted {} item(s), skipped {}, conflicts {}",
            exec.copied_files,
            exec.bytes_transferred,
            exec.deleted_items,
            exec.skipped_items,
            plan.conflict_count
        );
        return Ok(HeadlessOutcome {
            identical: plan.conflict_count == 0,
            summary,
            report: None,
        });
    }

    let left = resolve_cli_path(left_raw)?;
    let right = resolve_cli_path(right_raw)?;
    if !left.is_dir() || !right.is_dir() {
        return Err("--sync requires two existing directory paths".into());
    }
    let cmp = compare_folders(&left, &right, &cmp_opts).map_err(|e| e.to_string())?;
    let use_stateful = opts.stateful_sync && preset == SyncPreset::TwoWayUpdate;
    let state_dir = default_cli_workspace_dir().join("sync-state");
    let db_path = default_sync_state_db_path(&state_dir, &display(&left), &display(&right));
    let plan = if use_stateful {
        let prev_db = load_sync_state_db(&db_path).map_err(|e| e.to_string())?;
        plan_stateful_two_way_sync(&cmp, prev_db.as_ref())
    } else {
        plan_folder_sync(&cmp, preset)
    };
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
    let conflict_policy = opts.sync_conflict.unwrap_or_default();
    let sync_opts = SyncOptions {
        permanent_delete: perm,
        backup_dir: None,
        sync_permissions: false,
        verify_after_copy: opts.verify_after_copy,
        max_bytes_per_sec: opts.max_bps,
        max_parallel_jobs: None,
        sync_win_attributes: opts.win_attrs,
        conflict_policy,
    };
    let exec = execute_folder_sync_with_config(&left, &right, &plan.items, &sync_opts)
        .map_err(|e| e.to_string())?;
    if !exec.errors.is_empty() || exec.verification_failures > 0 {
        let mut reasons = exec.errors.clone();
        if exec.verification_failures > 0 {
            reasons.push(format!(
                "{} file(s) failed post-copy SHA-256 verification",
                exec.verification_failures
            ));
        }
        return Err(format!(
            "sync completed with errors: {}",
            reasons.join("; ")
        ));
    }
    if use_stateful {
        let post_cmp = compare_folders(&left, &right, &cmp_opts).map_err(|e| e.to_string())?;
        let new_db = build_sync_state_db_from_compare(&post_cmp);
        let _ = std::fs::create_dir_all(&state_dir);
        save_sync_state_db(&db_path, &new_db).map_err(|e| e.to_string())?;
    }
    let verify_suffix = if opts.verify_after_copy {
        format!(", verified {}", exec.verified_files)
    } else {
        String::new()
    };
    let conflict_suffix = if exec.conflict_copies_created > 0 {
        format!(", conflict_copies {}", exec.conflict_copies_created)
    } else {
        String::new()
    };
    let stateful_suffix = if use_stateful { ", stateful=true" } else { "" };
    let summary = format!(
        "[sync] copied {} file(s) ({} bytes), deleted {} item(s), skipped {}, conflicts {}{conflict_suffix}{verify_suffix}{stateful_suffix}",
        exec.copied_files,
        exec.bytes_transferred,
        exec.deleted_items,
        exec.skipped_items,
        plan.conflict_count
    );
    Ok(HeadlessOutcome {
        identical: plan.conflict_count == 0 || conflict_policy != SyncConflictPolicy::Skip,
        summary,
        report: None,
    })
}

fn resolve_conflict_markers(text: &str, take_left: bool) -> String {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum State {
        Normal,
        InLeft,
        InRight,
    }
    let mut state = State::Normal;
    let mut out: Vec<&str> = Vec::new();
    for line in text.split('\n') {
        let trimmed = line.trim_end_matches('\r');
        match state {
            State::Normal => {
                if trimmed.starts_with("<<<<<<< ") {
                    state = State::InLeft;
                } else {
                    out.push(line);
                }
            }
            State::InLeft => {
                if trimmed == "=======" {
                    state = State::InRight;
                } else if take_left {
                    out.push(line);
                }
            }
            State::InRight => {
                if trimmed.starts_with(">>>>>>> ") {
                    state = State::Normal;
                } else if !take_left {
                    out.push(line);
                }
            }
        }
    }
    out.join("\n")
}

/// Executes headless 3-way merge for either text files or directories
/// (`--merge [--semantic-merge] <left> <base> <right> --output <out> [--conflict-policy markers|ours|theirs|fail]`).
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
        let mut rules = parse_rules(&opts.rules)?;
        if !opts.ignore_columns.is_empty() {
            rules.text.ignore_columns.extend(opts.ignore_columns.iter().copied());
        }
        let cmp_opts = build_folder_compare_options(&rules, opts);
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

    // 3-way text file merge (structured semantic AST merge when --semantic-merge is enabled)
    let l_txt = read_text(&left)?;
    let b_txt = read_text(&base)?;
    let r_txt = read_text(&right)?;
    if opts.semantic_merge {
        let hint = display(&left);
        let res = merge_three_way_structured(
            &l_txt,
            &b_txt,
            &r_txt,
            StructuredFormat::Auto,
            Some(&hint),
        )
        .map_err(|e| e.to_string())?;
        if policy_mode == "fail" && res.conflict_count > 0 {
            return Err(format!(
                "semantic merge aborted: {} conflict(s) found",
                res.conflict_count
            ));
        }
        let final_text = if res.conflict_count > 0 && policy_mode == "ours" {
            resolve_conflict_markers(&res.merged_text, true)
        } else if res.conflict_count > 0 && policy_mode == "theirs" {
            resolve_conflict_markers(&res.merged_text, false)
        } else {
            res.merged_text
        };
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
        let clean = res.conflict_count == 0 || matches!(policy_mode.as_str(), "ours" | "theirs");
        return Ok(HeadlessOutcome {
            identical: clean,
            summary: format!(
                "[merge-semantic] format={}, structured={}, auto-merged={}, conflicts={} (policy={policy_mode})",
                res.format,
                res.used_structured_engine,
                res.auto_merged_paths,
                res.conflict_count
            ),
            report: Some(if out_raw == "-" {
                "-".into()
            } else {
                display(&out)
            }),
        });
    }
    let merge_opts = MergeOptions {
        auto_resolve_word_level: opts.word_merge,
        ..Default::default()
    };
    let merged = merge_three_way_with_options(&l_txt, &b_txt, &r_txt, &merge_opts);
    let word_auto_merged = merged.hunks.iter().filter(|h| h.word_auto_merged).count();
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
    let word_suffix = if opts.word_merge {
        format!(", word-auto-merged={word_auto_merged}")
    } else {
        String::new()
    };
    Ok(HeadlessOutcome {
        identical: clean,
        summary: format!(
            "[merge-text] {} hunk(s), {} conflict(s){word_suffix} (policy={policy_mode})",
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

fn directory_patch_action_label(action: DirectoryPatchAction) -> &'static str {
    match action {
        DirectoryPatchAction::Create => "create",
        DirectoryPatchAction::Modify => "modify",
        DirectoryPatchAction::Delete => "delete",
        DirectoryPatchAction::Rename => "rename",
    }
}

/// Executes headless unified patch application (`--apply-patch <patchFile> <targetFile|targetDir>`).
/// When `<target>` is a directory, runs atomic multi-file directory batch patching with full
/// `--dry-run`, `--reverse`, and `--format json|junit|sarif` support.
pub fn run_headless_patch(opts: &CliOptions) -> Result<HeadlessOutcome, String> {
    if opts.positional.len() < 2 {
        return Err("--apply-patch expects <patchFile> <targetFile|targetDir>".into());
    }
    let patch_path = resolve_cli_path(&opts.positional[0])?;
    let target_path = resolve_cli_path(&opts.positional[1])?;
    let patch_raw = read_text(&patch_path)?;
    let format = resolve_report_format(opts)?;

    if target_path.is_dir() {
        let res = apply_patch_to_directory(&target_path, &patch_raw, opts.dry_run, opts.reverse)
            .map_err(|e| e.to_string())?;
        let summary = format!(
            "[apply-patch-dir] {}/{} file(s) succeeded, {} failed (dryRun={}, reverse={}, applied={}, rolledBack={})",
            res.files_succeeded,
            res.files_total,
            res.files_failed,
            res.dry_run,
            res.reverse,
            res.applied,
            res.rolled_back
        );
        let mut written = None;
        if let Some(fmt) = format.filter(|f| f.is_structured()) {
            let findings: Vec<CliFinding> = res
                .files
                .iter()
                .filter(|f| !f.clean || f.rejected_hunks > 0)
                .map(|f| {
                    let act = directory_patch_action_label(f.action);
                    CliFinding {
                        rule_id: format!("cleardiff.patch.{act}"),
                        level: "error".into(),
                        path: f.path.clone(),
                        line: None,
                        message: f.message.clone().unwrap_or_else(|| {
                            format!(
                                "Patch failed on {} ({act}): {} applied, {} rejected",
                                f.path, f.applied_hunks, f.rejected_hunks
                            )
                        }),
                    }
                })
                .collect();
            let structured = CliStructuredSummary {
                tool: "ClearDiff".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                kind: "patch".into(),
                left: display(&patch_path),
                right: display(&target_path),
                identical: res.clean,
                summary: summary.clone(),
                finding_count: findings.len(),
                findings,
            };
            let body = render_structured_report(fmt, &structured)?;
            written = write_cli_report_output(opts, &body)?;
        }
        return Ok(HeadlessOutcome {
            identical: res.clean,
            summary,
            report: written,
        });
    }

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
    let summary = format!(
        "[apply-patch] {}/{} hunk(s) applied, {} rejected (max offset={}, max fuzz={})",
        res.applied_hunks.len(),
        res.total_hunks,
        res.rejected_hunks.len(),
        res.max_offset,
        res.max_fuzz
    );
    let mut report_out = opts.output.clone();
    if let Some(fmt) = format.filter(|f| f.is_structured()) {
        let findings: Vec<CliFinding> = res
            .rejected_hunks
            .iter()
            .map(|rj| CliFinding {
                rule_id: "cleardiff.patch.rejected".into(),
                level: "error".into(),
                path: display(&target_path),
                line: Some(rj.old_start.max(1)),
                message: format!("Hunk #{} rejected: {}", rj.index + 1, rj.message),
            })
            .collect();
        let structured = CliStructuredSummary {
            tool: "ClearDiff".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            kind: "patch".into(),
            left: display(&patch_path),
            right: display(&target_path),
            identical: res.clean,
            summary: summary.clone(),
            finding_count: findings.len(),
            findings,
        };
        let body = render_structured_report(fmt, &structured)?;
        report_out = write_cli_report_output(opts, &body)?;
    }
    Ok(HeadlessOutcome {
        identical: res.clean,
        summary,
        report: report_out,
    })
}

fn default_cli_workspace_info() -> (PathBuf, bool) {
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
    crate::resolve_workspace_dir_for_exe(exe.as_deref(), &fallback, cfg!(target_os = "macos"))
}

fn default_cli_workspace_dir() -> PathBuf {
    default_cli_workspace_info().0
}

fn resolve_cli_side_source(
    raw: &str,
    workspace_dir: &Path,
    portable: bool,
    policy: &EffectivePolicyDto,
) -> Result<SideSource, String> {
    if is_remote_uri(raw) {
        let (profile, secret, sub_path) =
            crate::remote_store::resolve_remote_uri(workspace_dir, portable, raw)?;
        if policy.disable_cloud_drives && profile.protocol.is_cloud() {
            return Err(format!(
                "enterprise policy blocks cloud drive connector ({})",
                profile.protocol.label()
            ));
        }
        Ok(SideSource::Remote {
            profile,
            secret,
            sub_path,
        })
    } else {
        let p = resolve_cli_path(raw)?;
        if !p.exists() {
            return Err(format!("path not found: {raw}"));
        }
        Ok(SideSource::Local(p))
    }
}

struct CliTempMaterialized {
    path: PathBuf,
    temp_to_delete: Option<PathBuf>,
}

impl CliTempMaterialized {
    fn as_path(&self) -> &Path {
        &self.path
    }
}

impl Drop for CliTempMaterialized {
    fn drop(&mut self) {
        if let Some(ref p) = self.temp_to_delete {
            let _ = std::fs::remove_file(p);
        }
    }
}

fn materialize_cli_side(
    raw: &str,
    workspace_dir: &Path,
    portable: bool,
    policy: &EffectivePolicyDto,
) -> Result<CliTempMaterialized, String> {
    if is_remote_uri(raw) {
        let (profile, secret, sub_path) =
            crate::remote_store::resolve_remote_uri(workspace_dir, portable, raw)?;
        if policy.disable_cloud_drives && profile.protocol.is_cloud() {
            return Err(format!(
                "enterprise policy blocks cloud drive connector ({})",
                profile.protocol.label()
            ));
        }
        let bytes = read_remote_file(&profile, &secret, &sub_path)?;
        if bytes.len() as u64 > MAX_REMOTE_FILE_BYTES {
            return Err("remote file exceeds 64 MB limit".into());
        }
        let ext = Path::new(&sub_path)
            .extension()
            .and_then(|e| e.to_str())
            .filter(|e| e.len() <= 12 && e.chars().all(|c| c.is_ascii_alphanumeric()))
            .unwrap_or("bin");
        let tmp_dir = crate::shell_integration::shell_ipc_dir().join("cli-remote");
        let _ = std::fs::create_dir_all(&tmp_dir);
        let tmp_path = tmp_dir.join(format!("cd-cli-{}.{ext}", uuid::Uuid::new_v4()));
        #[cfg(unix)]
        let mut file = {
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&tmp_path)
                .map_err(|e| e.to_string())?
        };
        #[cfg(not(unix))]
        let mut file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp_path)
            .map_err(|e| e.to_string())?;
        if let Err(e) = file.write_all(&bytes) {
            drop(file);
            let _ = std::fs::remove_file(&tmp_path);
            return Err(e.to_string());
        }
        drop(file);
        return Ok(CliTempMaterialized {
            path: tmp_path.clone(),
            temp_to_delete: Some(tmp_path),
        });
    }
    let p = resolve_cli_path(raw)?;
    if !p.exists() {
        return Err(format!("path not found: {raw}"));
    }
    Ok(CliTempMaterialized {
        path: p,
        temp_to_delete: None,
    })
}

fn infer_remote_cli_kind(left_raw: &str, right_raw: &str, rich_doc: bool) -> CliKind {
    let remote_looks_like_dir = |uri: &str| -> bool {
        let Some((_, sub)) = parse_remote_uri(uri) else {
            return true;
        };
        let trimmed = sub.trim();
        if trimmed.is_empty() || trimmed.ends_with('/') {
            return true;
        }
        let last = trimmed.rsplit('/').next().unwrap_or("");
        !last.contains('.')
    };
    let side_is_dir = |raw: &str| -> bool {
        if is_remote_uri(raw) {
            remote_looks_like_dir(raw)
        } else {
            resolve_cli_path(raw).is_ok_and(|p| p.is_dir())
        }
    };
    if side_is_dir(left_raw) || side_is_dir(right_raw) {
        return CliKind::Folder;
    }
    let fake_path = |raw: &str| -> PathBuf {
        if let Some((_, sub)) = parse_remote_uri(raw) {
            PathBuf::from(sub)
        } else {
            PathBuf::from(raw)
        }
    };
    let lp = fake_path(left_raw);
    let rp = fake_path(right_raw);
    if rich_doc
        || cleardiff_core::document::document_format_of_name(&lp.to_string_lossy()).is_some()
        || cleardiff_core::document::document_format_of_name(&rp.to_string_lossy()).is_some()
    {
        return CliKind::Document;
    }
    if is_version_or_audio_path(&lp) && is_version_or_audio_path(&rp) {
        return CliKind::Info;
    }
    CliKind::from_session(detect_session_kind(&lp, &rp, None))
}

/// Runs headless file version / audio metadata comparison.
fn run_file_info(
    left: &Path,
    right: &Path,
    left_label: &str,
    right_label: &str,
    format: Option<ReportFormat>,
) -> Result<CompareRunOutput, String> {
    let cmp = compare_file_info(left, right).map_err(|e| e.to_string())?;
    let identical = cmp.differing_rows == 0;
    let summary = format!(
        "{} vs {} ({} fields, {} differing)",
        cmp.left.format,
        cmp.right.format,
        cmp.rows.len(),
        cmp.differing_rows
    );
    let mut findings = Vec::new();
    if format.is_some_and(ReportFormat::is_structured) {
        for r in cmp
            .rows
            .iter()
            .filter(|r| r.differs)
            .take(MAX_STRUCTURED_FINDINGS)
        {
            findings.push(CliFinding {
                rule_id: format!("cleardiff.info.{}", r.key),
                level: "warning".into(),
                path: right_label.to_string(),
                line: None,
                message: format!(
                    "{}: {} -> {}",
                    r.label,
                    r.left.as_deref().unwrap_or("-"),
                    r.right.as_deref().unwrap_or("-")
                ),
            });
        }
    }
    let report = match format {
        None | Some(ReportFormat::Json | ReportFormat::Junit | ReportFormat::Sarif) => None,
        Some(ReportFormat::Redline) => {
            return Err("--format redline is only supported for text and document comparisons".into());
        }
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
                "ClearDiff Version / Audio Metadata Report\nLeft:  {left_label}\nRight: {right_label}\nDiffs: {}\n\n",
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
                esc(left_label),
                esc(right_label),
            ))
        }
    };
    Ok(CompareRunOutput {
        identical,
        summary,
        report,
        findings,
    })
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

/// Structured execution result for ClearDiff automation batch scripts,
/// shared between headless CLI `--script` and the desktop `run_batch_script_cmd`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchScriptRunResult {
    pub ok: bool,
    pub exit_code: i32,
    pub executed_steps: usize,
    pub logs: Vec<String>,
    pub errors: Vec<String>,
}

fn parse_script_bool(raw: &str, directive: &str, line_no: usize) -> Result<bool, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "on" | "true" | "1" | "yes" => Ok(true),
        "off" | "false" | "0" | "no" => Ok(false),
        other => Err(format!(
            "script line {line_no}: {directive} expects <on|off>, got '{other}'"
        )),
    }
}

fn execute_batch_script_text_inner(
    script_text: &str,
    args: &[String],
    force_dry_run: bool,
) -> (BatchScriptRunResult, Option<String>) {
    let mut left_path: Option<String> = None;
    let mut base_path: Option<String> = None;
    let mut right_path: Option<String> = None;
    let mut rules: Vec<String> = Vec::new();
    let mut include: Vec<String> = Vec::new();
    let mut exclude: Vec<String> = Vec::new();
    let mut fixed_widths: Vec<usize> = Vec::new();
    let mut ignore_dst_one_hour = false;
    let mut timezone_offset_hours = 0i32;
    let mut verify_after_copy = false;
    let mut log_file: Option<PathBuf> = None;
    let mut logs: Vec<String> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    let mut all_identical = true;
    let mut executed_steps = 0usize;
    let mut last_report: Option<String> = None;
    let mut last_sync_plan: Option<SyncPlan> = None;
    let mut last_sync_report: Option<SyncExecutionReport> = None;
    let mut last_sync_pair: Option<(String, String)> = None;

    for (line_idx, raw_line) in script_text.lines().enumerate() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
            continue;
        }
        let tokens = tokenize_script_line(trimmed, args);
        if tokens.is_empty() {
            continue;
        }
        let cmd = tokens[0].to_ascii_lowercase();
        let line_no = line_idx + 1;

        let step_res: Result<(), String> = (|| match cmd.as_str() {
            "log" => {
                let p = tokens
                    .get(1)
                    .ok_or_else(|| format!("script line {line_no}: log requires <path>"))?;
                let resolved = resolve_cli_path(p)?;
                logs.push(format!("line {line_no}: log {}", display(&resolved)));
                log_file = Some(resolved);
                Ok(())
            }
            "criteria" => {
                let c = tokens
                    .get(1)
                    .ok_or_else(|| format!("script line {line_no}: criteria requires a mode"))?;
                rules.push(c.clone());
                logs.push(format!("line {line_no}: criteria {c}"));
                Ok(())
            }
            "rules" => {
                for tok in &tokens[1..] {
                    rules.extend(split_list(tok));
                }
                logs.push(format!("line {line_no}: rules updated"));
                Ok(())
            }
            "fixed-widths" => {
                let raw_fw = tokens.get(1).ok_or_else(|| {
                    format!("script line {line_no}: fixed-widths requires <w1,w2,...>")
                })?;
                fixed_widths = parse_fixed_widths(raw_fw)?;
                logs.push(format!("line {line_no}: fixed-widths {:?}", fixed_widths));
                Ok(())
            }
            "ignore-dst" => {
                let raw_flag = tokens.get(1).ok_or_else(|| {
                    format!("script line {line_no}: ignore-dst requires <on|off>")
                })?;
                ignore_dst_one_hour = parse_script_bool(raw_flag, "ignore-dst", line_no)?;
                logs.push(format!(
                    "line {line_no}: ignore-dst {}",
                    if ignore_dst_one_hour { "on" } else { "off" }
                ));
                Ok(())
            }
            "tz-offset" => {
                let raw_tz = tokens.get(1).ok_or_else(|| {
                    format!("script line {line_no}: tz-offset requires <hours>")
                })?;
                timezone_offset_hours = parse_tz_offset_hours(raw_tz)?;
                logs.push(format!("line {line_no}: tz-offset {timezone_offset_hours}"));
                Ok(())
            }
            "verify-copy" => {
                let raw_flag = tokens.get(1).ok_or_else(|| {
                    format!("script line {line_no}: verify-copy requires <on|off>")
                })?;
                verify_after_copy = parse_script_bool(raw_flag, "verify-copy", line_no)?;
                logs.push(format!(
                    "line {line_no}: verify-copy {}",
                    if verify_after_copy { "on" } else { "off" }
                ));
                Ok(())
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
                Ok(())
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
                last_sync_plan = None;
                last_sync_report = None;
                last_sync_pair = None;
                logs.push(format!("line {line_no}: load {:?}", &tokens[1..]));
                Ok(())
            }
            "sync" => {
                let preset_raw = tokens
                    .get(1)
                    .ok_or_else(|| format!("script line {line_no}: sync requires preset"))?;
                let (Some(l), Some(r)) = (&left_path, &right_path) else {
                    return Err(format!("script line {line_no}: sync called before load"));
                };
                let dry = force_dry_run
                    || tokens[2..]
                        .iter()
                        .any(|t| t.eq_ignore_ascii_case("dry-run") || t == "--dry-run");
                let sync_cli = CliOptions {
                    sync_preset: Some(preset_raw.clone()),
                    rules: rules.clone(),
                    include: include.clone(),
                    exclude: exclude.clone(),
                    ignore_dst_one_hour,
                    timezone_offset_hours,
                    verify_after_copy,
                    dry_run: dry,
                    positional: vec![l.clone(), r.clone()],
                    ..Default::default()
                };
                if !is_remote_uri(l) && !is_remote_uri(r) {
                    let preset = parse_sync_preset(preset_raw)?;
                    let parsed_rules = parse_rules(&sync_cli.rules)?;
                    let cmp_opts = build_folder_compare_options(&parsed_rules, &sync_cli);
                    let lp = resolve_cli_path(l)?;
                    let rp = resolve_cli_path(r)?;
                    if !lp.is_dir() || !rp.is_dir() {
                        return Err("--sync requires two existing directory paths".into());
                    }
                    let cmp = compare_folders(&lp, &rp, &cmp_opts).map_err(|e| e.to_string())?;
                    let plan = plan_folder_sync(&cmp, preset);
                    let actionable = plan.items.iter().filter(|i| i.enabled).count();
                    if dry {
                        let summary = format!(
                            "[sync dry-run] {} planned action(s): {} copy L->R, {} copy R->L, {} del L, {} del R, {} conflict(s)",
                            actionable,
                            plan.copy_to_right_count,
                            plan.copy_to_left_count,
                            plan.delete_left_count,
                            plan.delete_right_count,
                            plan.conflict_count
                        );
                        if !(actionable == 0 && plan.conflict_count == 0) {
                            all_identical = false;
                        }
                        last_sync_plan = Some(plan);
                        last_sync_report = None;
                        last_sync_pair = Some((l.clone(), r.clone()));
                        executed_steps += 1;
                        logs.push(format!("line {line_no}: {summary}"));
                        return Ok(());
                    }
                    let policy = load_enterprise_policy();
                    let perm = sync_cli.permanent_delete && !policy.disable_permanent_delete;
                    let sync_opts = SyncOptions {
                        permanent_delete: perm,
                        backup_dir: None,
                        sync_permissions: false,
                        verify_after_copy,
                        max_bytes_per_sec: None,
                        max_parallel_jobs: None,
                        sync_win_attributes: false,
                        conflict_policy: SyncConflictPolicy::Skip,
                    };
                    let exec =
                        execute_folder_sync_with_config(&lp, &rp, &plan.items, &sync_opts)
                            .map_err(|e| e.to_string())?;
                    let has_err = !exec.errors.is_empty() || exec.verification_failures > 0;
                    let verify_suffix = if verify_after_copy {
                        format!(
                            ", verified {}, verify_failures {}",
                            exec.verified_files, exec.verification_failures
                        )
                    } else {
                        String::new()
                    };
                    let summary = format!(
                        "[sync] copied {} file(s) ({} bytes), deleted {} item(s), skipped {}, conflicts {}{verify_suffix}",
                        exec.copied_files,
                        exec.bytes_transferred,
                        exec.deleted_items,
                        exec.skipped_items,
                        plan.conflict_count
                    );
                    if plan.conflict_count > 0 {
                        all_identical = false;
                    }
                    let err_detail = if has_err {
                        let mut reasons = exec.errors.clone();
                        if exec.verification_failures > 0 {
                            reasons.push(format!(
                                "{} file(s) failed post-copy SHA-256 verification",
                                exec.verification_failures
                            ));
                        }
                        Some(format!("sync completed with errors: {}", reasons.join("; ")))
                    } else {
                        None
                    };
                    last_sync_plan = Some(plan);
                    last_sync_report = Some(exec);
                    last_sync_pair = Some((l.clone(), r.clone()));
                    executed_steps += 1;
                    logs.push(format!("line {line_no}: {summary}"));
                    if let Some(msg) = err_detail {
                        return Err(msg);
                    }
                    return Ok(());
                }
                let out = run_headless_sync(&sync_cli)?;
                if !out.identical {
                    all_identical = false;
                }
                executed_steps += 1;
                logs.push(format!("line {line_no}: {}", out.summary));
                Ok(())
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
                let mut dry = force_dry_run;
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
                    ignore_dst_one_hour,
                    timezone_offset_hours,
                    dry_run: dry,
                    positional: vec![l.clone(), b.clone(), r.clone()],
                    ..Default::default()
                })?;
                if !out.identical {
                    all_identical = false;
                }
                last_report = out.report.clone();
                executed_steps += 1;
                logs.push(format!("line {line_no}: {}", out.summary));
                Ok(())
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
                let format = tokens[2..]
                    .iter()
                    .find_map(|t| t.strip_prefix("format=").map(String::from));
                let out = run_compare(&CliOptions {
                    report: Some(output.clone()),
                    format,
                    kind,
                    rules: rules.clone(),
                    include: include.clone(),
                    exclude: exclude.clone(),
                    ignore_dst_one_hour,
                    timezone_offset_hours,
                    fixed_widths: fixed_widths.clone(),
                    positional: vec![l.clone(), r.clone()],
                    ..Default::default()
                })?;
                if !out.identical {
                    all_identical = false;
                }
                last_report = out.report.clone();
                executed_steps += 1;
                logs.push(format!("line {line_no}: {}", out.summary));
                Ok(())
            }
            "redline-report" => {
                let output = tokens.get(1).ok_or_else(|| {
                    format!("script line {line_no}: redline-report requires <out.html>")
                })?;
                let (Some(l), Some(r)) = (&left_path, &right_path) else {
                    return Err(format!(
                        "script line {line_no}: redline-report called before load"
                    ));
                };
                let locale = tokens[2..]
                    .iter()
                    .find_map(|t| t.strip_prefix("locale="))
                    .unwrap_or("en");
                let parsed_rules = parse_rules(&rules)?;
                let lp = resolve_cli_path(l)?;
                let rp = resolve_cli_path(r)?;
                if !lp.is_file() || !rp.is_file() {
                    return Err(format!(
                        "script line {line_no}: redline-report requires two existing files"
                    ));
                }
                let l_txt = read_text(&lp)?;
                let r_txt = read_text(&rp)?;
                let diff = diff_texts(&l_txt, &r_txt, &parsed_rules.text);
                let s = &diff.stats;
                let identical = s.changed_lines + s.left_only_lines + s.right_only_lines == 0;
                let html = export_document_redline_html_localized(
                    &display(&lp),
                    &display(&rp),
                    &diff,
                    locale,
                );
                let out_path = resolve_cli_path(output)?;
                atomic_write_bytes(&out_path, html.as_bytes())
                    .map_err(|e| format!("{output}: {e}"))?;
                if !identical {
                    all_identical = false;
                }
                let out_disp = display(&out_path);
                last_report = Some(out_disp.clone());
                executed_steps += 1;
                logs.push(format!(
                    "line {line_no}: [redline-report] {} hunk(s), {} changed, {} left-only, {} right-only -> {out_disp}",
                    s.total_hunks, s.changed_lines, s.left_only_lines, s.right_only_lines
                ));
                Ok(())
            }
            "sync-report" => {
                let output = tokens.get(1).ok_or_else(|| {
                    format!("script line {line_no}: sync-report requires <out.html>")
                })?;
                let (Some(l), Some(r)) = (&left_path, &right_path) else {
                    return Err(format!(
                        "script line {line_no}: sync-report called before load"
                    ));
                };
                let preset_override = tokens[2..]
                    .iter()
                    .find_map(|t| t.strip_prefix("preset="));
                let locale = tokens[2..]
                    .iter()
                    .find_map(|t| t.strip_prefix("locale="))
                    .unwrap_or("en");
                let can_reuse = preset_override.is_none()
                    && last_sync_plan.is_some()
                    && last_sync_pair
                        .as_ref()
                        .is_some_and(|(pl, pr)| pl == l && pr == r);
                let (plan_owned, report_ref): (SyncPlan, Option<&SyncExecutionReport>) =
                    if can_reuse {
                        (
                            last_sync_plan.clone().expect("checked is_some"),
                            last_sync_report.as_ref(),
                        )
                    } else {
                        let preset = parse_sync_preset(preset_override.unwrap_or("update-lr"))?;
                        let sync_cli = CliOptions {
                            rules: rules.clone(),
                            include: include.clone(),
                            exclude: exclude.clone(),
                            ignore_dst_one_hour,
                            timezone_offset_hours,
                            ..Default::default()
                        };
                        let parsed_rules = parse_rules(&sync_cli.rules)?;
                        let cmp_opts = build_folder_compare_options(&parsed_rules, &sync_cli);
                        let lp = resolve_cli_path(l)?;
                        let rp = resolve_cli_path(r)?;
                        if !lp.is_dir() || !rp.is_dir() {
                            return Err(format!(
                                "script line {line_no}: sync-report requires two existing directory paths"
                            ));
                        }
                        let cmp =
                            compare_folders(&lp, &rp, &cmp_opts).map_err(|e| e.to_string())?;
                        (plan_folder_sync(&cmp, preset), None)
                    };
                let html = export_sync_plan_html_localized(&plan_owned, report_ref, locale);
                let out_path = resolve_cli_path(output)?;
                atomic_write_bytes(&out_path, html.as_bytes())
                    .map_err(|e| format!("{output}: {e}"))?;
                let out_disp = display(&out_path);
                last_report = Some(out_disp.clone());
                executed_steps += 1;
                logs.push(format!(
                    "line {line_no}: [sync-report] {} item(s) ({}) -> {out_disp}",
                    plan_owned.items.len(),
                    if report_ref.is_some() {
                        "executed"
                    } else {
                        "preview"
                    }
                ));
                Ok(())
            }
            "table-report" => {
                let output = tokens.get(1).ok_or_else(|| {
                    format!("script line {line_no}: table-report requires <out.html|out.csv>")
                })?;
                let (Some(l), Some(r)) = (&left_path, &right_path) else {
                    return Err(format!(
                        "script line {line_no}: table-report called before load"
                    ));
                };
                let sort_before = tokens[2..]
                    .iter()
                    .any(|t| t.eq_ignore_ascii_case("sort") || t == "--sort-before-compare");
                let out = run_compare(&CliOptions {
                    report: Some(output.clone()),
                    kind: Some("table".into()),
                    rules: rules.clone(),
                    sort_before_compare: sort_before,
                    fixed_widths: fixed_widths.clone(),
                    positional: vec![l.clone(), r.clone()],
                    ..Default::default()
                })?;
                if !out.identical {
                    all_identical = false;
                }
                last_report = out.report.clone();
                executed_steps += 1;
                logs.push(format!("line {line_no}: {}", out.summary));
                Ok(())
            }
            "snapshot" => {
                let side = tokens.get(1).ok_or_else(|| {
                    format!("script line {line_no}: snapshot requires <left|right> <out.cdsnap>")
                })?;
                let output = tokens.get(2).ok_or_else(|| {
                    format!("script line {line_no}: snapshot requires <out.cdsnap>")
                })?;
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
                executed_steps += 1;
                logs.push(format!("line {line_no}: {}", out.summary));
                Ok(())
            }
            other => Err(format!(
                "script line {line_no}: unknown script directive '{other}'"
            )),
        })();

        if let Err(err) = step_res {
            errors.push(err);
            break;
        }
    }

    if let Some(lp) = log_file {
        let mut lines = logs.clone();
        for e in &errors {
            lines.push(format!("ERROR: {e}"));
        }
        let content = format!("{}\n", lines.join("\n"));
        if let Err(e) = atomic_write_bytes(&lp, content.as_bytes()) {
            errors.push(format!(
                "failed to write script log {}: {e}",
                display(&lp)
            ));
        }
    }

    let ok = errors.is_empty();
    let exit_code = if !ok {
        EXIT_ERROR
    } else if all_identical {
        EXIT_IDENTICAL
    } else {
        EXIT_DIFFERENT
    };

    (
        BatchScriptRunResult {
            ok,
            exit_code,
            executed_steps,
            logs,
            errors,
        },
        last_report,
    )
}

/// Executes a ClearDiff batch automation script directly from text, capturing every
/// directive's log and error output safely instead of printing only to stdout/stderr.
///
/// Supported directives (one per line, `#` comments, `%1`..`%9` argument substitution):
/// - `criteria <binary|timestamp|crc32|sha256|rules>`
/// - `filter "<include/exclude masks separated by ; or ,; prefix - to exclude>"`
/// - `rules <r1,r2,...>`
/// - `fixed-widths <w1,w2,...>`
/// - `ignore-dst <on|off>`
/// - `tz-offset <hours>`
/// - `verify-copy <on|off>`
/// - `load "<left>" "<right>"` or `load "<left>" "<base>" "<right>"`
/// - `sync <update-lr|update-rl|mirror-lr|mirror-rl|two-way> [dry-run]`
/// - `merge "<output>" [conflict=<markers|ours|theirs|fail>] [dry-run]`
/// - `report "<output.(html|patch|csv)>" [kind=<text|folder|table|hex|picture|document|version>] [format=<html|redline|patch|csv|json|junit|sarif>]`
/// - `redline-report "<out.html>" [locale=<loc>]`
/// - `sync-report "<out.html>" [preset=<preset>] [locale=<loc>]`
/// - `table-report "<out.html|out.csv>" [sort]`
/// - `snapshot <left|right> "<output.cdsnap>"`
/// - `log "<logfile>"`
pub fn execute_batch_script_text(
    script_text: &str,
    args: &[String],
    force_dry_run: bool,
) -> BatchScriptRunResult {
    execute_batch_script_text_inner(script_text, args, force_dry_run).0
}

/// Runs a ClearDiff automation batch script (`--script <file>` or `@<file> [args...]`).
pub fn run_batch_script(
    script_path: &Path,
    script_args: &[String],
    global_dry_run: bool,
) -> Result<HeadlessOutcome, String> {
    let raw = read_text(script_path)?;
    let (res, last_report) = execute_batch_script_text_inner(&raw, script_args, global_dry_run);
    if !res.ok {
        return Err(res.errors.join("; "));
    }
    Ok(HeadlessOutcome {
        identical: res.exit_code == EXIT_IDENTICAL,
        summary: format!(
            "[script] executed {} operation(s) from {}",
            res.executed_steps,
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
    left_label: &str,
    right_label: &str,
    format: Option<ReportFormat>,
) -> Result<CompareRunOutput, String> {
    let l = read_text(left)?;
    let r = read_text(right)?;
    let mut lang = detect_language_from_path(left_label);
    if lang == "plaintext" {
        lang = detect_language_from_path(right_label);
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
    let mut findings = Vec::new();
    if format.is_some_and(ReportFormat::is_structured) {
        for e in sem
            .flat_entries
            .iter()
            .filter(|e| !matches!(e.change, SemanticChangeKind::Unchanged | SemanticChangeKind::CosmeticOnly))
            .take(MAX_STRUCTURED_FINDINGS)
        {
            let lbl = semantic_change_label(e.change);
            findings.push(CliFinding {
                rule_id: format!("cleardiff.semantic.{lbl}"),
                level: "warning".into(),
                path: right_label.to_string(),
                line: e.right_range.or(e.left_range).map(|rg| rg.start_line),
                message: format!("{lbl} {:?} {}", e.kind, e.qualified_name),
            });
        }
    }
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
        None | Some(ReportFormat::Json | ReportFormat::Junit | ReportFormat::Sarif) => None,
        Some(ReportFormat::Redline) => {
            return Err("--format redline is only supported for text and document comparisons".into());
        }
        Some(ReportFormat::Html) => Some(simple_html(
            &format!("ClearDiff Semantic Report: {left_label} ⇄ {right_label}"),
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
                "# ClearDiff Semantic Diff ({})\n# Left:  {left_label}\n# Right: {right_label}\n# Summary: {summary}\n",
                sem.language,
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
    Ok(CompareRunOutput {
        identical,
        summary,
        report,
        findings,
    })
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

fn run_headless_generate_manifest(opts: &CliOptions) -> Result<HeadlessOutcome, String> {
    let algo = opts
        .generate_manifest
        .as_deref()
        .ok_or("missing --generate-manifest algorithm")?;
    let root_raw = opts
        .positional
        .first()
        .ok_or("--generate-manifest expects <folder>")?;
    let root = resolve_cli_path(root_raw)?;
    let res = generate_checksum_manifest(&display(&root), algo, 0).map_err(|e| e.to_string())?;
    let out_target = opts.output.as_deref().or(opts.report.as_deref());
    let format = resolve_report_format(opts)?;
    let payload = if format == Some(ReportFormat::Json) {
        let mut s = serde_json::to_string_pretty(&res).map_err(|e| e.to_string())?;
        s.push('\n');
        s
    } else {
        res.manifest_text.clone()
    };
    let written = match out_target {
        Some("-") | None => {
            let mut out = std::io::stdout().lock();
            let _ = out.write_all(payload.as_bytes());
            let _ = out.flush();
            Some("-".to_string())
        }
        Some(p) => {
            let dest = resolve_cli_path(p)?;
            atomic_write_bytes(&dest, payload.as_bytes()).map_err(|e| format!("{p}: {e}"))?;
            Some(display(&dest))
        }
    };
    Ok(HeadlessOutcome {
        identical: true,
        summary: format!(
            "[manifest-gen] algorithm={}, files={}, bytes={}",
            res.algorithm, res.file_count, res.total_bytes
        ),
        report: written,
    })
}

fn run_headless_verify_manifest(opts: &CliOptions) -> Result<HeadlessOutcome, String> {
    let manifest_raw = opts
        .verify_manifest
        .as_deref()
        .ok_or("missing --verify-manifest <file>")?;
    let root_raw = opts
        .positional
        .first()
        .ok_or("--verify-manifest expects <folder>")?;
    let root = resolve_cli_path(root_raw)?;
    let manifest_path = resolve_cli_path(manifest_raw)?;
    let manifest_meta =
        std::fs::metadata(&manifest_path).map_err(|e| format!("{manifest_raw}: {e}"))?;
    if manifest_meta.len() > 64 * 1024 * 1024 {
        return Err("manifest file exceeds 64 MiB limit".into());
    }
    let manifest_text =
        std::fs::read_to_string(&manifest_path).map_err(|e| format!("{manifest_raw}: {e}"))?;
    let rep =
        verify_checksum_manifest(&display(&root), &manifest_text).map_err(|e| e.to_string())?;
    let identical = rep.mismatch_count == 0 && rep.missing_count == 0 && rep.error_count == 0;
    let summary = format!(
        "[manifest-verify] total={}, ok={}, mismatch={}, missing={}, error={}",
        rep.total, rep.ok_count, rep.mismatch_count, rep.missing_count, rep.error_count
    );
    let format = resolve_report_format(opts)?;
    let mut findings = Vec::new();
    for item in rep.items.iter().take(MAX_STRUCTURED_FINDINGS) {
        if item.status == "ok" {
            continue;
        }
        findings.push(CliFinding {
            rule_id: format!("cleardiff.manifest.{}", item.status),
            level: "error".to_string(),
            path: item.rel_path.clone(),
            line: None,
            message: format!(
                "{}: expected {}, actual {}",
                item.status,
                item.expected,
                item.actual.as_deref().unwrap_or("<none>")
            ),
        });
    }
    let written = match format {
        Some(f) if f.is_structured() => {
            let structured = CliStructuredSummary {
                tool: "ClearDiff".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                kind: "manifest".into(),
                left: display(&root),
                right: display(&manifest_path),
                identical,
                summary: summary.clone(),
                finding_count: findings.len(),
                findings,
            };
            let content = render_structured_report(f, &structured)?;
            write_cli_report_output(opts, &content)?
        }
        _ => None,
    };
    Ok(HeadlessOutcome {
        identical,
        summary,
        report: written,
    })
}

fn run_headless_schema_diff(opts: &CliOptions) -> Result<HeadlessOutcome, String> {
    if opts.positional.len() < 2 {
        return Err("--schema-diff expects <left.sqlite> <right.sqlite>".into());
    }
    let left = resolve_cli_path(&opts.positional[0])?;
    let right = resolve_cli_path(&opts.positional[1])?;
    let l_disp = display(&left);
    let r_disp = display(&right);
    let res = compare_sqlite_schemas(&l_disp, &r_disp).map_err(|e| e.to_string())?;
    let identical =
        res.modified_count == 0 && res.left_only_count == 0 && res.right_only_count == 0;
    let summary = format!(
        "[schema-diff] equal={}, modified={}, left-only={}, right-only={}",
        res.equal_count, res.modified_count, res.left_only_count, res.right_only_count
    );
    let format = resolve_report_format(opts)?;
    let written = match format {
        Some(f) if f.is_structured() => {
            let mut findings = Vec::new();
            for item in res.items.iter().take(MAX_STRUCTURED_FINDINGS) {
                if item.status == SqliteSchemaDiffKind::Equal {
                    continue;
                }
                let kind_str = match item.status {
                    SqliteSchemaDiffKind::Modified => "modified",
                    SqliteSchemaDiffKind::LeftOnly => "leftOnly",
                    SqliteSchemaDiffKind::RightOnly => "rightOnly",
                    SqliteSchemaDiffKind::Equal => "equal",
                };
                findings.push(CliFinding {
                    rule_id: format!("cleardiff.schema.{kind_str}"),
                    level: "warning".to_string(),
                    path: format!("{}:{}", item.obj_type, item.name),
                    line: None,
                    message: format!(
                        "{} '{}' ({kind_str}): +{} col(s), -{} col(s)",
                        item.obj_type,
                        item.name,
                        item.added_columns.len(),
                        item.removed_columns.len()
                    ),
                });
            }
            let structured = CliStructuredSummary {
                tool: "ClearDiff".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                kind: "schema".into(),
                left: l_disp,
                right: r_disp,
                identical,
                summary: summary.clone(),
                finding_count: findings.len(),
                findings,
            };
            let content = render_structured_report(f, &structured)?;
            write_cli_report_output(opts, &content)?
        }
        _ => {
            if let Some(out_raw) = opts.output.as_deref().or(opts.report.as_deref()) {
                if out_raw == "-" {
                    let mut out = std::io::stdout().lock();
                    let _ = out.write_all(res.migration_sql_lr.as_bytes());
                    let _ = out.flush();
                    Some("-".to_string())
                } else {
                    let dest = resolve_cli_path(out_raw)?;
                    atomic_write_bytes(&dest, res.migration_sql_lr.as_bytes())
                        .map_err(|e| format!("{out_raw}: {e}"))?;
                    Some(display(&dest))
                }
            } else {
                None
            }
        }
    };
    Ok(HeadlessOutcome {
        identical,
        summary,
        report: written,
    })
}

fn run_headless_binary_patch(opts: &CliOptions) -> Result<HeadlessOutcome, String> {
    let fmt = opts
        .binary_patch
        .as_deref()
        .ok_or("missing --binary-patch <ips|bps>")?;
    if opts.positional.len() < 2 {
        return Err(if opts.apply_patch {
            "--binary-patch --apply-patch expects <patchFile> <sourceFile> --output <outFile>"
                .into()
        } else {
            "--binary-patch expects <sourceFile> <targetFile> --output <patchFile>".into()
        });
    }
    let out_raw = opts
        .output
        .as_deref()
        .or(opts.report.as_deref())
        .or_else(|| opts.positional.get(2).map(String::as_str))
        .ok_or("--binary-patch requires --output <path>")?;
    let out_path = resolve_cli_path(out_raw)?;

    if opts.apply_patch {
        let patch_path = resolve_cli_path(&opts.positional[0])?;
        let source_path = resolve_cli_path(&opts.positional[1])?;
        let rep = apply_binary_patch(
            &display(&source_path),
            &display(&patch_path),
            &display(&out_path),
        )
        .map_err(|e| e.to_string())?;
        return Ok(HeadlessOutcome {
            identical: rep.crc_verified,
            summary: format!(
                "[binary-patch-apply] format={}, hunks={}, output_size={} bytes, crc_verified={}, sha256={}",
                rep.format, rep.applied_hunks, rep.output_size, rep.crc_verified, rep.output_sha256
            ),
            report: Some(display(&out_path)),
        });
    }

    let source_path = resolve_cli_path(&opts.positional[0])?;
    let target_path = resolve_cli_path(&opts.positional[1])?;
    let rep = export_binary_patch(
        &display(&source_path),
        &display(&target_path),
        &display(&out_path),
        fmt,
    )
    .map_err(|e| e.to_string())?;
    let identical = rep.hunk_count == 0
        && rep.source_size == rep.target_size
        && rep.source_crc32 == rep.target_crc32;
    Ok(HeadlessOutcome {
        identical,
        summary: format!(
            "[binary-patch] format={}, hunks={}, patch_size={} bytes, sha256={}",
            rep.format, rep.hunk_count, rep.patch_size, rep.patch_sha256
        ),
        report: Some(display(&out_path)),
    })
}

fn cross_format_change_label(kind: CrossFormatChangeKind) -> &'static str {
    match kind {
        CrossFormatChangeKind::Equal => "equal",
        CrossFormatChangeKind::Added => "added",
        CrossFormatChangeKind::Removed => "removed",
        CrossFormatChangeKind::Modified => "modified",
        CrossFormatChangeKind::TypeChanged => "typeChanged",
    }
}

fn run_headless_cross_format(opts: &CliOptions) -> Result<HeadlessOutcome, String> {
    if opts.positional.len() < 2 {
        return Err("--cross-format expects <leftConfig> <rightConfig>".into());
    }
    let left = resolve_cli_path(&opts.positional[0])?;
    let right = resolve_cli_path(&opts.positional[1])?;
    if !left.is_file() {
        return Err(format!("left config file not found: {}", opts.positional[0]));
    }
    if !right.is_file() {
        return Err(format!("right config file not found: {}", opts.positional[1]));
    }
    let l_disp = display(&left);
    let r_disp = display(&right);
    let left_text = read_text(&left)?;
    let right_text = read_text(&right)?;
    let res = compare_cross_format_configs(
        &left_text,
        &right_text,
        None,
        None,
        Some(&l_disp),
        Some(&r_disp),
    )?;
    let identical = res.added_count == 0
        && res.removed_count == 0
        && res.modified_count == 0
        && res.type_changed_count == 0;
    let summary = format!(
        "[cross-format] {} vs {}: {} equal, {} added, {} removed, {} modified, {} type-changed",
        res.left_format,
        res.right_format,
        res.equal_count,
        res.added_count,
        res.removed_count,
        res.modified_count,
        res.type_changed_count
    );
    let format = resolve_report_format(opts)?;
    let written = match format {
        Some(ReportFormat::Json) => {
            let mut body = serde_json::to_string_pretty(&res).map_err(|e| e.to_string())?;
            body.push('\n');
            write_cli_report_output(opts, &body)?
        }
        Some(f @ (ReportFormat::Junit | ReportFormat::Sarif)) => {
            let findings: Vec<CliFinding> = res
                .entries
                .iter()
                .filter(|e| e.kind != CrossFormatChangeKind::Equal)
                .take(MAX_STRUCTURED_FINDINGS)
                .map(|e| {
                    let kind_str = cross_format_change_label(e.kind);
                    CliFinding {
                        rule_id: format!("cleardiff.cross_format.{kind_str}"),
                        level: "warning".to_string(),
                        path: e.path.clone(),
                        line: None,
                        message: format!(
                            "{} ({kind_str}): {} -> {}",
                            e.path,
                            e.left_value.as_deref().unwrap_or("<none>"),
                            e.right_value.as_deref().unwrap_or("<none>")
                        ),
                    }
                })
                .collect();
            let structured = CliStructuredSummary {
                tool: "ClearDiff".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                kind: "cross-format".into(),
                left: l_disp,
                right: r_disp,
                identical,
                summary: summary.clone(),
                finding_count: findings.len(),
                findings,
            };
            let content = render_structured_report(f, &structured)?;
            write_cli_report_output(opts, &content)?
        }
        Some(ReportFormat::Html) => {
            let html = export_text_diff_html(
                &format!(
                    "ClearDiff Cross-Format Report ({} vs {}): {l_disp} ⇄ {r_disp}",
                    res.left_format, res.right_format
                ),
                &l_disp,
                &r_disp,
                &res.text_diff,
            );
            write_cli_report_output(opts, &html)?
        }
        Some(ReportFormat::Patch) => {
            let patch = export_unified_patch(
                &l_disp,
                &r_disp,
                &res.canonical_left,
                &res.canonical_right,
                3,
            );
            write_cli_report_output(opts, &patch)?
        }
        Some(ReportFormat::Csv) => {
            let mut out = csv_row(&[
                "path".into(),
                "kind".into(),
                "left_type".into(),
                "right_type".into(),
                "left_value".into(),
                "right_value".into(),
            ]);
            for e in res
                .entries
                .iter()
                .filter(|e| e.kind != CrossFormatChangeKind::Equal)
            {
                out.push_str(&csv_row(&[
                    e.path.clone(),
                    cross_format_change_label(e.kind).into(),
                    e.left_type.clone().unwrap_or_default(),
                    e.right_type.clone().unwrap_or_default(),
                    e.left_value.clone().unwrap_or_default(),
                    e.right_value.clone().unwrap_or_default(),
                ]));
            }
            write_cli_report_output(opts, &out)?
        }
        Some(ReportFormat::Redline) => {
            return Err(
                "--format redline is only supported for text and document comparisons".into(),
            );
        }
        None => {
            if let Some(out_raw) = opts.output.as_deref() {
                let mut body = serde_json::to_string_pretty(&res).map_err(|e| e.to_string())?;
                body.push('\n');
                if out_raw == "-" {
                    let mut out = std::io::stdout().lock();
                    let _ = out.write_all(body.as_bytes());
                    let _ = out.flush();
                    Some("-".to_string())
                } else {
                    let dest = resolve_cli_path(out_raw)?;
                    atomic_write_bytes(&dest, body.as_bytes())
                        .map_err(|e| format!("{out_raw}: {e}"))?;
                    Some(display(&dest))
                }
            } else {
                None
            }
        }
    };
    Ok(HeadlessOutcome {
        identical,
        summary,
        report: written,
    })
}

fn run_headless_image_gallery(opts: &CliOptions) -> Result<HeadlessOutcome, String> {
    let out_raw = opts
        .image_gallery
        .as_deref()
        .ok_or("missing --image-gallery <out.html>")?;
    if opts.positional.len() < 2 {
        return Err("--image-gallery expects <leftDir> <rightDir>".into());
    }
    let left = resolve_cli_path(&opts.positional[0])?;
    let right = resolve_cli_path(&opts.positional[1])?;
    if !left.is_dir() || !right.is_dir() {
        return Err("--image-gallery requires two existing directory paths".into());
    }
    let rules = parse_rules(&opts.rules)?;
    let tol = rules.tolerance.unwrap_or(0.0).clamp(0.0, 255.0) as u8;
    let l_disp = display(&left);
    let r_disp = display(&right);
    let gallery =
        compare_image_folders_gallery(&l_disp, &r_disp, tol, rules.ignore_alpha, 0, 0)
            .map_err(|e| e.to_string())?;
    let html = export_image_gallery_html_localized(&gallery, "en");
    let written = if out_raw == "-" {
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(html.as_bytes());
        let _ = out.flush();
        "-".to_string()
    } else {
        let dest = resolve_cli_path(out_raw)?;
        atomic_write_bytes(&dest, html.as_bytes()).map_err(|e| format!("{out_raw}: {e}"))?;
        display(&dest)
    };
    let identical = gallery.different_count == 0
        && gallery.left_only_count == 0
        && gallery.right_only_count == 0
        && gallery.error_count == 0;
    let summary = format!(
        "[image-gallery] {} item(s): {} identical, {} different, {} left-only, {} right-only, {} error(s)",
        gallery.total_items,
        gallery.identical_count,
        gallery.different_count,
        gallery.left_only_count,
        gallery.right_only_count,
        gallery.error_count
    );
    Ok(HeadlessOutcome {
        identical,
        summary,
        report: Some(written),
    })
}

fn run_headless_doc_struct(opts: &CliOptions) -> Result<HeadlessOutcome, String> {
    if opts.positional.len() < 2 {
        return Err("--doc-struct expects <leftDoc> <rightDoc>".into());
    }
    let left = resolve_cli_path(&opts.positional[0])?;
    let right = resolve_cli_path(&opts.positional[1])?;
    if !left.is_file() {
        return Err(format!("left document not found: {}", opts.positional[0]));
    }
    if !right.is_file() {
        return Err(format!("right document not found: {}", opts.positional[1]));
    }
    let l_disp = display(&left);
    let r_disp = display(&right);
    let cmp = compare_document_structures(&l_disp, &r_disp).map_err(|e| e.to_string())?;
    let changed_metrics = cmp.metrics.iter().filter(|m| m.changed).count();
    let identical = changed_metrics == 0
        && cmp.added_headings.is_empty()
        && cmp.removed_headings.is_empty()
        && cmp.added_links.is_empty()
        && cmp.removed_links.is_empty()
        && cmp.added_images.is_empty()
        && cmp.removed_images.is_empty();
    let summary = format!(
        "[doc-struct] {} vs {}: {} changed metric(s), +{} / -{} heading(s), +{} / -{} link(s), +{} / -{} image(s)",
        cmp.left.format,
        cmp.right.format,
        changed_metrics,
        cmp.added_headings.len(),
        cmp.removed_headings.len(),
        cmp.added_links.len(),
        cmp.removed_links.len(),
        cmp.added_images.len(),
        cmp.removed_images.len()
    );
    let format = resolve_report_format(opts)?;
    let written = match format {
        Some(ReportFormat::Json) => {
            let mut body = serde_json::to_string_pretty(&cmp).map_err(|e| e.to_string())?;
            body.push('\n');
            write_cli_report_output(opts, &body)?
        }
        Some(f @ (ReportFormat::Junit | ReportFormat::Sarif)) => {
            let mut findings = Vec::new();
            for m in cmp.metrics.iter().filter(|m| m.changed) {
                findings.push(CliFinding {
                    rule_id: format!("cleardiff.doc_struct.metric.{}", m.key),
                    level: "warning".into(),
                    path: r_disp.clone(),
                    line: None,
                    message: format!("Metric '{}' changed: {} -> {}", m.key, m.left_value, m.right_value),
                });
            }
            for h in &cmp.added_headings {
                findings.push(CliFinding {
                    rule_id: "cleardiff.doc_struct.heading.added".into(),
                    level: "warning".into(),
                    path: r_disp.clone(),
                    line: None,
                    message: format!("Added heading H{}: {}", h.level, h.text),
                });
            }
            for h in &cmp.removed_headings {
                findings.push(CliFinding {
                    rule_id: "cleardiff.doc_struct.heading.removed".into(),
                    level: "warning".into(),
                    path: l_disp.clone(),
                    line: None,
                    message: format!("Removed heading H{}: {}", h.level, h.text),
                });
            }
            findings.truncate(MAX_STRUCTURED_FINDINGS);
            let structured = CliStructuredSummary {
                tool: "ClearDiff".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                kind: "doc-struct".into(),
                left: l_disp,
                right: r_disp,
                identical,
                summary: summary.clone(),
                finding_count: findings.len(),
                findings,
            };
            let content = render_structured_report(f, &structured)?;
            write_cli_report_output(opts, &content)?
        }
        Some(ReportFormat::Html) => {
            let rows: Vec<Vec<String>> = cmp
                .metrics
                .iter()
                .map(|m| {
                    vec![
                        m.key.clone(),
                        m.left_value.clone(),
                        m.right_value.clone(),
                        if m.changed { "changed" } else { "same" }.to_string(),
                    ]
                })
                .collect();
            let html = simple_html(
                &format!("ClearDiff Document Structure Diff: {l_disp} ⇄ {r_disp}"),
                &summary,
                &["Metric", "Left", "Right", "Status"],
                &rows,
            );
            write_cli_report_output(opts, &html)?
        }
        Some(ReportFormat::Csv) => {
            let mut out = csv_row(&[
                "metric".into(),
                "left".into(),
                "right".into(),
                "changed".into(),
            ]);
            for m in &cmp.metrics {
                out.push_str(&csv_row(&[
                    m.key.clone(),
                    m.left_value.clone(),
                    m.right_value.clone(),
                    m.changed.to_string(),
                ]));
            }
            write_cli_report_output(opts, &out)?
        }
        Some(ReportFormat::Patch) => {
            let mut out = format!(
                "# ClearDiff Document Structure Diff\n# Left:  {l_disp}\n# Right: {r_disp}\n# Summary: {summary}\n"
            );
            for m in cmp.metrics.iter().filter(|m| m.changed) {
                let _ = writeln!(out, "~ {}: {} -> {}", m.key, m.left_value, m.right_value);
            }
            for h in &cmp.added_headings {
                let _ = writeln!(out, "+ H{}: {}", h.level, h.text);
            }
            for h in &cmp.removed_headings {
                let _ = writeln!(out, "- H{}: {}", h.level, h.text);
            }
            write_cli_report_output(opts, &out)?
        }
        Some(ReportFormat::Redline) => {
            return Err(
                "--format redline is only supported for text and document comparisons".into(),
            );
        }
        None => {
            if let Some(out_raw) = opts.output.as_deref() {
                let mut body = serde_json::to_string_pretty(&cmp).map_err(|e| e.to_string())?;
                body.push('\n');
                if out_raw == "-" {
                    let mut out = std::io::stdout().lock();
                    let _ = out.write_all(body.as_bytes());
                    let _ = out.flush();
                    Some("-".to_string())
                } else {
                    let dest = resolve_cli_path(out_raw)?;
                    atomic_write_bytes(&dest, body.as_bytes())
                        .map_err(|e| format!("{out_raw}: {e}"))?;
                    Some(display(&dest))
                }
            } else {
                None
            }
        }
    };
    Ok(HeadlessOutcome {
        identical,
        summary,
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
    if opts.generate_manifest.is_some() {
        return run_headless_generate_manifest(opts);
    }
    if opts.verify_manifest.is_some() {
        return run_headless_verify_manifest(opts);
    }
    if opts.schema_diff {
        return run_headless_schema_diff(opts);
    }
    if opts.binary_patch.is_some() {
        return run_headless_binary_patch(opts);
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
    if opts.cross_format {
        return run_headless_cross_format(opts);
    }
    if opts.image_gallery.is_some() {
        return run_headless_image_gallery(opts);
    }
    if opts.doc_struct {
        return run_headless_doc_struct(opts);
    }
    if opts.merge || opts.semantic_merge || opts.word_merge {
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
    let mut rules = parse_rules(&opts.rules)?;
    if !opts.ignore_columns.is_empty() {
        rules
            .text
            .ignore_columns
            .extend(opts.ignore_columns.iter().copied());
    }
    let format = resolve_report_format(opts)?;
    let docx_redline_path = match opts.docx_redline.as_deref() {
        Some(raw) => Some(resolve_cli_path(raw)?),
        None => None,
    };
    let has_remote = is_remote_uri(left_raw) || is_remote_uri(right_raw);
    let mut linked_written: Option<String> = None;

    let (kind, left_label, right_label, run_out) = if has_remote {
        let (ws, portable) = default_cli_workspace_info();
        let policy = load_enterprise_policy();
        let kind = if opts.semantic {
            CliKind::Semantic
        } else {
            match &opts.kind {
                Some(k) => CliKind::parse(k)?,
                None => infer_remote_cli_kind(left_raw, right_raw, opts.rich_doc),
            }
        };
        if kind == CliKind::Git {
            return Err("--kind git does not accept remote:// URIs".into());
        }
        if opts.linked_html.is_some() && kind != CliKind::Folder {
            return Err("--linked-html is only supported for folder comparisons".into());
        }
        if format == Some(ReportFormat::Redline) && !matches!(kind, CliKind::Text | CliKind::Document)
        {
            return Err(
                "--format redline is only supported for text and document comparisons".into(),
            );
        }
        if docx_redline_path.is_some() && !matches!(kind, CliKind::Text | CliKind::Document) {
            return Err(
                "--docx-redline is only supported for text and document comparisons".into(),
            );
        }
        let out = if kind == CliKind::Folder {
            let left_src = resolve_cli_side_source(left_raw, &ws, portable, &policy)?;
            let right_src = resolve_cli_side_source(right_raw, &ws, portable, &policy)?;
            let folder_opts = build_folder_compare_options(&rules, opts);
            let cmp =
                compare_sides_with_remote_cancellable(left_src, right_src, &folder_opts, None, None)?;
            if let Some(ref linked_raw) = opts.linked_html {
                let linked_out = resolve_cli_path(linked_raw)?;
                let linked_res = export_linked_folder_html_report(&cmp, &linked_out, "en", 200)
                    .map_err(|e| e.to_string())?;
                linked_written = Some(linked_res.index_html_path);
            }
            format_folder_compare_outcome(left_raw, right_raw, &cmp, format)
        } else {
            let l_mat = materialize_cli_side(left_raw, &ws, portable, &policy)?;
            let r_mat = materialize_cli_side(right_raw, &ws, portable, &policy)?;
            match kind {
                CliKind::Text => run_text_or_document(
                    l_mat.as_path(),
                    r_mat.as_path(),
                    left_raw,
                    right_raw,
                    &rules,
                    format,
                    opts.pdf_password.as_deref(),
                    false,
                    opts.rich_doc,
                    opts.ocr,
                    docx_redline_path.as_deref(),
                )?,
                CliKind::Document => run_text_or_document(
                    l_mat.as_path(),
                    r_mat.as_path(),
                    left_raw,
                    right_raw,
                    &rules,
                    format,
                    opts.pdf_password.as_deref(),
                    true,
                    opts.rich_doc,
                    opts.ocr,
                    docx_redline_path.as_deref(),
                )?,
                CliKind::Semantic => {
                    run_semantic(l_mat.as_path(), r_mat.as_path(), left_raw, right_raw, format)?
                }
                CliKind::Table => run_table(
                    l_mat.as_path(),
                    r_mat.as_path(),
                    left_raw,
                    right_raw,
                    &rules,
                    opts.sort_before_compare,
                    &opts.fixed_widths,
                    format,
                )?,
                CliKind::Hex => {
                    run_hex(l_mat.as_path(), r_mat.as_path(), left_raw, right_raw, format)?
                }
                CliKind::Picture => run_picture(
                    l_mat.as_path(),
                    r_mat.as_path(),
                    left_raw,
                    right_raw,
                    &rules,
                    format,
                )?,
                CliKind::Registry => {
                    let l_s = display(l_mat.as_path());
                    let r_s = display(r_mat.as_path());
                    run_registry(&l_s, &r_s, left_raw, right_raw, format)?
                }
                CliKind::Info => {
                    run_file_info(l_mat.as_path(), r_mat.as_path(), left_raw, right_raw, format)?
                }
                CliKind::Folder | CliKind::Git => unreachable!(),
            }
        };
        (kind, left_raw.to_string(), right_raw.to_string(), out)
    } else {
        let is_reg_hint = |raw: &str| {
            crate::shell_integration::is_reg_file_path(raw) || is_live_registry_path(raw)
        };
        let kind = if opts.semantic {
            CliKind::Semantic
        } else {
            match &opts.kind {
                Some(k) => CliKind::parse(k)?,
                None => {
                    if is_reg_hint(left_raw) && is_reg_hint(right_raw) {
                        CliKind::Registry
                    } else {
                        let l = resolve_cli_path(left_raw)?;
                        let r = resolve_cli_path(right_raw)?;
                        if opts.rich_doc
                            || document_format_of_path(&l).is_some()
                            || document_format_of_path(&r).is_some()
                        {
                            CliKind::Document
                        } else if is_version_or_audio_path(&l) && is_version_or_audio_path(&r) {
                            CliKind::Info
                        } else {
                            CliKind::from_session(detect_session_kind(&l, &r, None))
                        }
                    }
                }
            }
        };

        if opts.linked_html.is_some() && kind != CliKind::Folder {
            return Err("--linked-html is only supported for folder comparisons".into());
        }
        if format == Some(ReportFormat::Redline) && !matches!(kind, CliKind::Text | CliKind::Document)
        {
            return Err(
                "--format redline is only supported for text and document comparisons".into(),
            );
        }
        if docx_redline_path.is_some() && !matches!(kind, CliKind::Text | CliKind::Document) {
            return Err(
                "--docx-redline is only supported for text and document comparisons".into(),
            );
        }

        if kind == CliKind::Registry {
            let resolve_reg_side = |raw: &str, side_name: &str| -> Result<String, String> {
                if is_live_registry_path(raw) {
                    return Ok(raw.trim().to_string());
                }
                let p = resolve_cli_path(raw)?;
                if !p.exists() {
                    return Err(format!("{side_name} path not found: {raw}"));
                }
                Ok(display(&p))
            };
            let left_src = resolve_reg_side(left_raw, "left")?;
            let right_src = resolve_reg_side(right_raw, "right")?;
            let out = run_registry(&left_src, &right_src, &left_src, &right_src, format)?;
            (kind, left_src, right_src, out)
        } else {
            let left: PathBuf = resolve_cli_path(left_raw)?;
            if !left.exists() {
                return Err(format!("left path not found: {left_raw}"));
            }
            let left_disp = display(&left);
            if kind == CliKind::Git {
                let extra_ref = opts.positional.get(2).map(String::as_str);
                let out = run_git(&left, right_raw, extra_ref, format)?;
                (kind, left_disp, right_raw.to_string(), out)
            } else {
                let right: PathBuf = resolve_cli_path(right_raw)?;
                if !right.exists() {
                    return Err(format!("right path not found: {right_raw}"));
                }
                let right_disp = display(&right);
                let out = match kind {
                    CliKind::Text => run_text_or_document(
                        &left,
                        &right,
                        &left_disp,
                        &right_disp,
                        &rules,
                        format,
                        opts.pdf_password.as_deref(),
                        false,
                        opts.rich_doc,
                        opts.ocr,
                        docx_redline_path.as_deref(),
                    )?,
                    CliKind::Document => run_text_or_document(
                        &left,
                        &right,
                        &left_disp,
                        &right_disp,
                        &rules,
                        format,
                        opts.pdf_password.as_deref(),
                        true,
                        opts.rich_doc,
                        opts.ocr,
                        docx_redline_path.as_deref(),
                    )?,
                    CliKind::Semantic => {
                        run_semantic(&left, &right, &left_disp, &right_disp, format)?
                    }
                    CliKind::Folder => {
                        let (outcome, cmp) = run_folder(&left, &right, &rules, opts, format)?;
                        if let Some(ref linked_raw) = opts.linked_html {
                            let linked_out = resolve_cli_path(linked_raw)?;
                            let linked_res =
                                export_linked_folder_html_report(&cmp, &linked_out, "en", 200)
                                    .map_err(|e| e.to_string())?;
                            linked_written = Some(linked_res.index_html_path);
                        }
                        outcome
                    }
                    CliKind::Table => run_table(
                        &left,
                        &right,
                        &left_disp,
                        &right_disp,
                        &rules,
                        opts.sort_before_compare,
                        &opts.fixed_widths,
                        format,
                    )?,
                    CliKind::Hex => run_hex(&left, &right, &left_disp, &right_disp, format)?,
                    CliKind::Picture => {
                        run_picture(&left, &right, &left_disp, &right_disp, &rules, format)?
                    }
                    CliKind::Info => {
                        run_file_info(&left, &right, &left_disp, &right_disp, format)?
                    }
                    CliKind::Git | CliKind::Registry => unreachable!(),
                };
                (kind, left_disp, right_disp, out)
            }
        }
    };

    let final_report_content = match format {
        Some(f) if f.is_structured() => {
            let structured = CliStructuredSummary {
                tool: "ClearDiff".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                kind: kind.label().into(),
                left: left_label,
                right: right_label,
                identical: run_out.identical,
                summary: run_out.summary.clone(),
                finding_count: run_out.findings.len(),
                findings: run_out.findings,
            };
            Some(render_structured_report(f, &structured)?)
        }
        _ => run_out.report,
    };

    let written = if let Some(content) = final_report_content {
        write_cli_report_output(opts, &content)?
    } else if let Some(ref docx_p) = docx_redline_path {
        Some(display(docx_p))
    } else {
        linked_written
    };

    Ok(HeadlessOutcome {
        identical: run_out.identical,
        summary: format!("[{}] {}", kind.label(), run_out.summary),
        report: written,
    })
}

pub const HELP_TEXT: &str = "ClearDiff command line

GUI:
  ClearDiff <left> <right> [base] [output]     open a compare (or 3-way merge) window
  ClearDiff <baseline.cdsnap> [dir]            open Folder Compare with snapshot preloaded
  ClearDiff <certificate.cdlic>                verify & open license activation dialog

Headless Compare (no window, for CI):
  ClearDiff --report <out.(html|patch|diff|csv|json|xml|sarif)|-> [options] <left> <right>
  ClearDiff --format <json|junit|sarif> [--report <out>] [options] <left> <right>
  ClearDiff --exit-code [--quiet] [options] <left> <right>
  (Supports saved remote://<profile_id>/<subpath> URIs for folder/file compare & sync)

Headless Sync / 3-Way Merge / Patch Apply / Batch Script / Snapshot:
  ClearDiff --sync <update-lr|update-rl|mirror-lr|mirror-rl|two-way> [--dry-run] <leftDir> <rightDir>
  ClearDiff --merge <left> <base> <right> --output <out> [--conflict-policy markers|ours|theirs|fail]
  ClearDiff --apply-patch <patchFile> <targetFile|targetDir> [--output <out>] [--fuzz N] [--reverse] [--dry-run] [--format json|junit|sarif]
  ClearDiff --script <script.cdscript> [arg1 arg2 ...]   (or: ClearDiff @script.cdscript [args...])
  ClearDiff --session \"<savedSessionName>\" [--report <out.html|csv|patch|json|xml|sarif>] [--exit-code]
  ClearDiff --snapshot <folder> --output <baseline.cdsnap>

License Management (Offline Ed25519):
  ClearDiff --license-status
  ClearDiff --activate-license <certificate.cdlic|CLEARDIFF1...>

Options:
  --kind <text|document|semantic|folder|table|hex|picture|git|registry|version|audio>   force compare type (default: auto-detect)
  --semantic              compare source files structurally by symbols (ignores cosmetic-only edits)
  --semantic-merge        use tree-aware structured 3-way merge (JSON/YAML/XML/TOML) with --merge
  --word-merge            enable intra-line word-level auto-merge for non-overlapping 3-way line edits
  --docx-redline <out.docx>    export native Word tracked-changes redline document
  --stateful-sync         persist and consult two-way sync state database for deletion propagation
  --win-attrs             compare and synchronize Windows RHSA file attributes
  --max-bps <bytes/sec>   cap folder sync copy bandwidth in bytes per second
  --generate-manifest <sha256|md5|crc32>  generate checksum manifest for <folder>
  --verify-manifest <file>     verify <folder> against checksum manifest file
  --schema-diff           compare two SQLite database schemas and emit migration SQL
  --binary-patch <ips|bps>     create (or with --apply-patch, apply) IPS/BPS binary patch
  --respect-gitignore     respect root and nested .gitignore rules during folder compare and sync
  --sync-conflict <skip|keep-newer|keep-larger|rename-both>  bidirectional sync conflict policy
  --cross-format          compare structured configs across JSON, YAML, TOML, and INI formats
  --image-gallery <out.html>   compare two image folders and export visual regression gallery HTML
  --doc-struct            compare document structural metadata (headings, counts, links, media)
  --ignore-columns <r>    ignore 1-based text column ranges (e.g. 1-23,80-100)
  --alignment-override <L=>R>  folder alignment rewrite pattern (repeatable, e.g. \"*.old=>*.new\")
  --ignore-folder-structure    flatten folder hierarchy and match files by basename
  --compare-xattr         compare file extended attributes / NTFS alternate data streams
  --ignore-dst            ignore ±1 hour daylight saving time timestamp shifts in folder compare
  --tz-offset <hours>     apply timezone hour offset (-24..=24) to left folder timestamps
  --verify-copy           verify post-copy SHA-256 integrity during folder sync
  --sort-before-compare   deterministically sort table rows before diffing
  --fixed-widths <w1,...> split plain-text table files using fixed character column widths
  --linked-html <out.html>     export linked drill-down folder HTML report bundle
  --rich-doc              include Office headings, styles, merged table spans & embedded media manifest
  --ocr                   enable local offline OCR fallback for scanned PDFs/images (or OCR a single file)
  --list-mtp              list attached portable / MTP / USB storage devices as JSON and exit
  --pdf-password <pwd>    password for decrypting encrypted PDF documents
  --rules <r1,r2,...>     ignore-case, ignore-ws, ignore-ws-change, ignore-leading-ws,
                          ignore-trailing-ws, ignore-blank-lines, ignore-comments,
                          ignore-numbers, ignore-strings, ignore-keywords, ignore-identifiers,
                          strict-eol, patience, histogram, unimportant=<regex>,
                          folder criteria: timestamp|binary|crc32|sha256|rules,
                          table: key=<col>[+<col>], tolerance=<n>; picture: tolerance=<0-255>, ignore-alpha
  --include <globs>       folder compare/sync include masks (comma separated)
  --exclude <globs>       folder compare/sync extra exclude masks (comma separated)
  --format <html|redline|patch|csv|json|junit|sarif>  report format (writes to stdout if --report is omitted)
  --dry-run               simulate sync/merge/patch without modifying files on disk
  --permanent-delete      bypass Recycle Bin during --sync/--merge (blocked if enterprise policy locks it)
  --quiet, -q             print nothing (except output written to '-')
  --exit-code             exit 0 = identical/clean, 1 = different/conflicts, 2 = error
  --version, -V           print the version
  --help, -h              show this help

Examples:
  ClearDiff --kind document --report diff.html old.docx new.docx
  ClearDiff --kind registry --format sarif --report reg.sarif --exit-code a.reg b.reg
  ClearDiff --linked-html folder-report.html --compare-xattr old/ new/
  ClearDiff --format sarif --report diff.sarif --exit-code old/ new/
  ClearDiff --format junit --report ci.xml left.txt right.txt
  ClearDiff --apply-patch release.patch ./project --dry-run --format json
  ClearDiff --kind git --report out.patch <repo> <leftRef>..<rightRef>
  ClearDiff --sync update-lr --exclude \"node_modules,target\" src/ dst/
  ClearDiff --merge --semantic-merge ours.json base.json theirs.json --output merged.json --conflict-policy fail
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
        if cfg!(feature = "mac-app-store") {
            eprintln!("ClearDiff license error: external license activation is not used in the Mac App Store edition");
            return Some(EXIT_ERROR);
        }
        let ws = default_cli_workspace_dir();
        let resolved_candidate = resolve_cli_path(raw_lic).ok();
        let content = if let Some(ref lic_path) = resolved_candidate.filter(|p| p.is_file()) {
            const MAX_CLI_LICENSE_BYTES: u64 = 64 * 1024;
            let read_res: Result<String, String> = (|| {
                use std::io::Read as _;
                let f = std::fs::File::open(lic_path).map_err(|e| e.to_string())?;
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

    #[test]
    fn generates_json_junit_and_sarif_v21_reports_and_parses_format_flag() {
        assert!(wants_headless(&s(&["--format", "json", "a.txt", "b.txt"])));
        assert!(wants_headless(&s(&["--format=sarif", "a.txt", "b.txt"])));
        assert_eq!(ReportFormat::parse("json").unwrap(), ReportFormat::Json);
        assert_eq!(ReportFormat::parse("junit").unwrap(), ReportFormat::Junit);
        assert_eq!(ReportFormat::parse("sarif").unwrap(), ReportFormat::Sarif);
        assert_eq!(ReportFormat::from_path("out.json").unwrap(), ReportFormat::Json);
        assert_eq!(ReportFormat::from_path("out.xml").unwrap(), ReportFormat::Junit);
        assert_eq!(ReportFormat::from_path("out.sarif").unwrap(), ReportFormat::Sarif);

        let dir =
            std::env::temp_dir().join(format!("cleardiff_cli_v18_fmt_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let left = dir.join("old.txt");
        let right = dir.join("new.txt");
        std::fs::write(&left, "alpha\nbeta\ngamma\n").unwrap();
        std::fs::write(&right, "alpha\nBETA\ngamma\n").unwrap();

        let json_out = dir.join("summary.json");
        let json_res = run_compare(&CliOptions {
            format: Some("json".into()),
            report: Some(json_out.to_string_lossy().into_owned()),
            positional: vec![
                left.to_string_lossy().into_owned(),
                right.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(!json_res.identical);
        let json_val: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&json_out).unwrap()).unwrap();
        assert_eq!(json_val["tool"], "ClearDiff");
        assert_eq!(json_val["identical"], false);
        assert!(json_val["findingCount"].as_u64().unwrap() >= 1);

        let junit_out = dir.join("results.xml");
        let junit_res = run_compare(&CliOptions {
            format: Some("junit".into()),
            report: Some(junit_out.to_string_lossy().into_owned()),
            positional: vec![
                left.to_string_lossy().into_owned(),
                right.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(!junit_res.identical);
        let junit_xml = std::fs::read_to_string(&junit_out).unwrap();
        assert!(junit_xml.contains("<testsuites"), "{junit_xml}");
        assert!(junit_xml.contains("<testsuite name=\"cleardiff.text\""), "{junit_xml}");
        assert!(junit_xml.contains("<failure "), "{junit_xml}");

        let sarif_out = dir.join("results.sarif");
        let sarif_res = run_compare(&CliOptions {
            format: Some("sarif".into()),
            report: Some(sarif_out.to_string_lossy().into_owned()),
            positional: vec![
                left.to_string_lossy().into_owned(),
                right.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(!sarif_res.identical);
        let sarif_val: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&sarif_out).unwrap()).unwrap();
        assert_eq!(sarif_val["version"], "2.1.0");
        assert!(sarif_val["$schema"].as_str().unwrap().contains("sarif-2.1.0"));
        assert!(!sarif_val["runs"][0]["results"].as_array().unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_patch_supports_directory_batch_dry_run_reverse_and_structured_reports() {
        let dir =
            std::env::temp_dir().join(format!("cleardiff_cli_dirpatch_{}", uuid::Uuid::new_v4()));
        let proj = dir.join("proj");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(proj.join("a.txt"), "hello\nworld\n").unwrap();
        let patch_path = dir.join("batch.patch");
        std::fs::write(
            &patch_path,
            concat!(
                "--- a/a.txt\n",
                "+++ b/a.txt\n",
                "@@ -1,2 +1,2 @@\n",
                " hello\n",
                "-world\n",
                "+cleardiff\n",
                "--- /dev/null\n",
                "+++ b/added.txt\n",
                "@@ -0,0 +1,1 @@\n",
                "+created line\n",
            ),
        )
        .unwrap();

        // 1. CLI parsing with --apply-patch --dry-run --reverse --format json
        let parsed = parse_args(&s(&[
            "--apply-patch",
            "--dry-run",
            "--format",
            "json",
            &patch_path.to_string_lossy(),
            &proj.to_string_lossy(),
        ]))
        .unwrap();
        assert!(parsed.apply_patch && parsed.dry_run);
        assert_eq!(parsed.format.as_deref(), Some("json"));

        // 2. Dry run leaves directory untouched and writes valid JSON report
        let dry_report = dir.join("dry.json");
        let dry_res = run_compare(&CliOptions {
            apply_patch: true,
            dry_run: true,
            format: Some("json".into()),
            report: Some(dry_report.to_string_lossy().into_owned()),
            positional: vec![
                patch_path.to_string_lossy().into_owned(),
                proj.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(dry_res.identical, "{}", dry_res.summary);
        assert_eq!(std::fs::read_to_string(proj.join("a.txt")).unwrap(), "hello\nworld\n");
        assert!(!proj.join("added.txt").exists());
        let dry_json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&dry_report).unwrap()).unwrap();
        assert_eq!(dry_json["identical"], true);

        // 3. Real batch apply mutates existing + creates new file
        let apply_res = run_compare(&CliOptions {
            apply_patch: true,
            positional: vec![
                patch_path.to_string_lossy().into_owned(),
                proj.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(apply_res.identical, "{}", apply_res.summary);
        assert_eq!(
            std::fs::read_to_string(proj.join("a.txt")).unwrap(),
            "hello\ncleardiff\n"
        );
        assert_eq!(
            std::fs::read_to_string(proj.join("added.txt")).unwrap(),
            "created line\n"
        );

        // 4. Reverse batch apply cleanly reverts both files
        let rev_res = run_compare(&CliOptions {
            apply_patch: true,
            reverse: true,
            positional: vec![
                patch_path.to_string_lossy().into_owned(),
                proj.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(rev_res.identical, "{}", rev_res.summary);
        assert_eq!(std::fs::read_to_string(proj.join("a.txt")).unwrap(), "hello\nworld\n");
        assert!(!proj.join("added.txt").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_v110_flags_and_runs_registry_semantic_merge_and_linked_html() {
        assert!(wants_headless(&s(&[
            "--linked-html",
            "report.html",
            "left/",
            "right/"
        ])));
        assert!(wants_headless(&s(&[
            "--merge",
            "--semantic-merge",
            "l.json",
            "b.json",
            "r.json",
            "--output",
            "out.json"
        ])));

        let parsed = parse_args(&s(&[
            "--kind",
            "registry",
            "--ignore-columns",
            "1-23,80-100",
            "--alignment-override",
            "*.old=>*.new",
            "--alignment-override=v1_*=>v2_*",
            "--ignore-folder-structure",
            "--compare-xattr",
            "--sort-before-compare",
            "--linked-html",
            "linked.html",
            "--semantic-merge",
            "a.reg",
            "b.reg",
        ]))
        .unwrap();
        assert_eq!(parsed.kind.as_deref(), Some("registry"));
        assert_eq!(parsed.ignore_columns, vec![(1, 23), (80, 100)]);
        assert_eq!(parsed.alignment_overrides.len(), 2);
        assert_eq!(parsed.alignment_overrides[0].left_pattern, "*.old");
        assert_eq!(parsed.alignment_overrides[0].right_pattern, "*.new");
        assert_eq!(parsed.alignment_overrides[1].left_pattern, "v1_*");
        assert_eq!(parsed.alignment_overrides[1].right_pattern, "v2_*");
        assert!(parsed.ignore_folder_structure);
        assert!(parsed.compare_xattr);
        assert!(parsed.sort_before_compare);
        assert_eq!(parsed.linked_html.as_deref(), Some("linked.html"));
        assert!(parsed.semantic_merge);
        assert!(parse_args(&s(&["--ignore-columns", "0-5"])).is_err());
        assert!(parse_args(&s(&["--ignore-columns", "10-5"])).is_err());
        assert!(parse_args(&s(&["--alignment-override", "missing_arrow"])).is_err());

        let dir =
            std::env::temp_dir().join(format!("cleardiff_cli_v110_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        // 1. --kind registry with json/junit/sarif/html reports + identical vs differing
        let reg_l = dir.join("left.reg");
        let reg_r = dir.join("right.reg");
        let reg_same = dir.join("same.reg");
        let reg_base_txt = "Windows Registry Editor Version 5.00\r\n\r\n[HKEY_CURRENT_USER\\Software\\ClearDiffTest]\r\n\"Host\"=\"prod\"\r\n\"Port\"=dword:00001f90\r\n";
        let reg_diff_txt = "Windows Registry Editor Version 5.00\r\n\r\n[HKEY_CURRENT_USER\\Software\\ClearDiffTest]\r\n\"Host\"=\"stage\"\r\n\"Port\"=dword:00001f90\r\n\"Extra\"=\"yes\"\r\n";
        std::fs::write(&reg_l, reg_base_txt).unwrap();
        std::fs::write(&reg_same, reg_base_txt).unwrap();
        std::fs::write(&reg_r, reg_diff_txt).unwrap();

        let reg_eq = run_compare(&CliOptions {
            kind: Some("registry".into()),
            positional: vec![
                reg_l.to_string_lossy().into_owned(),
                reg_same.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(reg_eq.identical, "{}", reg_eq.summary);

        let reg_json = dir.join("reg.json");
        let reg_diff = run_compare(&CliOptions {
            kind: Some("registry".into()),
            format: Some("json".into()),
            report: Some(reg_json.to_string_lossy().into_owned()),
            positional: vec![
                reg_l.to_string_lossy().into_owned(),
                reg_r.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(!reg_diff.identical, "{}", reg_diff.summary);
        let reg_json_val: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&reg_json).unwrap()).unwrap();
        assert_eq!(reg_json_val["kind"], "registry");
        assert_eq!(reg_json_val["identical"], false);
        assert!(reg_json_val["findingCount"].as_u64().unwrap() >= 2);

        let reg_sarif = dir.join("reg.sarif");
        let reg_sarif_res = run_compare(&CliOptions {
            kind: Some("registry".into()),
            format: Some("sarif".into()),
            report: Some(reg_sarif.to_string_lossy().into_owned()),
            positional: vec![
                reg_l.to_string_lossy().into_owned(),
                reg_r.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(!reg_sarif_res.identical);
        let sarif_body = std::fs::read_to_string(&reg_sarif).unwrap();
        assert!(sarif_body.contains("cleardiff.registry.modified"), "{sarif_body}");

        let reg_html = dir.join("reg.html");
        let reg_html_res = run_compare(&CliOptions {
            kind: Some("registry".into()),
            report: Some(reg_html.to_string_lossy().into_owned()),
            positional: vec![
                reg_l.to_string_lossy().into_owned(),
                reg_r.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(!reg_html_res.identical);
        assert!(std::fs::read_to_string(&reg_html).unwrap().contains("ClearDiffTest"));

        // 2. --ignore-columns ignores timestamp prefix columns 1-20
        let log_l = dir.join("log_l.txt");
        let log_r = dir.join("log_r.txt");
        std::fs::write(&log_l, "2026-01-01 10:00:01 INFO boot ok\n").unwrap();
        std::fs::write(&log_r, "2026-12-29 23:59:59 INFO boot ok\n").unwrap();
        let log_res = run_compare(&CliOptions {
            ignore_columns: vec![(1, 20)],
            positional: vec![
                log_l.to_string_lossy().into_owned(),
                log_r.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(log_res.identical, "{}", log_res.summary);

        // 3. --sort-before-compare aligns reordered CSV rows
        let csv_l = dir.join("t_l.csv");
        let csv_r = dir.join("t_r.csv");
        std::fs::write(&csv_l, "id,name\n2,Beta\n1,Alpha\n").unwrap();
        std::fs::write(&csv_r, "id,name\n1,Alpha\n2,Beta\n").unwrap();
        let tbl_res = run_compare(&CliOptions {
            kind: Some("table".into()),
            sort_before_compare: true,
            positional: vec![
                csv_l.to_string_lossy().into_owned(),
                csv_r.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(tbl_res.identical, "{}", tbl_res.summary);

        // 4. --alignment-override + --ignore-folder-structure + --compare-xattr + --linked-html
        let fl = dir.join("fl");
        let fr = dir.join("fr");
        std::fs::create_dir_all(fl.join("sub_a")).unwrap();
        std::fs::create_dir_all(fr.join("sub_b")).unwrap();
        std::fs::write(fl.join("sub_a").join("app.old"), "same\n").unwrap();
        std::fs::write(fr.join("sub_b").join("app.new"), "same\n").unwrap();
        let flat_res = run_compare(&CliOptions {
            kind: Some("folder".into()),
            rules: vec!["binary".into()],
            ignore_folder_structure: true,
            compare_xattr: true,
            alignment_overrides: vec![AlignmentOverrideRule {
                left_pattern: "*.old".into(),
                right_pattern: "*.new".into(),
                enabled: true,
            }],
            positional: vec![
                fl.to_string_lossy().into_owned(),
                fr.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(flat_res.identical, "{}", flat_res.summary);

        let dl = dir.join("dl");
        let dr = dir.join("dr");
        std::fs::create_dir_all(&dl).unwrap();
        std::fs::create_dir_all(&dr).unwrap();
        std::fs::write(dl.join("cfg.txt"), "v=1\n").unwrap();
        std::fs::write(dr.join("cfg.txt"), "v=2\n").unwrap();
        let linked_out = dir.join("bundle.html");
        let linked_res = run_compare(&CliOptions {
            kind: Some("folder".into()),
            linked_html: Some(linked_out.to_string_lossy().into_owned()),
            positional: vec![
                dl.to_string_lossy().into_owned(),
                dr.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(!linked_res.identical);
        assert!(linked_out.is_file());
        assert!(dir.join("bundle_files").is_dir());

        // 5. --merge --semantic-merge cleanly merges reordered JSON keys
        let jl = dir.join("left.json");
        let jb = dir.join("base.json");
        let jr = dir.join("right.json");
        let jo = dir.join("merged.json");
        std::fs::write(&jb, "{\"a\": 1, \"b\": 2}\n").unwrap();
        std::fs::write(&jl, "{\"b\": 2, \"a\": 10}\n").unwrap();
        std::fs::write(&jr, "{\"a\": 1, \"b\": 20}\n").unwrap();
        let sem_merge_res = run_compare(&CliOptions {
            merge: true,
            semantic_merge: true,
            output: Some(jo.to_string_lossy().into_owned()),
            positional: vec![
                jl.to_string_lossy().into_owned(),
                jb.to_string_lossy().into_owned(),
                jr.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(sem_merge_res.identical, "{}", sem_merge_res.summary);
        let merged_json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&jo).unwrap()).unwrap();
        assert_eq!(merged_json["a"], 10);
        assert_eq!(merged_json["b"], 20);

        // Divergent edit triggers --conflict-policy fail
        let jr_conflict = dir.join("right_conflict.json");
        std::fs::write(&jr_conflict, "{\"a\": 99, \"b\": 2}\n").unwrap();
        let conflict_err = run_compare(&CliOptions {
            merge: true,
            semantic_merge: true,
            conflict_policy: Some("fail".into()),
            output: Some(jo.to_string_lossy().into_owned()),
            positional: vec![
                jl.to_string_lossy().into_owned(),
                jb.to_string_lossy().into_owned(),
                jr_conflict.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        });
        assert!(conflict_err.is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_v111_flags_rules_redline_picture_html_and_batch_script_runner() {
        // 1. New CLI flags & rules parsing
        let parsed = parse_args(&s(&[
            "--format",
            "redline",
            "--rules",
            "ignore-strings,ignore-keywords,ignore-identifiers",
            "--ignore-dst",
            "--tz-offset",
            "-8",
            "--verify-copy",
            "--fixed-widths",
            "6,12,8",
            "a.txt",
            "b.txt",
        ]))
        .unwrap();
        assert_eq!(parsed.format.as_deref(), Some("redline"));
        assert!(parsed.ignore_dst_one_hour);
        assert_eq!(parsed.timezone_offset_hours, -8);
        assert!(parsed.verify_after_copy);
        assert_eq!(parsed.fixed_widths, vec![6, 12, 8]);

        let rules = parse_rules(&parsed.rules).unwrap();
        assert!(rules.text.ignore_strings);
        assert!(rules.text.ignore_keywords);
        assert!(rules.text.ignore_identifiers);
        assert_eq!(ReportFormat::parse("redline").unwrap(), ReportFormat::Redline);

        assert!(parse_args(&s(&["--tz-offset", "30"])).is_err());
        assert!(parse_args(&s(&["--fixed-widths", "0,5"])).is_err());

        let dir =
            std::env::temp_dir().join(format!("cleardiff_cli_v111_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        // 2. --rules ignore-strings + --format redline end-to-end
        let code_l = dir.join("code_l.js");
        let code_r = dir.join("code_r.js");
        std::fs::write(&code_l, "const msg = \"hello\";\nreturn 1;\n").unwrap();
        std::fs::write(&code_r, "const msg = \"world\";\nreturn 1;\n").unwrap();
        let redline_out = dir.join("redline.html");
        let redline_res = run_compare(&CliOptions {
            format: Some("redline".into()),
            report: Some(redline_out.to_string_lossy().into_owned()),
            rules: vec!["ignore-strings".into()],
            positional: vec![
                code_l.to_string_lossy().into_owned(),
                code_r.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(redline_res.identical, "{}", redline_res.summary);
        let redline_html = std::fs::read_to_string(&redline_out).unwrap();
        assert!(redline_html.contains("ClearDiff Document Redline Report"));

        // 3. --fixed-widths table compare end-to-end
        let fw_l = dir.join("fw_l.txt");
        let fw_r = dir.join("fw_r.txt");
        std::fs::write(&fw_l, "ID  NAME    \n01  Alice   \n").unwrap();
        std::fs::write(&fw_r, "ID  NAME    \n01  Bob     \n").unwrap();
        let fw_csv = dir.join("fw.csv");
        let fw_res = run_compare(&CliOptions {
            kind: Some("table".into()),
            fixed_widths: vec![4, 8],
            report: Some(fw_csv.to_string_lossy().into_owned()),
            positional: vec![
                fw_l.to_string_lossy().into_owned(),
                fw_r.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(!fw_res.identical);
        assert!(std::fs::read_to_string(&fw_csv).unwrap().contains("Alice"));

        // 4. --kind picture --report out.html uses rich localized image HTML report with SSIM/PSNR
        let img_l = dir.join("img_l.png");
        let img_r = dir.join("img_r.png");
        let mut buf_l = image::RgbaImage::from_pixel(16, 16, image::Rgba([20, 40, 60, 255]));
        let mut buf_r = buf_l.clone();
        buf_l.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        buf_r.put_pixel(0, 0, image::Rgba([0, 255, 0, 255]));
        buf_l.save(&img_l).unwrap();
        buf_r.save(&img_r).unwrap();
        let pic_html = dir.join("pic.html");
        let pic_res = run_compare(&CliOptions {
            kind: Some("picture".into()),
            report: Some(pic_html.to_string_lossy().into_owned()),
            positional: vec![
                img_l.to_string_lossy().into_owned(),
                img_r.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(!pic_res.identical);
        let pic_body = std::fs::read_to_string(&pic_html).unwrap();
        assert!(pic_body.contains("ClearDiff Image Compare Report"), "{pic_body}");
        assert!(pic_body.contains("SSIM") && pic_body.contains("PSNR"), "{pic_body}");

        // 5. execute_batch_script_text covering ignore-dst, tz-offset, verify-copy,
        //    sync, sync-report, redline-report, table-report, and error capture
        let sl = dir.join("script_l");
        let sr = dir.join("script_r");
        std::fs::create_dir_all(&sl).unwrap();
        std::fs::create_dir_all(&sr).unwrap();
        std::fs::write(sl.join("doc.txt"), "alpha\nbeta\n").unwrap();
        std::fs::write(sr.join("doc.txt"), "alpha\nBETA\n").unwrap();
        std::fs::write(sl.join("only_l.txt"), "payload").unwrap();

        let sync_html = dir.join("sync_report.html");
        let script_redline = dir.join("script_redline.html");
        let script_table_html = dir.join("script_table.html");
        let script_txt = format!(
            "ignore-dst on\n\
             tz-offset 1\n\
             verify-copy on\n\
             load \"{}\" \"{}\"\n\
             sync update-lr\n\
             sync-report \"{}\"\n\
             load \"{}\" \"{}\"\n\
             redline-report \"{}\"\n\
             fixed-widths 4,8\n\
             load \"{}\" \"{}\"\n\
             table-report \"{}\"\n",
            sl.display().to_string().replace('\\', "/"),
            sr.display().to_string().replace('\\', "/"),
            sync_html.display().to_string().replace('\\', "/"),
            sl.join("doc.txt").display().to_string().replace('\\', "/"),
            sr.join("doc.txt").display().to_string().replace('\\', "/"),
            script_redline.display().to_string().replace('\\', "/"),
            fw_l.display().to_string().replace('\\', "/"),
            fw_r.display().to_string().replace('\\', "/"),
            script_table_html.display().to_string().replace('\\', "/"),
        );
        let run_res = execute_batch_script_text(&script_txt, &[], false);
        assert!(run_res.ok, "errors={:?}, logs={:?}", run_res.errors, run_res.logs);
        assert_eq!(run_res.executed_steps, 4);
        assert!(run_res.errors.is_empty());
        assert!(sr.join("only_l.txt").is_file());
        assert!(sync_html.is_file());
        assert!(script_redline.is_file());
        assert!(script_table_html.is_file());
        assert!(std::fs::read_to_string(&sync_html).unwrap().contains("SHA-256"));

        // Invalid directive is captured safely into errors without panicking
        let bad_res = execute_batch_script_text("bogus-directive foo", &[], true);
        assert!(!bad_res.ok);
        assert_eq!(bad_res.exit_code, EXIT_ERROR);
        assert_eq!(bad_res.errors.len(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_and_executes_v112_cli_flags_end_to_end() {
        let s = |arr: &[&str]| arr.iter().map(|v| (*v).to_string()).collect::<Vec<_>>();

        // 1. Parse validation for all v1.12 flags
        let parsed = parse_args(&s(&[
            "--word-merge",
            "--docx-redline",
            "out.docx",
            "--stateful-sync",
            "--win-attrs",
            "--max-bps",
            "1048576",
            "--generate-manifest",
            "sha256",
            "--verify-manifest",
            "checksums.sha256",
            "--schema-diff",
            "--binary-patch",
            "bps",
            "a",
            "b",
        ]))
        .unwrap();
        assert!(parsed.word_merge);
        assert_eq!(parsed.docx_redline.as_deref(), Some("out.docx"));
        assert!(parsed.stateful_sync);
        assert!(parsed.win_attrs);
        assert_eq!(parsed.max_bps, Some(1_048_576));
        assert_eq!(parsed.generate_manifest.as_deref(), Some("sha256"));
        assert_eq!(parsed.verify_manifest.as_deref(), Some("checksums.sha256"));
        assert!(parsed.schema_diff);
        assert_eq!(parsed.binary_patch.as_deref(), Some("bps"));

        assert!(wants_headless(&s(&["--word-merge", "l", "b", "r"])));
        assert!(wants_headless(&s(&["--docx-redline", "out.docx", "l", "r"])));
        assert!(wants_headless(&s(&["--generate-manifest", "md5", "dir"])));
        assert!(wants_headless(&s(&["--verify-manifest", "m.txt", "dir"])));
        assert!(wants_headless(&s(&["--schema-diff", "a.db", "b.db"])));
        assert!(wants_headless(&s(&["--binary-patch", "ips", "a.bin", "b.bin"])));

        assert!(parse_args(&s(&["--max-bps", "0"])).is_err());
        assert!(parse_args(&s(&["--generate-manifest", "bogus"])).is_err());
        assert!(parse_args(&s(&["--binary-patch", "xdelta"])).is_err());

        let dir =
            std::env::temp_dir().join(format!("cleardiff_cli_v112_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        // 2. --word-merge resolves non-overlapping intra-line edits cleanly
        let m_base = dir.join("base.txt");
        let m_left = dir.join("left.txt");
        let m_right = dir.join("right.txt");
        let m_out = dir.join("merged.txt");
        std::fs::write(&m_base, "alpha beta gamma\n").unwrap();
        std::fs::write(&m_left, "ALPHA beta gamma\n").unwrap();
        std::fs::write(&m_right, "alpha beta GAMMA\n").unwrap();
        let merge_res = run_compare(&CliOptions {
            merge: true,
            word_merge: true,
            output: Some(m_out.to_string_lossy().into_owned()),
            positional: vec![
                m_left.to_string_lossy().into_owned(),
                m_base.to_string_lossy().into_owned(),
                m_right.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(merge_res.identical, "{}", merge_res.summary);
        assert!(merge_res.summary.contains("word-auto-merged=1"));
        assert_eq!(
            std::fs::read_to_string(&m_out).unwrap().trim(),
            "ALPHA beta GAMMA"
        );

        // 3. --docx-redline exports a valid tracked-changes .docx ZIP package
        let docx_out = dir.join("redline.docx");
        let docx_res = run_compare(&CliOptions {
            docx_redline: Some(docx_out.to_string_lossy().into_owned()),
            positional: vec![
                m_base.to_string_lossy().into_owned(),
                m_left.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(!docx_res.identical);
        let docx_bytes = std::fs::read(&docx_out).unwrap();
        assert!(docx_bytes.starts_with(b"PK\x03\x04"));
        assert!(docx_bytes.len() > 200);

        // 4. --generate-manifest & --verify-manifest end-to-end
        let mf_dir = dir.join("manifest_root");
        std::fs::create_dir_all(&mf_dir).unwrap();
        std::fs::write(mf_dir.join("hello.txt"), b"checksum-payload").unwrap();
        let mf_file = dir.join("hashes.sha256");
        let gen_res = run_compare(&CliOptions {
            generate_manifest: Some("sha256".into()),
            output: Some(mf_file.to_string_lossy().into_owned()),
            positional: vec![mf_dir.to_string_lossy().into_owned()],
            ..Default::default()
        })
        .unwrap();
        assert!(gen_res.identical);
        assert!(mf_file.is_file());

        let ver_ok = run_compare(&CliOptions {
            verify_manifest: Some(mf_file.to_string_lossy().into_owned()),
            positional: vec![mf_dir.to_string_lossy().into_owned()],
            ..Default::default()
        })
        .unwrap();
        assert!(ver_ok.identical, "{}", ver_ok.summary);

        // Tamper file and ensure verify reports mismatch
        std::fs::write(mf_dir.join("hello.txt"), b"tampered-payload").unwrap();
        let ver_bad = run_compare(&CliOptions {
            verify_manifest: Some(mf_file.to_string_lossy().into_owned()),
            positional: vec![mf_dir.to_string_lossy().into_owned()],
            ..Default::default()
        })
        .unwrap();
        assert!(!ver_bad.identical, "{}", ver_bad.summary);

        // 5. --binary-patch bps export + apply round-trip
        let bin_src = dir.join("src.bin");
        let bin_dst = dir.join("dst.bin");
        let bin_bps = dir.join("delta.bps");
        let bin_out = dir.join("rebuilt.bin");
        std::fs::write(&bin_src, b"HEADER-0001-PAYLOAD-AAAA").unwrap();
        std::fs::write(&bin_dst, b"HEADER-0002-PAYLOAD-BBBB-EXTRA").unwrap();
        let bp_exp = run_compare(&CliOptions {
            binary_patch: Some("bps".into()),
            output: Some(bin_bps.to_string_lossy().into_owned()),
            positional: vec![
                bin_src.to_string_lossy().into_owned(),
                bin_dst.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(!bp_exp.identical);
        assert!(bin_bps.is_file());

        let bp_app = run_compare(&CliOptions {
            binary_patch: Some("bps".into()),
            apply_patch: true,
            output: Some(bin_out.to_string_lossy().into_owned()),
            positional: vec![
                bin_bps.to_string_lossy().into_owned(),
                bin_src.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(bp_app.identical, "{}", bp_app.summary);
        assert_eq!(
            std::fs::read(&bin_out).unwrap(),
            b"HEADER-0002-PAYLOAD-BBBB-EXTRA"
        );

        // 6. --sync two-way --stateful-sync --win-attrs --max-bps
        let sync_l = dir.join("sync_l");
        let sync_r = dir.join("sync_r");
        std::fs::create_dir_all(&sync_l).unwrap();
        std::fs::create_dir_all(&sync_r).unwrap();
        std::fs::write(sync_l.join("item.txt"), b"initial").unwrap();
        let sync_res = run_compare(&CliOptions {
            sync_preset: Some("two-way".into()),
            stateful_sync: true,
            win_attrs: true,
            max_bps: Some(10 * 1024 * 1024),
            positional: vec![
                sync_l.to_string_lossy().into_owned(),
                sync_r.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(sync_res.identical, "{}", sync_res.summary);
        assert!(sync_r.join("item.txt").is_file());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_and_executes_v113_cli_flags_end_to_end() {
        let s = |arr: &[&str]| arr.iter().map(|v| (*v).to_string()).collect::<Vec<_>>();

        // 1. Parse validation & wants_headless for all v1.13 flags
        let parsed = parse_args(&s(&[
            "--respect-gitignore",
            "--sync-conflict",
            "rename-both",
            "--cross-format",
            "--image-gallery",
            "gallery.html",
            "--doc-struct",
            "left",
            "right",
        ]))
        .unwrap();
        assert!(parsed.respect_gitignore);
        assert_eq!(parsed.sync_conflict, Some(SyncConflictPolicy::RenameBoth));
        assert!(parsed.cross_format);
        assert_eq!(parsed.image_gallery.as_deref(), Some("gallery.html"));
        assert!(parsed.doc_struct);

        assert_eq!(
            parse_args(&s(&["--sync-conflict=skip"]))
                .unwrap()
                .sync_conflict,
            Some(SyncConflictPolicy::Skip)
        );
        assert_eq!(
            parse_args(&s(&["--sync-conflict=keep-newer"]))
                .unwrap()
                .sync_conflict,
            Some(SyncConflictPolicy::KeepNewer)
        );
        assert_eq!(
            parse_args(&s(&["--sync-conflict=keep-larger"]))
                .unwrap()
                .sync_conflict,
            Some(SyncConflictPolicy::KeepLarger)
        );
        assert!(parse_args(&s(&["--sync-conflict", "invalid-mode"])).is_err());

        assert!(wants_headless(&s(&["--cross-format", "a.yaml", "b.json"])));
        assert!(wants_headless(&s(&["--image-gallery", "out.html", "l", "r"])));
        assert!(wants_headless(&s(&["--doc-struct", "a.md", "b.md"])));

        let dir =
            std::env::temp_dir().join(format!("cleardiff_cli_v113_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        // 2. --respect-gitignore prunes ignored artifacts during folder compare
        let gi_l = dir.join("gi_left");
        let gi_r = dir.join("gi_right");
        std::fs::create_dir_all(gi_l.join("dist")).unwrap();
        std::fs::create_dir_all(gi_r.join("dist")).unwrap();
        std::fs::write(gi_l.join(".gitignore"), "dist/\n*.log\n").unwrap();
        std::fs::write(gi_r.join(".gitignore"), "dist/\n*.log\n").unwrap();
        std::fs::write(gi_l.join("app.txt"), "same").unwrap();
        std::fs::write(gi_r.join("app.txt"), "same").unwrap();
        std::fs::write(gi_l.join("dist").join("bundle.js"), "left-only-ignored").unwrap();
        std::fs::write(gi_r.join("debug.log"), "right-only-ignored").unwrap();

        let without_gi = run_compare(&CliOptions {
            kind: Some("folder".into()),
            positional: vec![
                gi_l.to_string_lossy().into_owned(),
                gi_r.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(!without_gi.identical, "without --respect-gitignore, ignored files differ");

        let with_gi = run_compare(&CliOptions {
            kind: Some("folder".into()),
            respect_gitignore: true,
            positional: vec![
                gi_l.to_string_lossy().into_owned(),
                gi_r.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(with_gi.identical, "expected identical with --respect-gitignore: {}", with_gi.summary);

        // 3. --sync two-way --sync-conflict rename-both preserves both sides with zero loss
        let sc_l = dir.join("sc_left");
        let sc_r = dir.join("sc_right");
        std::fs::create_dir_all(&sc_l).unwrap();
        std::fs::create_dir_all(&sc_r).unwrap();
        std::fs::write(sc_l.join("notes.txt"), "left version A").unwrap();
        std::fs::write(sc_r.join("notes.txt"), "right version B").unwrap();

        let sync_res = run_compare(&CliOptions {
            sync_preset: Some("two-way".into()),
            sync_conflict: Some(SyncConflictPolicy::RenameBoth),
            rules: vec!["binary".into()],
            positional: vec![
                sc_l.to_string_lossy().into_owned(),
                sc_r.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(sync_res.identical, "rename-both should resolve conflicts cleanly: {}", sync_res.summary);
        assert!(sync_res.summary.contains("conflict_copies 2"), "{}", sync_res.summary);
        assert!(sc_l.join("notes (conflict-right).txt").is_file());
        assert!(sc_r.join("notes (conflict-left).txt").is_file());
        assert_eq!(
            std::fs::read_to_string(sc_l.join("notes (conflict-right).txt")).unwrap(),
            "right version B"
        );
        assert_eq!(
            std::fs::read_to_string(sc_r.join("notes (conflict-left).txt")).unwrap(),
            "left version A"
        );

        // 4. --cross-format compares YAML vs JSON semantically + emits JSON report
        let cf_yaml = dir.join("config.yaml");
        let cf_json = dir.join("config.json");
        let cf_out = dir.join("cross_format.json");
        std::fs::write(&cf_yaml, "server:\n  port: 8080\n  host: localhost\n").unwrap();
        std::fs::write(
            &cf_json,
            "{\"server\": {\"host\": \"localhost\", \"port\": 9090}}\n",
        )
        .unwrap();

        let cf_res = run_compare(&CliOptions {
            cross_format: true,
            report: Some(cf_out.to_string_lossy().into_owned()),
            positional: vec![
                cf_yaml.to_string_lossy().into_owned(),
                cf_json.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(!cf_res.identical, "{}", cf_res.summary);
        assert!(cf_res.summary.contains("yaml vs json"), "{}", cf_res.summary);
        assert!(cf_res.summary.contains("1 modified"), "{}", cf_res.summary);
        let cf_json_text = std::fs::read_to_string(&cf_out).unwrap();
        let cf_val: serde_json::Value = serde_json::from_str(&cf_json_text).unwrap();
        assert_eq!(cf_val["leftFormat"], "yaml");
        assert_eq!(cf_val["rightFormat"], "json");
        assert_eq!(cf_val["modifiedCount"], 1);

        // Equivalent TOML vs INI should be reported identical
        let cf_toml = dir.join("app.toml");
        let cf_ini = dir.join("app.ini");
        std::fs::write(&cf_toml, "[db]\nport = 5432\n").unwrap();
        std::fs::write(&cf_ini, "[db]\nport = 5432\n").unwrap();
        let cf_same = run_compare(&CliOptions {
            cross_format: true,
            positional: vec![
                cf_toml.to_string_lossy().into_owned(),
                cf_ini.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(cf_same.identical, "{}", cf_same.summary);

        // 5. --image-gallery <out.html> compares image folders & writes HTML gallery
        let gal_l = dir.join("gal_left");
        let gal_r = dir.join("gal_right");
        std::fs::create_dir_all(&gal_l).unwrap();
        std::fs::create_dir_all(&gal_r).unwrap();
        let img_a = image::RgbaImage::from_pixel(16, 16, image::Rgba([40, 80, 120, 255]));
        let mut img_b = img_a.clone();
        img_b.put_pixel(4, 4, image::Rgba([240, 30, 30, 255]));
        img_a.save(gal_l.join("screen.png")).unwrap();
        img_b.save(gal_r.join("screen.png")).unwrap();
        img_a.save(gal_l.join("same.png")).unwrap();
        img_a.save(gal_r.join("same.png")).unwrap();

        let gal_html_path = dir.join("gallery.html");
        let gal_res = run_compare(&CliOptions {
            image_gallery: Some(gal_html_path.to_string_lossy().into_owned()),
            positional: vec![
                gal_l.to_string_lossy().into_owned(),
                gal_r.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(!gal_res.identical, "{}", gal_res.summary);
        assert!(gal_res.summary.contains("2 item(s): 1 identical, 1 different"), "{}", gal_res.summary);
        let gal_html = std::fs::read_to_string(&gal_html_path).unwrap();
        assert!(gal_html.contains("<!DOCTYPE html>"));
        assert!(gal_html.contains("screen.png"));
        assert!(gal_html.contains("same.png"));

        // 6. --doc-struct compares document structure and writes JSON summary
        let doc_l = dir.join("spec_v1.md");
        let doc_r = dir.join("spec_v2.md");
        let doc_json_path = dir.join("doc_struct.json");
        std::fs::write(&doc_l, "# Overview\n\nInitial draft with [site](https://fwpt.cn).\n").unwrap();
        std::fs::write(
            &doc_r,
            "# Overview\n\n## Architecture\n\nUpdated spec with [site](https://fwpt.cn) and [docs](https://fwpt.cn/cleardiff.html).\n",
        )
        .unwrap();

        let doc_res = run_compare(&CliOptions {
            doc_struct: true,
            report: Some(doc_json_path.to_string_lossy().into_owned()),
            positional: vec![
                doc_l.to_string_lossy().into_owned(),
                doc_r.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        assert!(!doc_res.identical, "{}", doc_res.summary);
        assert!(doc_res.summary.contains("[doc-struct] md vs md"), "{}", doc_res.summary);
        assert!(doc_res.summary.contains("+1 / -0 heading(s)"), "{}", doc_res.summary);
        let doc_json_text = std::fs::read_to_string(&doc_json_path).unwrap();
        let doc_val: serde_json::Value = serde_json::from_str(&doc_json_text).unwrap();
        assert_eq!(doc_val["left"]["format"], "md");
        assert_eq!(doc_val["addedHeadings"][0]["text"], "Architecture");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
