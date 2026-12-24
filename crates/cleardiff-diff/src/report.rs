use std::time::Duration;

use similar::TextDiff;

use crate::merge::{MergeHunkKind, MergeResolution, ThreeWayMergeResult};
use crate::text::{DiffRowKind, InlineSpan, TextDiffResult};

pub fn export_unified_patch(
    left_label: &str,
    right_label: &str,
    left: &str,
    right: &str,
    context_radius: usize,
) -> String {
    let diff = TextDiff::configure()
        .timeout(Duration::from_secs(5))
        .diff_lines(left, right);
    diff.unified_diff()
        .context_radius(context_radius)
        .header(left_label, right_label)
        .to_string()
}

fn escape_html(s: &str) -> String {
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

fn render_spans(text: Option<&str>, spans: Option<&[InlineSpan]>, hl_class: &str) -> String {
    if let Some(sp) = spans {
        let mut html = String::new();
        for s in sp {
            if s.changed {
                html.push_str(&format!(
                    "<mark class=\"{hl_class}\">{}</mark>",
                    escape_html(&s.text)
                ));
            } else {
                html.push_str(&escape_html(&s.text));
            }
        }
        html
    } else if let Some(t) = text {
        escape_html(t)
    } else {
        String::new()
    }
}

pub fn export_text_diff_html(
    title: &str,
    left_label: &str,
    right_label: &str,
    result: &TextDiffResult,
) -> String {
    export_text_diff_html_localized(title, left_label, right_label, result, "auto")
}

pub fn export_text_diff_html_localized(
    title: &str,
    left_label: &str,
    right_label: &str,
    result: &TextDiffResult,
    locale: &str,
) -> String {
    let lbl = cleardiff_core::ReportLabels::for_locale(locale);
    let mut rows_html = String::with_capacity(result.rows.len() * 140);
    for row in &result.rows {
        let (l_cls, r_cls) = match row.kind {
            DiffRowKind::Equal => ("eq", "eq"),
            DiffRowKind::Unimportant => ("unimp", "unimp"),
            DiffRowKind::Changed => (
                if row.left_moved_id.is_some() {
                    "moved"
                } else {
                    "chg-l"
                },
                if row.right_moved_id.is_some() {
                    "moved"
                } else {
                    "chg-r"
                },
            ),
            DiffRowKind::LeftOnly => (
                if row.left_moved_id.is_some() {
                    "moved"
                } else {
                    "del"
                },
                "empty",
            ),
            DiffRowKind::RightOnly => (
                "empty",
                if row.right_moved_id.is_some() {
                    "moved"
                } else {
                    "add"
                },
            ),
        };
        let l_no = row.left_line_no.map(|n| n.to_string()).unwrap_or_default();
        let r_no = row.right_line_no.map(|n| n.to_string()).unwrap_or_default();
        let l_html = render_spans(row.left_text.as_deref(), row.left_spans.as_deref(), "hl-l");
        let r_html = render_spans(
            row.right_text.as_deref(),
            row.right_spans.as_deref(),
            "hl-r",
        );

        rows_html.push_str(&format!(
            "<tr><td class=\"ln\">{l_no}</td><td class=\"code {l_cls}\"><pre>{l_html}</pre></td>\
             <td class=\"ln\">{r_no}</td><td class=\"code {r_cls}\"><pre>{r_html}</pre></td></tr>\n"
        ));
    }

    format!(
        r#"<!DOCTYPE html>
<html lang="{html_lang}" dir="{html_dir}">
<head>
<meta charset="UTF-8" />
<title>{title}</title>
<style>
  body {{ margin: 0; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", sans-serif; background: #1e1f22; color: #dfe1e5; }}
  header {{ padding: 14px 20px; background: #2b2d30; border-bottom: 1px solid #393b40; }}
  h1 {{ margin: 0 0 6px 0; font-size: 16px; font-weight: 600; }}
  .meta {{ font-size: 12px; color: #9da1a8; display: flex; gap: 18px; flex-wrap: wrap; }}
  table {{ width: 100%; border-collapse: collapse; table-layout: fixed; font-family: "JetBrains Mono", Consolas, monospace; font-size: 12px; }}
  th {{ background: #25272b; color: #cfd3da; padding: 6px 10px; text-align: left; border-bottom: 1px solid #393b40; font-weight: 600; }}
  td {{ vertical-align: top; border-bottom: 1px solid #2a2c31; padding: 0; }}
  td.ln {{ width: 52px; text-align: right; padding: 1px 8px; color: #6f737a; background: #232529; user-select: none; border-right: 1px solid #323438; }}
  td.code pre {{ margin: 0; padding: 1px 8px; white-space: pre-wrap; word-break: break-all; line-height: 1.5; direction: ltr; text-align: left; }}
  .chg-l, .del {{ background: rgba(239, 68, 68, 0.14); }}
  .chg-r, .add {{ background: rgba(16, 185, 129, 0.14); }}
  .moved {{ background: rgba(15, 159, 154, 0.16); }}
  .unimp {{ background: rgba(148, 163, 184, 0.08); color: #9da1a8; }}
  .empty {{ background: repeating-linear-gradient(-45deg, #222428, #222428 6px, #1e1f22 6px, #1e1f22 12px); }}
  mark.hl-l {{ background: rgba(239, 68, 68, 0.42); color: #fff; border-radius: 2px; }}
  mark.hl-r {{ background: rgba(16, 185, 129, 0.42); color: #fff; border-radius: 2px; }}
</style>
</head>
<body>
<header>
  <h1>{heading} — {title}</h1>
  <div class="meta">
    <span>{same_lbl}: {same}</span>
    <span>{chg_lbl}: {chg}</span>
    <span>{lo_lbl}: {lo}</span>
    <span>{ro_lbl}: {ro}</span>
    <span>{hunks_lbl}: {hunks}</span>
  </div>
</header>
<table>
  <thead>
    <tr><th style="width:52px">#</th><th>{left}</th><th style="width:52px">#</th><th>{right}</th></tr>
  </thead>
  <tbody>
{rows}
  </tbody>
</table>
</body>
</html>"#,
        html_lang = lbl.html_lang,
        html_dir = lbl.html_dir,
        heading = lbl.text_heading,
        same_lbl = lbl.same,
        chg_lbl = lbl.modified,
        lo_lbl = lbl.left_only,
        ro_lbl = lbl.right_only,
        hunks_lbl = lbl.hunks,
        title = escape_html(title),
        left = escape_html(left_label),
        right = escape_html(right_label),
        same = result.stats.same_lines,
        chg = result.stats.changed_lines,
        lo = result.stats.left_only_lines,
        ro = result.stats.right_only_lines,
        hunks = result.stats.total_hunks,
        rows = rows_html,
    )
}

/// Exports a localized standalone HTML report for a 3-way text merge session.
pub fn export_three_way_merge_html_localized(
    title: &str,
    left_label: &str,
    base_label: &str,
    right_label: &str,
    result: &ThreeWayMergeResult,
    locale: &str,
) -> String {
    let lbl = cleardiff_core::ReportLabels::for_locale(locale);
    let mut blocks_html = String::with_capacity(result.hunks.len() * 240);
    for h in &result.hunks {
        let kind_cls = match h.kind {
            MergeHunkKind::Equal => "mk-eq",
            MergeHunkKind::LeftChanged => "mk-l",
            MergeHunkKind::RightChanged => "mk-r",
            MergeHunkKind::BothSame => "mk-both",
            MergeHunkKind::Conflict => match h.resolution {
                MergeResolution::Unresolved => "mk-conflict",
                _ => "mk-resolved",
            },
        };
        let status_label = match (h.kind, h.resolution) {
            (MergeHunkKind::Equal, _) => lbl.same,
            (MergeHunkKind::LeftChanged, _) => "Left → Merged",
            (MergeHunkKind::RightChanged, _) => "Right → Merged",
            (MergeHunkKind::BothSame, _) => "Both Identical",
            (MergeHunkKind::Conflict, MergeResolution::Unresolved) => "Conflict (Unresolved)",
            (MergeHunkKind::Conflict, MergeResolution::TakeLeft) => "Conflict → Left",
            (MergeHunkKind::Conflict, MergeResolution::TakeRight) => "Conflict → Right",
            (MergeHunkKind::Conflict, MergeResolution::TakeBase) => "Conflict → Base",
            (MergeHunkKind::Conflict, MergeResolution::TakeLeftRight) => "Conflict → Left + Right",
            (MergeHunkKind::Conflict, MergeResolution::TakeRightLeft) => "Conflict → Right + Left",
            (MergeHunkKind::Conflict, MergeResolution::AutoMerged) => "Resolved",
        };
        let l_txt = escape_html(&h.left_lines.join("\n"));
        let b_txt = escape_html(&h.base_lines.join("\n"));
        let r_txt = escape_html(&h.right_lines.join("\n"));
        let m_txt = escape_html(&h.merged_lines.join("\n"));
        blocks_html.push_str(&format!(
            "<tr class=\"{kind_cls}\"><td class=\"st\">#{} · {}</td>\
             <td class=\"code\"><pre>{l_txt}</pre></td>\
             <td class=\"code\"><pre>{b_txt}</pre></td>\
             <td class=\"code\"><pre>{r_txt}</pre></td>\
             <td class=\"code out\"><pre>{m_txt}</pre></td></tr>\n",
            h.id + 1,
            escape_html(status_label)
        ));
    }

    let unresolved = result
        .hunks
        .iter()
        .filter(|h| h.kind == MergeHunkKind::Conflict && h.resolution == MergeResolution::Unresolved)
        .count();

    format!(
        r#"<!DOCTYPE html>
<html lang="{html_lang}" dir="{html_dir}">
<head>
<meta charset="UTF-8" />
<title>{title}</title>
<style>
  body {{ margin: 0; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", sans-serif; background: #1e1f22; color: #dfe1e5; }}
  header {{ padding: 14px 20px; background: #2b2d30; border-bottom: 1px solid #393b40; }}
  h1 {{ margin: 0 0 6px 0; font-size: 16px; font-weight: 600; }}
  .meta {{ font-size: 12px; color: #9da1a8; display: flex; gap: 18px; flex-wrap: wrap; }}
  table {{ width: 100%; border-collapse: collapse; table-layout: fixed; font-family: "JetBrains Mono", Consolas, monospace; font-size: 11.5px; }}
  th {{ background: #25272b; color: #cfd3da; padding: 6px 8px; text-align: left; border-bottom: 1px solid #393b40; font-weight: 600; }}
  td {{ vertical-align: top; border-bottom: 1px solid #2a2c31; border-right: 1px solid #2a2c31; padding: 4px 6px; }}
  td.st {{ width: 148px; color: #b6bcc6; font-family: inherit; font-size: 11px; }}
  td.code pre {{ margin: 0; white-space: pre-wrap; word-break: break-all; line-height: 1.45; direction: ltr; text-align: left; }}
  tr.mk-l {{ background: rgba(59, 130, 246, 0.08); }}
  tr.mk-r {{ background: rgba(16, 185, 129, 0.08); }}
  tr.mk-both {{ background: rgba(20, 184, 166, 0.08); }}
  tr.mk-conflict {{ background: rgba(239, 68, 68, 0.16); }}
  tr.mk-resolved {{ background: rgba(245, 158, 11, 0.12); }}
</style>
</head>
<body>
<header>
  <h1>{title}</h1>
  <div class="meta">
    <span>{hunks_lbl}: {hunk_count}</span>
    <span>Auto: {auto}</span>
    <span>Conflicts: {conflicts} (Unresolved: {unresolved})</span>
  </div>
</header>
<table>
  <thead>
    <tr><th style="width:148px">Status</th><th>{left}</th><th>{base}</th><th>{right}</th><th>Merged</th></tr>
  </thead>
  <tbody>
{rows}
  </tbody>
</table>
</body>
</html>"#,
        html_lang = lbl.html_lang,
        html_dir = lbl.html_dir,
        title = escape_html(title),
        hunks_lbl = lbl.hunks,
        hunk_count = result.hunks.len(),
        auto = result.auto_merged_count,
        conflicts = result.conflict_count,
        unresolved = unresolved,
        left = escape_html(left_label),
        base = escape_html(base_label),
        right = escape_html(right_label),
        rows = blocks_html,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge::merge_three_way;

    #[test]
    fn exports_three_way_merge_html_cleanly() {
        let res = merge_three_way("a\nleft_val\nc", "a\nbase_val\nc", "a\nright_val\nc");
        let html = export_three_way_merge_html_localized("Merge", "L", "B", "R", &res, "en");
        assert!(html.contains("<html lang=\"en\""));
        assert!(html.contains("left_val"));
        assert!(html.contains("right_val"));
        assert!(html.contains("mk-conflict"));
    }
}
