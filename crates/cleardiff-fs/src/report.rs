//! Linked drill-down folder HTML report bundle generator.
//!
//! Writes a master folder comparison HTML report (`output_html_path`) together with a
//! sibling `<stem>_files/` directory containing individual side-by-side HTML diff pages
//! for every differing / orphan text file (safely bounded in count and size), linked from
//! each matching row in the master table via safe relative `<a href="...">` URLs.

use std::collections::HashMap;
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
}
