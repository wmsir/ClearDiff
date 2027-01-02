//! Linked drill-down folder HTML report bundle generator.
//!
//! Writes a master folder comparison HTML report (`output_html_path`) together with a
//! sibling `<stem>_files/` directory containing individual side-by-side HTML diff pages
//! for every differing / orphan text file (safely bounded in count and size), linked from
//! each matching row in the master table via safe relative `<a href="...">` URLs.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;

use cleardiff_core::{
    atomic_write_bytes, clean_display_path, split_archive_virtual_path, validate_path, CoreError,
    CoreResult, ReportLabels,
};
use cleardiff_diff::{
    diff_texts, export_text_diff_html, export_text_diff_html_localized, TextDiffOptions,
};
use serde::{Deserialize, Serialize};

use crate::compare::{
    export_folder_diff_html_localized_with_links, read_node_text_bounded, FolderCompareResult,
    FolderDiffStatus,
};

const MAX_LINKED_REPORT_FILE_BYTES: u64 = 2 * 1024 * 1024;
const DEFAULT_MARKDOWN_MAX_ROWS: usize = 500;

/// Structured aggregate counts included in [`FolderDiffJsonSummary`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderDiffSummaryCounts {
    pub total_items: usize,
    pub same_files: usize,
    pub diff_files: usize,
    pub content_diff_files: usize,
    pub left_newer_files: usize,
    pub right_newer_files: usize,
    pub left_orphan_files: usize,
    pub right_orphan_files: usize,
    pub renamed_files: usize,
    pub changed_files: usize,
    pub total_left_bytes: u64,
    pub total_right_bytes: u64,
    pub elapsed_ms: u64,
}

/// Compact changed-entry record included in [`FolderDiffJsonSummary`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderDiffJsonEntry {
    pub rel_path: String,
    pub name: String,
    pub is_dir: bool,
    pub is_archive: bool,
    pub status: FolderDiffStatus,
    pub content_diff: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right_size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_modified_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right_modified_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paired_rel_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Structured JSON summary payload emitted by [`export_folder_diff_json_summary`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderDiffJsonSummary {
    pub left_root: String,
    pub right_root: String,
    pub left_is_archive: bool,
    pub right_is_archive: bool,
    pub counts: FolderDiffSummaryCounts,
    pub changed_entries: Vec<FolderDiffJsonEntry>,
}

fn md_escape_cell(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_cr = false;
    for ch in raw.chars() {
        match ch {
            '|' => {
                out.push_str("\\|");
                prev_cr = false;
            }
            '\r' => {
                out.push(' ');
                prev_cr = true;
            }
            '\n' => {
                if !prev_cr {
                    out.push(' ');
                }
                prev_cr = false;
            }
            other => {
                out.push(other);
                prev_cr = false;
            }
        }
    }
    out
}

fn status_markdown_label(status: FolderDiffStatus) -> &'static str {
    match status {
        FolderDiffStatus::Same => "Same",
        FolderDiffStatus::Diff => "Diff",
        FolderDiffStatus::LeftNewer => "Left Newer",
        FolderDiffStatus::RightNewer => "Right Newer",
        FolderDiffStatus::LeftOrphan => "Left Only",
        FolderDiffStatus::RightOrphan => "Right Only",
        FolderDiffStatus::Renamed => "Renamed",
        FolderDiffStatus::Error => "Error",
    }
}

/// Exports a folder comparison result as clean GFM Markdown containing roots, aggregate summary
/// counts, and a pipe-escaped status table capped at `max_rows` (passing `0` defaults to `500`
/// rows).
pub fn export_folder_diff_markdown(compare: &FolderCompareResult, max_rows: usize) -> String {
    let cap = if max_rows == 0 {
        DEFAULT_MARKDOWN_MAX_ROWS
    } else {
        max_rows
    };
    let s = &compare.stats;
    let changed_files = s.diff_files
        + s.left_newer_files
        + s.right_newer_files
        + s.left_orphan_files
        + s.right_orphan_files
        + s.renamed_files;

    let mut out = String::with_capacity(compare.entries.len().min(cap) * 96 + 512);
    out.push_str("# Folder Diff Summary\n\n");
    let _ = writeln!(out, "- **Left**: `{}`", md_escape_cell(&compare.left_root));
    let _ = writeln!(
        out,
        "- **Right**: `{}`",
        md_escape_cell(&compare.right_root)
    );
    let _ = writeln!(
        out,
        "- **Totals**: {} items ({} same, {} changed: {} diff, {} left newer, {} right newer, {} left only, {} right only, {} renamed)",
        s.total_items,
        s.same_files,
        changed_files,
        s.diff_files,
        s.left_newer_files,
        s.right_newer_files,
        s.left_orphan_files,
        s.right_orphan_files,
        s.renamed_files,
    );
    let _ = writeln!(
        out,
        "- **Bytes**: left {} B / right {} B\n",
        s.total_left_bytes, s.total_right_bytes
    );

    if compare.entries.is_empty() {
        out.push_str("_No entries._\n");
        return out;
    }

    out.push_str("| Path | Type | Status | Left Size | Right Size | Detail |\n");
    out.push_str("| --- | --- | --- | ---: | ---: | --- |\n");

    let shown = compare.entries.len().min(cap);
    for entry in compare.entries.iter().take(shown) {
        let entry_type = if entry.is_dir {
            "dir"
        } else if entry.is_archive {
            "archive"
        } else {
            "file"
        };
        let left_size = entry
            .left
            .as_ref()
            .filter(|m| !m.is_dir)
            .map(|m| format!("{} B", m.size))
            .unwrap_or_else(|| "-".to_string());
        let right_size = entry
            .right
            .as_ref()
            .filter(|m| !m.is_dir)
            .map(|m| format!("{} B", m.size))
            .unwrap_or_else(|| "-".to_string());
        let detail_raw = if let Some(ref d) = entry.detail {
            d.as_str()
        } else if let Some(ref partner) = entry.paired_rel_path {
            partner.as_str()
        } else {
            ""
        };

        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} | {} |",
            md_escape_cell(&entry.rel_path),
            entry_type,
            status_markdown_label(entry.status),
            left_size,
            right_size,
            md_escape_cell(detail_raw),
        );
    }

    if compare.entries.len() > cap {
        let omitted = compare.entries.len() - cap;
        let _ = writeln!(
            out,
            "\n_Showing {shown} of {} entries ({omitted} omitted; cap: {cap})._",
            compare.entries.len()
        );
    }

    out
}

/// Exports a pretty-printed structured JSON summary of a folder comparison containing root
/// metadata, aggregate counts, and changed entries (excluding identical files and matched
/// container directories).
pub fn export_folder_diff_json_summary(compare: &FolderCompareResult) -> String {
    let s = &compare.stats;
    let changed_files = s.diff_files
        + s.left_newer_files
        + s.right_newer_files
        + s.left_orphan_files
        + s.right_orphan_files
        + s.renamed_files;

    let changed_entries: Vec<FolderDiffJsonEntry> = compare
        .entries
        .iter()
        .filter(|e| {
            if e.manually_ignored || e.status == FolderDiffStatus::Same {
                return false;
            }
            // Omit matched container directories that exist on both sides (their changed child
            // files are already listed individually); keep orphan dirs and file-vs-dir collisions.
            let is_matched_dir = e.is_dir
                && e.left.as_ref().is_some_and(|m| m.is_dir)
                && e.right.as_ref().is_some_and(|m| m.is_dir);
            !is_matched_dir
        })
        .map(|e| FolderDiffJsonEntry {
            rel_path: e.rel_path.clone(),
            name: e.name.clone(),
            is_dir: e.is_dir,
            is_archive: e.is_archive,
            status: e.status,
            content_diff: e.content_diff,
            left_size: e.left.as_ref().filter(|m| !m.is_dir).map(|m| m.size),
            right_size: e.right.as_ref().filter(|m| !m.is_dir).map(|m| m.size),
            left_modified_ms: e.left.as_ref().filter(|m| !m.is_dir).map(|m| m.modified_ms),
            right_modified_ms: e
                .right
                .as_ref()
                .filter(|m| !m.is_dir)
                .map(|m| m.modified_ms),
            paired_rel_path: e.paired_rel_path.clone(),
            detail: e.detail.clone(),
        })
        .collect();

    let summary = FolderDiffJsonSummary {
        left_root: compare.left_root.clone(),
        right_root: compare.right_root.clone(),
        left_is_archive: compare.left_is_archive,
        right_is_archive: compare.right_is_archive,
        counts: FolderDiffSummaryCounts {
            total_items: s.total_items,
            same_files: s.same_files,
            diff_files: s.diff_files,
            content_diff_files: s.content_diff_files,
            left_newer_files: s.left_newer_files,
            right_newer_files: s.right_newer_files,
            left_orphan_files: s.left_orphan_files,
            right_orphan_files: s.right_orphan_files,
            renamed_files: s.renamed_files,
            changed_files,
            total_left_bytes: s.total_left_bytes,
            total_right_bytes: s.total_right_bytes,
            elapsed_ms: s.elapsed_ms,
        },
        changed_entries,
    };

    serde_json::to_string_pretty(&summary).unwrap_or_else(|_| "{}".to_string())
}

/// Summary returned by [`export_linked_folder_html_report`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkedHtmlReportResult {
    pub index_html_path: String,
    pub files_dir_path: String,
    pub generated_file_reports: usize,
    pub skipped_binary_or_large: usize,
    pub skipped_over_cap: usize,
    pub total_entries: usize,
}

fn sanitize_report_slug(raw: &str) -> String {
    let mut slug = String::with_capacity(raw.len().min(40));
    for ch in raw.chars() {
        if slug.len() >= 40 {
            break;
        }
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            slug.push(ch);
        } else {
            slug.push('_');
        }
    }
    let trimmed = slug.trim_matches('_');
    if trimmed.is_empty() {
        "file".to_string()
    } else {
        trimmed.to_string()
    }
}

fn url_encode_segment(seg: &str) -> String {
    let mut out = String::with_capacity(seg.len());
    for byte in seg.as_bytes() {
        let is_unreserved = byte.is_ascii_alphanumeric() || matches!(*byte, b'-' | b'_' | b'.' | b'~');
        if is_unreserved {
            out.push(*byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn inject_back_nav_link(html: &str, index_file_name: &str, back_label: &str) -> String {
    let encoded_index = url_encode_segment(index_file_name);
    let nav = format!(
        "<div style=\"margin-bottom:8px\"><a href=\"../{encoded_index}\" style=\"color:#60a5fa;text-decoration:none;font-size:12px\">&larr; {}</a></div>\n",
        back_label
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    );
    if let Some(pos) = html.find("<header>") {
        let insert_at = pos + "<header>".len();
        let mut out = String::with_capacity(html.len() + nav.len() + 2);
        out.push_str(&html[..insert_at]);
        out.push('\n');
        out.push_str(&nav);
        out.push_str(&html[insert_at..]);
        out
    } else {
        html.to_string()
    }
}

/// Writes a master folder comparison HTML report to `output_html_path` plus a sibling
/// `<stem>_files/` directory containing individual side-by-side HTML diff reports for each
/// modified, left-only, right-only, or renamed text file (capped at `max_file_reports.clamp(1, 500)`
/// and skipping binary or `> 2 MiB` files), injecting safe relative `<a href="...">` drill-down
/// links into every matching row of the master folder HTML table.
pub fn export_linked_folder_html_report(
    result: &FolderCompareResult,
    output_html_path: &Path,
    locale: &str,
    max_file_reports: usize,
) -> CoreResult<LinkedHtmlReportResult> {
    validate_path(output_html_path)?;
    let raw_out = output_html_path.to_string_lossy();
    if split_archive_virtual_path(&raw_out).is_some() {
        return Err(CoreError::PermissionDenied(format!(
            "报告输出路径不能是虚拟压缩包路径 / Report output cannot be a virtual archive path: {raw_out}"
        )));
    }
    if output_html_path.is_dir() {
        return Err(CoreError::InvalidInput(format!(
            "报告输出路径必须是 HTML 文件而非文件夹 / Report output path must be an HTML file, not a directory: {}",
            clean_display_path(output_html_path)
        )));
    }

    let parent = match output_html_path.parent() {
        Some(p) if !p.as_os_str().is_empty() => {
            std::fs::create_dir_all(p)?;
            p
        }
        _ => Path::new("."),
    };
    let stem = output_html_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("folder_report");
    let index_file_name = output_html_path
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("index.html");
    let files_dir_name = format!("{stem}_files");
    let files_dir = parent.join(&files_dir_name);
    std::fs::create_dir_all(&files_dir)?;

    let encoded_files_dir = url_encode_segment(&files_dir_name);
    let cap = max_file_reports.clamp(1, 500);
    let lbls = ReportLabels::for_locale(locale);
    let use_default_locale = locale.trim().is_empty() || locale.eq_ignore_ascii_case("auto");

    let mut row_links: HashMap<usize, String> = HashMap::new();
    let mut generated_file_reports = 0usize;
    let mut skipped_binary_or_large = 0usize;
    let mut skipped_over_cap = 0usize;

    for (idx, entry) in result.entries.iter().enumerate() {
        if entry.is_dir
            || entry.manually_ignored
            || matches!(entry.status, FolderDiffStatus::Same | FolderDiffStatus::Error)
        {
            continue;
        }
        if generated_file_reports >= cap {
            skipped_over_cap += 1;
            continue;
        }

        let (left_text, right_text, left_label, right_label) = match (&entry.left, &entry.right) {
            (Some(lm), Some(rm)) if !lm.is_dir && !rm.is_dir => {
                match (
                    read_node_text_bounded(lm, MAX_LINKED_REPORT_FILE_BYTES),
                    read_node_text_bounded(rm, MAX_LINKED_REPORT_FILE_BYTES),
                ) {
                    (Some(lt), Some(rt)) => {
                        let r_rel = entry
                            .aligned_right_rel_path
                            .as_deref()
                            .unwrap_or(&entry.rel_path);
                        (
                            lt,
                            rt,
                            format!("{}: {}", lbls.left, entry.rel_path),
                            format!("{}: {r_rel}", lbls.right),
                        )
                    }
                    _ => {
                        skipped_binary_or_large += 1;
                        continue;
                    }
                }
            }
            (Some(lm), None) if !lm.is_dir => {
                let Some(lt) = read_node_text_bounded(lm, MAX_LINKED_REPORT_FILE_BYTES) else {
                    skipped_binary_or_large += 1;
                    continue;
                };
                (
                    lt,
                    String::new(),
                    format!("{}: {}", lbls.left, entry.rel_path),
                    format!("({})", lbls.left_only),
                )
            }
            (None, Some(rm)) if !rm.is_dir => {
                let Some(rt) = read_node_text_bounded(rm, MAX_LINKED_REPORT_FILE_BYTES) else {
                    skipped_binary_or_large += 1;
                    continue;
                };
                (
                    String::new(),
                    rt,
                    format!("({})", lbls.right_only),
                    format!("{}: {}", lbls.right, entry.rel_path),
                )
            }
            _ => continue,
        };

        generated_file_reports += 1;
        let child_name = format!(
            "diff_{:04}_{}.html",
            generated_file_reports,
            sanitize_report_slug(&entry.name)
        );
        let child_path = files_dir.join(&child_name);

        let diff_res = diff_texts(&left_text, &right_text, &TextDiffOptions::default());
        let raw_child_html = if use_default_locale {
            export_text_diff_html(&entry.rel_path, &left_label, &right_label, &diff_res)
        } else {
            export_text_diff_html_localized(
                &entry.rel_path,
                &left_label,
                &right_label,
                &diff_res,
                locale,
            )
        };
        let child_html = inject_back_nav_link(&raw_child_html, index_file_name, lbls.folder_heading);
        atomic_write_bytes(&child_path, child_html.as_bytes())?;

        row_links.insert(idx, format!("{encoded_files_dir}/{child_name}"));
    }

    let title = format!("{} vs {}", result.left_root, result.right_root);
    let master_html =
        export_folder_diff_html_localized_with_links(&title, result, locale, &row_links);
    atomic_write_bytes(output_html_path, master_html.as_bytes())?;

    Ok(LinkedHtmlReportResult {
        index_html_path: clean_display_path(output_html_path),
        files_dir_path: clean_display_path(&files_dir),
        generated_file_reports,
        skipped_binary_or_large,
        skipped_over_cap,
        total_entries: result.entries.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compare::{compare_folders, FolderCompareOptions};

    #[test]
    fn linked_folder_html_report_generates_bundle_skips_binary_and_respects_cap() {
        let tmp = std::env::temp_dir().join(format!(
            "cleardiff_linked_report_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let l = tmp.join("left");
        let r = tmp.join("right");
        let out_dir = tmp.join("report_out");
        std::fs::create_dir_all(l.join("sub")).unwrap();
        std::fs::create_dir_all(r.join("sub")).unwrap();

        std::fs::write(l.join("same.txt"), "unchanged\n").unwrap();
        std::fs::write(r.join("same.txt"), "unchanged\n").unwrap();
        std::fs::write(l.join("sub/changed.txt"), "line1\nold value\n").unwrap();
        std::fs::write(r.join("sub/changed.txt"), "line1\nnew value\n").unwrap();
        std::fs::write(l.join("left_only.txt"), "only on left\n").unwrap();
        std::fs::write(r.join("right_only.txt"), "only on right\n").unwrap();
        std::fs::write(l.join("binary.bin"), b"\x00\x01\x02\x03\x04").unwrap();
        std::fs::write(r.join("binary.bin"), b"\x00\x01\x02\x03\x05").unwrap();

        let cmp = compare_folders(&l, &r, &FolderCompareOptions::default()).unwrap();
        let index_path = out_dir.join("summary.html");

        let bundle = export_linked_folder_html_report(&cmp, &index_path, "en-US", 10).unwrap();
        assert_eq!(bundle.generated_file_reports, 3); // changed.txt, left_only.txt, right_only.txt
        assert_eq!(bundle.skipped_binary_or_large, 1); // binary.bin
        assert_eq!(bundle.skipped_over_cap, 0);
        assert!(index_path.is_file());

        let files_dir = out_dir.join("summary_files");
        assert!(files_dir.is_dir());

        let master_html = std::fs::read_to_string(&index_path).unwrap();
        assert!(master_html.contains("href=\"summary_files/diff_0001_"));
        assert!(master_html.contains("href=\"summary_files/diff_0002_"));
        assert!(master_html.contains("href=\"summary_files/diff_0003_"));
        assert!(!master_html.contains("diff_0004_"));

        // Verify each child HTML file exists, contains side-by-side diff content and back link
        let child_files: Vec<_> = std::fs::read_dir(&files_dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        assert_eq!(child_files.len(), 3);
        let mut saw_changed_diff = false;
        for cf in &child_files {
            let content = std::fs::read_to_string(cf).unwrap();
            assert!(content.contains("href=\"../summary.html\""));
            if content.contains("line1")
                && content.contains("old")
                && content.contains("new")
                && content.contains("value")
                && content.contains("<mark class=\"hl-l\">")
                && content.contains("<mark class=\"hl-r\">")
            {
                saw_changed_diff = true;
            }
        }
        assert!(saw_changed_diff);

        // Verify cap enforcement (max_file_reports = 1 -> 1 generated, 2 over cap)
        let capped_path = out_dir.join("capped.html");
        let capped = export_linked_folder_html_report(&cmp, &capped_path, "zh-CN", 1).unwrap();
        assert_eq!(capped.generated_file_reports, 1);
        assert!(capped.skipped_over_cap >= 2);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn folder_diff_markdown_and_json_summary_escape_pipes_enforce_cap_and_filter_changed() {
        use crate::compare::{FolderCompareStats, FolderEntryNode, SideFileMeta};

        let make_entry =
            |rel: &str, status: FolderDiffStatus, l_sz: Option<u64>, r_sz: Option<u64>, detail: Option<&str>| {
                FolderEntryNode {
                    rel_path: rel.to_string(),
                    name: rel.rsplit('/').next().unwrap_or(rel).to_string(),
                    parent_rel: rel
                        .rsplit_once('/')
                        .map(|(p, _)| p.to_string())
                        .unwrap_or_default(),
                    depth: rel.matches('/').count(),
                    is_dir: false,
                    is_archive: false,
                    status,
                    left: l_sz.map(|size| SideFileMeta {
                        full_path: format!("/left/{rel}"),
                        size,
                        modified_ms: 1_700_000_000_000,
                        is_dir: false,
                        is_archive_entry: false,
                        ..Default::default()
                    }),
                    right: r_sz.map(|size| SideFileMeta {
                        full_path: format!("/right/{rel}"),
                        size,
                        modified_ms: 1_700_000_100_000,
                        is_dir: false,
                        is_archive_entry: false,
                        ..Default::default()
                    }),
                    detail: detail.map(str::to_string),
                    content_diff: matches!(
                        status,
                        FolderDiffStatus::Diff
                            | FolderDiffStatus::LeftNewer
                            | FolderDiffStatus::RightNewer
                    ),
                    ..Default::default()
                }
            };

        let matched_dir = FolderEntryNode {
            rel_path: "sub".into(),
            name: "sub".into(),
            parent_rel: String::new(),
            depth: 0,
            is_dir: true,
            status: FolderDiffStatus::Diff,
            left: Some(SideFileMeta {
                full_path: "/left/sub".into(),
                is_dir: true,
                ..Default::default()
            }),
            right: Some(SideFileMeta {
                full_path: "/right/sub".into(),
                is_dir: true,
                ..Default::default()
            }),
            ..Default::default()
        };

        let compare = FolderCompareResult {
            left_root: "/workspace/left".into(),
            right_root: "/workspace/right".into(),
            left_is_archive: false,
            right_is_archive: false,
            entries: vec![
                matched_dir,
                make_entry("same.txt", FolderDiffStatus::Same, Some(10), Some(10), None),
                make_entry(
                    "sub/a|b.txt",
                    FolderDiffStatus::Diff,
                    Some(120),
                    Some(140),
                    Some("line1 | line2\nnext"),
                ),
                make_entry(
                    "left_only.txt",
                    FolderDiffStatus::LeftOrphan,
                    Some(64),
                    None,
                    None,
                ),
                make_entry(
                    "right_only.txt",
                    FolderDiffStatus::RightOrphan,
                    None,
                    Some(88),
                    None,
                ),
            ],
            stats: FolderCompareStats {
                total_items: 4,
                same_files: 1,
                diff_files: 1,
                content_diff_files: 1,
                left_newer_files: 0,
                right_newer_files: 0,
                left_orphan_files: 1,
                right_orphan_files: 1,
                renamed_files: 0,
                total_left_bytes: 194,
                total_right_bytes: 238,
                elapsed_ms: 12,
            },
        };

        // 1. Markdown full export (0 -> default 500 cap) escapes `|` and newlines in table rows
        let md = export_folder_diff_markdown(&compare, 0);
        assert!(md.contains("# Folder Diff Summary"));
        assert!(md.contains("| Path | Type | Status | Left Size | Right Size | Detail |"));
        assert!(md.contains("| sub/a\\|b.txt | file | Diff | 120 B | 140 B | line1 \\| line2 next |"));
        assert!(md.contains("| left_only.txt | file | Left Only | 64 B | - |  |"));
        assert!(md.contains("| right_only.txt | file | Right Only | - | 88 B |  |"));
        assert!(!md.contains("omitted"));

        // 2. Markdown row cap truncation notice
        let md_capped = export_folder_diff_markdown(&compare, 2);
        assert!(md_capped.contains("Showing 2 of 5 entries (3 omitted; cap: 2)"));
        assert!(!md_capped.contains("right_only.txt"));

        // 3. JSON summary structure, counts, and changed-only filtering
        let json_str = export_folder_diff_json_summary(&compare);
        let parsed: FolderDiffJsonSummary = serde_json::from_str(&json_str).unwrap();
        assert_eq!(parsed.left_root, "/workspace/left");
        assert_eq!(parsed.right_root, "/workspace/right");
        assert_eq!(parsed.counts.total_items, 4);
        assert_eq!(parsed.counts.same_files, 1);
        assert_eq!(parsed.counts.diff_files, 1);
        assert_eq!(parsed.counts.left_orphan_files, 1);
        assert_eq!(parsed.counts.right_orphan_files, 1);
        assert_eq!(parsed.counts.changed_files, 3);
        assert_eq!(parsed.counts.total_left_bytes, 194);
        assert_eq!(parsed.counts.total_right_bytes, 238);

        // Matched parent dir `sub` and `same.txt` are omitted; 3 changed files remain
        let changed_paths: Vec<&str> = parsed
            .changed_entries
            .iter()
            .map(|e| e.rel_path.as_str())
            .collect();
        assert_eq!(
            changed_paths,
            vec!["sub/a|b.txt", "left_only.txt", "right_only.txt"]
        );
        assert_eq!(parsed.changed_entries[0].left_size, Some(120));
        assert_eq!(parsed.changed_entries[0].right_size, Some(140));
        assert!(parsed.changed_entries[0].content_diff);
    }
}
